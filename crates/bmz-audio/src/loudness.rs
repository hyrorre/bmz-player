use std::collections::HashMap;

use bmz_chart::model::PlayableChart;
use bmz_chart::volume::{chart_channel_volume_factor, chart_volume_at_time};
use bmz_core::ids::SoundId;
use bmz_core::time::TimeUs;

use crate::peak_limiter::ChartPeakLimiter;
use crate::sample::{DecodedSample, SampleBank};

mod k_weighting;
use k_weighting::KWeighting;

/// 低い出力設定での譜面音量の上限。システムBGMと従来の単一指標APIの目標も兼ねる。
pub const PLAY_TARGET_LUFS: f32 = -6.0;
/// At full volume, leave room for musical peaks without keeping the limiter engaged.
const PLAY_FULL_VOLUME_LUFS: f32 = -13.5;
const PLAY_SHORT_TERM_HEADROOM_LU: f32 = 4.0;
/// Maximum chart boost (+9 dB). This is also the upper bound for each
/// scheduled chart voice, including voices restored after a hold or seek.
pub const MAX_PLAY_GAIN: f32 = 2.818_383;
/// Maximum *planned* reduction left to the live limiter. Larger outliers still
/// lower the static gain. Real key presses can exceed the simulated peak.
const PLAY_LIMITER_HEADROOM_DB: f32 = 6.0;
/// 選曲プレビューに適用する正規化の目標 loudness。
pub const PREVIEW_TARGET_LUFS: f32 = PLAY_TARGET_LUFS;
/// 選曲プレビューの sample peak 上限。true peak ではなく decode 済み PCM の最大値で判定する。
pub const PREVIEW_PEAK_CEILING_DBFS: f32 = -1.0;
/// システムBGMの短時間の余裕。低い出力設定のプレイにも同じ上限を使う。
pub const LONG_FORM_SHORT_TERM_HEADROOM_LU: f32 = 3.0;
/// システムBGMの sample peak 上限。
pub const LONG_FORM_PEAK_CEILING_DBFS: f32 = -1.0;
const MAX_ANALYSIS_DURATION_US: i64 = 10 * 60 * 1_000_000;
const ANALYSIS_CHUNK_FRAMES: usize = 2048;
const ENERGY_BLOCK_DURATION_MS: u64 = 100;
const INTEGRATED_WINDOW_BLOCKS: usize = 4;
const SHORT_TERM_WINDOW_BLOCKS: usize = 30;
const ABSOLUTE_GATE_LUFS: f32 = -70.0;
const RELATIVE_GATE_LU: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessAnalysis {
    pub loudness_lufs: f32,
    pub short_term_lufs: f32,
    pub peak_abs: f32,
}

/// Cache the gain for the hot scheduling path, but keep the measurement so a
/// profile change or a retry can retarget it without decoding the song again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayNormalization {
    analysis: Option<LoudnessAnalysis>,
    gain: f32,
}

impl PlayNormalization {
    pub fn fixed(gain: f32) -> Self {
        Self { analysis: None, gain }
    }

    pub fn new(analysis: LoudnessAnalysis, output_gain: f32) -> Self {
        Self {
            analysis: Some(analysis),
            gain: play_normalization_gain_for_analysis_with_output_gain(analysis, output_gain),
        }
    }

    pub fn for_output_gain(self, output_gain: f32) -> Self {
        self.analysis.map_or(self, |analysis| Self::new(analysis, output_gain))
    }

    pub fn gain(self) -> f32 {
        self.gain
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewLoudnessAnalysis {
    pub loudness_lufs: f32,
    pub short_term_lufs: f32,
    pub peak_abs: f32,
    pub normalization_gain: f32,
}

#[derive(Debug, Clone, Copy)]
struct EnergyBlock {
    sum_square: f64,
    frames: u64,
}

struct LoudnessAccumulator {
    frames_per_block: u64,
    current_sum_square: f64,
    current_frames: u64,
    blocks: Vec<EnergyBlock>,
    peak_abs: f32,
    valid: bool,
}

impl LoudnessAccumulator {
    fn new(sample_rate: u32) -> Option<Self> {
        if sample_rate == 0 {
            return None;
        }
        let frames_per_block = (u64::from(sample_rate) * ENERGY_BLOCK_DURATION_MS / 1_000).max(1);
        Some(Self {
            frames_per_block,
            current_sum_square: 0.0,
            current_frames: 0,
            blocks: Vec::new(),
            peak_abs: 0.0,
            valid: true,
        })
    }

    fn push_stereo(&mut self, left: f32, right: f32) {
        if !left.is_finite() || !right.is_finite() {
            self.valid = false;
            return;
        }
        // Source PCM is sanitized before summing. Keep the absolute maximum of
        // the mix: legitimate simultaneous voices must still trigger protection.
        self.peak_abs = self.peak_abs.max(left.abs()).max(right.abs());
        let left = f64::from(left);
        let right = f64::from(right);
        self.current_sum_square += left * left + right * right;
        self.current_frames += 1;
        if self.current_frames >= self.frames_per_block {
            self.finish_block();
        }
    }

    fn push_chart_mix(&mut self, mut frames: &[[f32; 2]], weighting: &mut KWeighting) {
        while !frames.is_empty() {
            let count = frames.len().min((self.frames_per_block - self.current_frames) as usize);
            let (part, remaining) = frames.split_at(count);
            self.current_sum_square += weighting.energy(part, &mut self.peak_abs);
            self.valid &= self.current_sum_square.is_finite();
            self.current_frames += count as u64;
            if self.current_frames == self.frames_per_block {
                self.finish_block();
            }
            frames = remaining;
        }
    }

    fn finish(mut self) -> Option<LoudnessAnalysis> {
        if self.current_frames > 0 {
            self.finish_block();
        }
        if !self.valid || self.peak_abs <= 0.0 || self.blocks.is_empty() {
            return None;
        }

        let integrated_windows = window_mean_squares(&self.blocks, INTEGRATED_WINDOW_BLOCKS);
        let absolute_gated = integrated_windows
            .iter()
            .copied()
            .filter(|mean_square| {
                loudness_lufs(*mean_square).is_some_and(|v| v >= ABSOLUTE_GATE_LUFS)
            })
            .collect::<Vec<_>>();
        if absolute_gated.is_empty() {
            return None;
        }
        let preliminary_mean = mean(&absolute_gated)?;
        let relative_gate = loudness_lufs(preliminary_mean)? - RELATIVE_GATE_LU;
        let gated = absolute_gated
            .iter()
            .copied()
            .filter(|mean_square| loudness_lufs(*mean_square).is_some_and(|v| v >= relative_gate))
            .collect::<Vec<_>>();
        let integrated_lufs = loudness_lufs(mean(&gated)?)?;

        let short_term_lufs = window_mean_squares(&self.blocks, SHORT_TERM_WINDOW_BLOCKS)
            .into_iter()
            .filter_map(loudness_lufs)
            .fold(f32::NEG_INFINITY, f32::max);
        if !short_term_lufs.is_finite() {
            return None;
        }

        Some(LoudnessAnalysis {
            loudness_lufs: integrated_lufs,
            short_term_lufs,
            peak_abs: self.peak_abs,
        })
    }

    fn finish_block(&mut self) {
        self.blocks
            .push(EnergyBlock { sum_square: self.current_sum_square, frames: self.current_frames });
        self.current_sum_square = 0.0;
        self.current_frames = 0;
    }
}

fn window_mean_squares(blocks: &[EnergyBlock], window_blocks: usize) -> Vec<f64> {
    if blocks.is_empty() {
        return Vec::new();
    }
    let window_blocks = window_blocks.min(blocks.len()).max(1);
    blocks
        .windows(window_blocks)
        .filter_map(|window| {
            let sum_square = window.iter().map(|block| block.sum_square).sum::<f64>();
            let frames = window.iter().map(|block| block.frames).sum::<u64>();
            (frames > 0).then_some(sum_square / frames as f64)
        })
        .collect()
}

fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

fn loudness_lufs(mean_square: f64) -> Option<f32> {
    if mean_square <= f64::MIN_POSITIVE {
        return None;
    }
    let value = (-0.691 + 10.0 * mean_square.log10()) as f32;
    value.is_finite().then_some(value)
}

#[derive(Debug, Clone, Copy)]
struct LoudnessEvent {
    start_frame: u64,
    sound_id: SoundId,
    volume: f32,
    max_frames: usize,
}

#[derive(Debug, Clone, Copy)]
struct ActiveLoudnessVoice {
    next_output_frame: u64,
    sound_id: SoundId,
    sample_frame: usize,
    sample_end: usize,
    volume: f32,
}

pub fn analyze_chart_loudness(
    chart: &PlayableChart,
    samples: &SampleBank,
    sample_rate: u32,
) -> Option<LoudnessAnalysis> {
    let mut loudness = LoudnessAccumulator::new(sample_rate)?;

    let mut events = collect_loudness_events(chart, sample_rate);
    if events.is_empty() {
        return None;
    }
    // Match StopSameSound for both BGM and keysounds. Keep the last request
    // on a tie, even if it is silent. IDs sharing decoded PCM stay independent.
    events.sort_by_key(|event| (event.start_frame, event.sound_id.0));
    let mut next_start = HashMap::new();
    for event in events.iter_mut().rev() {
        if let Some(stop) = next_start.insert(event.sound_id, event.start_frame) {
            event.max_frames = usize::try_from(stop - event.start_frame).unwrap_or(usize::MAX);
        }
    }

    let duration_frames = analysis_duration_frames(chart, samples, sample_rate, &events);
    if duration_frames == 0 {
        return None;
    }

    let mut active = Vec::<ActiveLoudnessVoice>::new();
    let mut weighting = KWeighting::new(sample_rate);
    let mut mixed_chunk = vec![0.0f32; ANALYSIS_CHUNK_FRAMES * 2];
    let mut next_event = 0usize;
    let mut output_frame = 0u64;

    while output_frame < duration_frames {
        let chunk_frames = ((duration_frames - output_frame) as usize).min(ANALYSIS_CHUNK_FRAMES);
        let chunk_end_frame = output_frame + chunk_frames as u64;
        mixed_chunk[..chunk_frames * 2].fill(0.0);

        while next_event < events.len() && events[next_event].start_frame < chunk_end_frame {
            let event = events[next_event];
            if event.max_frames != 0 && event.volume > 0.0 && samples.get(event.sound_id).is_some()
            {
                let (start, end) = analysis_slice(chart, event.sound_id, sample_rate);
                active.push(ActiveLoudnessVoice {
                    next_output_frame: event.start_frame,
                    sound_id: event.sound_id,
                    sample_frame: start,
                    sample_end: end.min(start.saturating_add(event.max_frames)),
                    volume: event.volume,
                });
            }
            next_event += 1;
        }

        active.retain_mut(|voice| {
            let Some(sample) = samples.get(voice.sound_id) else {
                return false;
            };
            let end = voice.sample_end.min(sample.frame_count());
            if voice.sample_frame >= end {
                return false;
            }
            let start_offset = voice.next_output_frame.saturating_sub(output_frame) as usize;
            if start_offset >= chunk_frames {
                return true;
            }
            let mixed_frames = sample.mix_stereo_into(
                voice.sample_frame,
                voice.volume,
                &mut mixed_chunk[start_offset * 2
                    ..(start_offset + (chunk_frames - start_offset).min(end - voice.sample_frame))
                        * 2],
            );
            voice.sample_frame += mixed_frames;
            voice.next_output_frame += mixed_frames as u64;
            voice.sample_frame < end
        });

        loudness.push_chart_mix(mixed_chunk[..chunk_frames * 2].as_chunks::<2>().0, &mut weighting);
        output_frame = chunk_end_frame;
    }
    loudness.finish()
}

/// Decode 済み音源を、プレイの合成音声と同じゲーティング規則で解析する。
pub fn analyze_decoded_loudness(sample: &DecodedSample) -> Option<LoudnessAnalysis> {
    if sample.frame_count() == 0 {
        return None;
    }
    let mut loudness = LoudnessAccumulator::new(sample.sample_rate)?;
    for frame in 0..sample.frame_count() {
        let (left, right) = sample.sample_stereo(frame);
        loudness.push_stereo(left, right);
    }
    loudness.finish()
}

/// Decode 済みの選曲プレビューを解析し、loudness と sample peak の両方を満たす
/// 下げ方向のみのゲインを返す。
pub fn analyze_preview_loudness(sample: &DecodedSample) -> Option<PreviewLoudnessAnalysis> {
    let analysis = analyze_decoded_loudness(sample)?;
    let normalization_gain = normalization_gain_for_analysis(
        analysis,
        PREVIEW_TARGET_LUFS,
        PREVIEW_TARGET_LUFS,
        PREVIEW_PEAK_CEILING_DBFS,
        1.0,
        1.0,
    );

    Some(PreviewLoudnessAnalysis {
        loudness_lufs: analysis.loudness_lufs,
        short_term_lufs: analysis.short_term_lufs,
        peak_abs: analysis.peak_abs,
        normalization_gain,
    })
}

/// 全体 loudness だけがある場合の互換用: `PLAY_TARGET_LUFS` (-6) 基準の下げのみゲイン。
/// 譜面再生では短時間 loudness、sample peak、出力設定も使う [`PlayNormalization`] を使用する。
pub fn play_normalization_gain_for_loudness(loudness_lufs: f32) -> f32 {
    if !loudness_lufs.is_finite() {
        return 1.0;
    }
    10.0f32.powf((PLAY_TARGET_LUFS - loudness_lufs) / 20.0).min(1.0)
}

/// Full-volume chart gain. Requires the chart peak limiter on the output.
pub fn play_normalization_gain_for_analysis(analysis: LoudnessAnalysis) -> f32 {
    play_normalization_gain_for_analysis_with_output_gain(analysis, 1.0)
}

/// Static gain for a chart played with the stereo peak limiter enabled.
/// Split the output attenuation in dB equally between changing the audible level
/// and relaxing normalization. A fixed output target would cancel volume edits.
/// Quiet material can be boosted within both loudness and peak limits.
///
/// `output_gain` は正規化ゲイン以外の実効出力倍率。プレイ側では
/// `master_volume * max(key_volume, bgm_volume)` を渡す。
pub fn play_normalization_gain_for_analysis_with_output_gain(
    analysis: LoudnessAnalysis,
    output_gain: f32,
) -> f32 {
    let (output_gain, max_gain) = if output_gain.is_finite() && (0.0..=1.0).contains(&output_gain) {
        (output_gain, MAX_PLAY_GAIN)
    } else {
        // If the output level is unknown, retain full-scale attenuation only.
        (1.0, 1.0)
    };
    let target = (PLAY_FULL_VOLUME_LUFS - 10.0 * output_gain.log10()).min(PLAY_TARGET_LUFS);
    let short_term = (target + PLAY_SHORT_TERM_HEADROOM_LU)
        .min(PLAY_TARGET_LUFS + LONG_FORM_SHORT_TERM_HEADROOM_LU);
    normalization_gain_for_analysis(
        analysis,
        target,
        short_term,
        ChartPeakLimiter::CEILING_DBFS + PLAY_LIMITER_HEADROOM_DB,
        output_gain,
        max_gain,
    )
}

pub fn system_bgm_normalization_gain_for_analysis(analysis: LoudnessAnalysis) -> f32 {
    normalization_gain_for_analysis(
        analysis,
        PLAY_TARGET_LUFS,
        PLAY_TARGET_LUFS + LONG_FORM_SHORT_TERM_HEADROOM_LU,
        LONG_FORM_PEAK_CEILING_DBFS,
        1.0,
        1.0,
    )
}

fn normalization_gain_for_analysis(
    analysis: LoudnessAnalysis,
    integrated_target_lufs: f32,
    short_term_target_lufs: f32,
    peak_ceiling_dbfs: f32,
    output_gain: f32,
    max_gain: f32,
) -> f32 {
    if output_gain <= f32::MIN_POSITIVE
        || !analysis.loudness_lufs.is_finite()
        || !analysis.short_term_lufs.is_finite()
        || !analysis.peak_abs.is_finite()
        || analysis.peak_abs <= 0.0
    {
        return 1.0;
    }
    let change_db = (integrated_target_lufs - analysis.loudness_lufs)
        .min(short_term_target_lufs - analysis.short_term_lufs);
    let peak_ceiling = 10.0f32.powf(peak_ceiling_dbfs / 20.0);
    let peak_gain = peak_ceiling / (analysis.peak_abs * output_gain);
    10.0f32.powf(change_db / 20.0).min(peak_gain).min(max_gain)
}

fn collect_loudness_events(chart: &PlayableChart, sample_rate: u32) -> Vec<LoudnessEvent> {
    let mut events = Vec::new();
    for event in &chart.bgm_events {
        let volume =
            chart_channel_volume_factor(chart_volume_at_time(&chart.bgm_volume_events, event.time));
        events.push(LoudnessEvent {
            start_frame: time_to_frame(event.time, sample_rate),
            sound_id: event.sound,
            volume,
            max_frames: usize::MAX,
        });
    }

    for lane_notes in &chart.lane_notes {
        for note in lane_notes {
            if !note.kind.is_scheduled_keysound() {
                continue;
            }
            for sound_id in note.sounds() {
                let volume = chart_channel_volume_factor(chart_volume_at_time(
                    &chart.key_volume_events,
                    note.time,
                ));
                events.push(LoudnessEvent {
                    start_frame: time_to_frame(note.time, sample_rate),
                    sound_id,
                    volume,
                    max_frames: usize::MAX,
                });
            }
        }
    }

    events
}

fn analysis_duration_frames(
    chart: &PlayableChart,
    samples: &SampleBank,
    sample_rate: u32,
    events: &[LoudnessEvent],
) -> u64 {
    let chart_end = time_to_frame(chart.end_time, sample_rate);
    let sample_end = events
        .iter()
        .filter_map(|event| {
            let sample = samples.get(event.sound_id)?;
            let (start, end) = analysis_slice(chart, event.sound_id, sample_rate);
            Some(
                event
                    .start_frame
                    .saturating_add(end.min(sample.frame_count()).saturating_sub(start) as u64),
            )
        })
        .max()
        .unwrap_or(0);
    let max_duration = (MAX_ANALYSIS_DURATION_US as u128 * sample_rate as u128 / 1_000_000) as u64;
    chart_end.max(sample_end).min(max_duration)
}

fn analysis_slice(chart: &PlayableChart, sound_id: SoundId, sample_rate: u32) -> (usize, usize) {
    let sound =
        crate::queue::ScheduledSound::one_shot(0, sound_id, 1.0, 0.0).with_chart_slice(chart);
    sound
        .source_slice
        .map_or((0, usize::MAX), |slice| crate::sample::source_slice_frames(slice, sample_rate))
}

fn time_to_frame(time: TimeUs, sample_rate: u32) -> u64 {
    (time.0.max(0) as u128 * sample_rate as u128 / 1_000_000) as u64
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use bmz_chart::model::{
        BarLine, BgaAssetRef, ChartMetadata, LongNotePair, LongNoteStyle, NoteEvent, NoteKind,
        PlayableChart, SoundAssetRef, SoundEvent,
    };
    use bmz_core::chart::ChartIdentity;
    use bmz_core::ids::{NoteId, SoundId};
    use bmz_core::lane::Lane;
    use bmz_core::time::{ChartTick, TimeUs};

    use super::*;
    use crate::sample::{DecodedSample, SampleBank};

    #[test]
    fn integrated_only_compatibility_gain_uses_minus_six_target() {
        let at_target = play_normalization_gain_for_loudness(PLAY_TARGET_LUFS);
        assert!((at_target - 1.0).abs() < 0.001);

        let quieter = play_normalization_gain_for_loudness(-12.0);
        assert!((quieter - 1.0).abs() < 0.001);

        let louder = play_normalization_gain_for_loudness(0.0);
        assert!((louder - 10.0f32.powf(-6.0 / 20.0)).abs() < 0.001);
        assert!(louder < 1.0);

        let play_gain = play_normalization_gain_for_loudness(-6.0);
        assert!((play_gain - 1.0).abs() < 0.001);
    }

    #[test]
    fn play_peak_guard_accounts_for_downstream_output_gain_and_limiter_budget() {
        let analysis =
            LoudnessAnalysis { loudness_lufs: -20.0, short_term_lufs: -20.0, peak_abs: 8.0 };
        let peak_ceiling = 10.0f32.powf(4.0 / 20.0);

        let full_scale = play_normalization_gain_for_analysis(analysis);
        let quarter_scale = play_normalization_gain_for_analysis_with_output_gain(analysis, 0.25);

        assert!((analysis.peak_abs * full_scale - peak_ceiling).abs() < 0.001);
        assert!((analysis.peak_abs * quarter_scale * 0.25 - peak_ceiling).abs() < 0.001);
        assert!(quarter_scale > full_scale);
        assert_eq!(play_normalization_gain_for_analysis_with_output_gain(analysis, 0.0), 1.0);
        assert_eq!(
            play_normalization_gain_for_analysis_with_output_gain(analysis, f32::NAN),
            full_scale
        );
        let system = system_bgm_normalization_gain_for_analysis(analysis);
        assert!((analysis.peak_abs * system - 10.0f32.powf(-1.0 / 20.0)).abs() < 1e-6);
    }

    #[test]
    fn play_targets_loudness_even_when_a_brief_peak_exceeds_the_output_ceiling() {
        let analysis =
            LoudnessAnalysis { loudness_lufs: -10.4, short_term_lufs: -7.4, peak_abs: 2.55 };
        let gain = play_normalization_gain_for_analysis_with_output_gain(analysis, 0.64);
        assert!(analysis.peak_abs * gain * 0.64 > 1.0);
        let level = analysis.loudness_lufs + 20.0 * (gain * 0.64).log10();
        assert!((level + 15.4382).abs() < 0.001);
        let sustained = LoudnessAnalysis { short_term_lufs: -2.0, ..analysis };
        let sustained_gain = play_normalization_gain_for_analysis_with_output_gain(sustained, 0.64);
        let short = sustained.short_term_lufs + 20.0 * (sustained_gain * 0.64).log10();
        assert!((short + 11.4382).abs() < 0.001);
        assert!(sustained_gain < gain);
    }

    #[test]
    fn play_volume_stays_monotone_across_attenuation_and_boost() {
        for analysis in [
            LoudnessAnalysis { loudness_lufs: -2.0, short_term_lufs: -1.0, peak_abs: 2.0 },
            LoudnessAnalysis { loudness_lufs: -7.0, short_term_lufs: -1.0, peak_abs: 3.0 },
            LoudnessAnalysis { loudness_lufs: -18.0, short_term_lufs: -15.0, peak_abs: 6.0 },
            LoudnessAnalysis { loudness_lufs: -21.0, short_term_lufs: -16.0, peak_abs: 0.9 },
        ] {
            let mut previous = 0.0;
            for level in 0..=100 {
                let output = level as f32 / 100.0;
                let gain = play_normalization_gain_for_analysis_with_output_gain(analysis, output);
                assert!((0.0..=MAX_PLAY_GAIN).contains(&gain));
                assert!(output * gain + 1.0e-6 >= previous);
                previous = output * gain;
            }
        }
    }

    #[test]
    fn chart_boost_respects_the_cap_both_loudness_targets_and_raw_peak() {
        let quiet =
            LoudnessAnalysis { loudness_lufs: -31.0, short_term_lufs: -28.0, peak_abs: 0.2 };
        let gain_db = |a| 20.0 * play_normalization_gain_for_analysis(a).log10();
        assert!((gain_db(quiet) - 9.0).abs() < 1e-5);
        assert_eq!(system_bgm_normalization_gain_for_analysis(quiet), 1.0);
        for output in [0.0, -1.0, 1.1, f32::NAN] {
            assert_eq!(play_normalization_gain_for_analysis_with_output_gain(quiet, output), 1.0);
        }
        let integrated = LoudnessAnalysis { loudness_lufs: -17.5, short_term_lufs: -15.0, ..quiet };
        assert!((gain_db(integrated) - 4.0).abs() < 1e-5);
        let sustained = LoudnessAnalysis { short_term_lufs: -11.5, ..integrated };
        assert!((gain_db(sustained) - 2.0).abs() < 1e-5);
        let transient = LoudnessAnalysis { peak_abs: 1.0, ..quiet };
        assert!((gain_db(transient) - 4.0).abs() < 1e-5);
        for invalid in [
            LoudnessAnalysis { loudness_lufs: f32::NAN, ..quiet },
            LoudnessAnalysis { short_term_lufs: f32::NEG_INFINITY, ..quiet },
            LoudnessAnalysis { peak_abs: 0.0, ..quiet },
        ] {
            assert_eq!(play_normalization_gain_for_analysis(invalid), 1.0);
        }
    }

    #[test]
    fn chart_k_weighting_tracks_reference_tones_without_weighting_the_peak() {
        // FFmpeg ebur128, 4 s stereo sine, amplitude 0.1. Opposite phase
        // catches inadvertent mono summing or shared channel filter state.
        let mut chart = chart();
        chart.bgm_events.push(SoundEvent {
            tick: ChartTick(0),
            sub_tick: 0,
            time: TimeUs(0),
            sound: SoundId(1),
        });
        for (rate, hz, integrated, short) in [
            (44_100, 50.0, -24.632, -24.621),
            (48_000, 1_000.0, -20.000, -19.993),
            (96_000, 5_000.0, -16.710, -16.702),
        ] {
            let frames = (0..4 * rate)
                .flat_map(|i| {
                    let angle = std::f64::consts::TAU * hz * f64::from(i) / f64::from(rate);
                    let value = (0.1 * angle.sin()) as f32;
                    [value, -value]
                })
                .collect();
            let mut samples = SampleBank::default();
            samples.insert(SoundId(1), DecodedSample { channels: 2, sample_rate: rate, frames });
            let result = analyze_chart_loudness(&chart, &samples, rate).unwrap();
            assert!((result.loudness_lufs - integrated).abs() < 0.02, "{result:?}");
            assert!((result.short_term_lufs - short).abs() < 0.005, "{result:?}");
            assert!((result.peak_abs - 0.1).abs() < 1e-5, "{result:?}");
        }
    }

    #[test]
    fn preview_normalization_keeps_minus_six_target() {
        assert_eq!(PREVIEW_TARGET_LUFS, PLAY_TARGET_LUFS);

        let sample = DecodedSample { channels: 2, sample_rate: 48_000, frames: vec![0.5; 200] };
        let analysis = analyze_preview_loudness(&sample).unwrap();
        let expected_gain = play_normalization_gain_for_loudness(analysis.loudness_lufs);

        assert!((analysis.normalization_gain - expected_gain).abs() < 0.001);
    }

    #[test]
    fn preview_analysis_keeps_audio_below_target_at_unity() {
        let sample = DecodedSample { channels: 2, sample_rate: 48_000, frames: vec![0.1; 200] };

        let result = analyze_preview_loudness(&sample).unwrap();

        assert!(result.loudness_lufs < PREVIEW_TARGET_LUFS);
        assert!((result.normalization_gain - 1.0).abs() < 0.001);
    }

    #[test]
    fn preview_analysis_attenuates_loud_audio() {
        let sample = DecodedSample { channels: 2, sample_rate: 48_000, frames: vec![0.5; 200] };

        let result = analyze_preview_loudness(&sample).unwrap();
        let normalized_loudness = result.loudness_lufs + 20.0 * result.normalization_gain.log10();

        assert!(result.normalization_gain < 1.0);
        assert!((normalized_loudness - PREVIEW_TARGET_LUFS).abs() < 0.001);
    }

    #[test]
    fn preview_analysis_limits_isolated_peak_to_ceiling() {
        let mut frames = vec![0.01; 200];
        frames[100] = 1.0;
        let sample = DecodedSample { channels: 2, sample_rate: 48_000, frames };

        let result = analyze_preview_loudness(&sample).unwrap();
        let peak_ceiling = 10.0f32.powf(PREVIEW_PEAK_CEILING_DBFS / 20.0);

        assert!(result.loudness_lufs < PREVIEW_TARGET_LUFS);
        assert!(result.normalization_gain < 1.0);
        assert!((result.peak_abs * result.normalization_gain - peak_ceiling).abs() < 0.001);
    }

    #[test]
    fn preview_analysis_rejects_silence_and_repairs_non_finite_audio() {
        let empty = DecodedSample { channels: 2, sample_rate: 48_000, frames: Vec::new() };
        let silent = DecodedSample { channels: 2, sample_rate: 48_000, frames: vec![0.0; 200] };
        let nan = DecodedSample { channels: 2, sample_rate: 48_000, frames: vec![0.1, f32::NAN] };
        let infinite =
            DecodedSample { channels: 2, sample_rate: 48_000, frames: vec![0.1, f32::INFINITY] };

        assert_eq!(analyze_preview_loudness(&empty), None);
        assert_eq!(analyze_preview_loudness(&silent), None);
        assert_eq!(analyze_preview_loudness(&nan).unwrap().peak_abs, 0.1);
        assert_eq!(analyze_preview_loudness(&infinite).unwrap().peak_abs, 0.1);
    }

    #[test]
    fn corrupt_pcm_does_not_attenuate_the_entire_chart() {
        for channels in [1, 2, 3] {
            for offset in [0, 500] {
                let mut frames = vec![0.2; 1_000 * channels as usize];
                frames[offset..offset + 4].copy_from_slice(&[
                    6405.997,
                    f32::NAN,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                ]);
                let sample = DecodedSample { channels, sample_rate: 1_000, frames };
                let direct = analyze_decoded_loudness(&sample).unwrap();
                assert_eq!(direct.peak_abs, 0.2);
                let mut bank = SampleBank::default();
                bank.insert(SoundId(1), sample);
                let mut chart = chart();
                chart.bgm_events.push(SoundEvent {
                    tick: ChartTick(0),
                    sub_tick: 0,
                    time: TimeUs(0),
                    sound: SoundId(1),
                });
                let analysis = analyze_chart_loudness(&chart, &bank, 1_000).unwrap();
                assert_eq!(analysis.peak_abs, 0.2);
                // Only the undamaged signal should determine the gain.
                let clean = analyze_decoded_loudness(&DecodedSample {
                    channels,
                    sample_rate: 1_000,
                    frames: vec![0.2; 1_000 * channels as usize],
                })
                .unwrap();
                assert!(
                    (play_normalization_gain_for_analysis(analysis)
                        - play_normalization_gain_for_analysis(clean))
                    .abs()
                        < 0.005
                );
                assert!(
                    (play_normalization_gain_for_analysis_with_output_gain(analysis, 0.64)
                        - play_normalization_gain_for_analysis_with_output_gain(clean, 0.64))
                    .abs()
                        < 0.005
                );
                let mut engine = crate::engine::AudioEngine::new(1_000);
                engine.samples = bank;
                engine.schedule_all([crate::queue::ScheduledSound::one_shot(
                    0,
                    SoundId(1),
                    1.0,
                    0.0,
                )]);
                let mut output = vec![0.0; 2_000];
                engine.render_stereo(0, &mut output);
                assert!(output.iter().all(|v| v.is_finite() && v.abs() <= 0.2));
            }
        }
    }

    #[test]
    fn normal_overshoot_and_layered_peaks_remain_protected() {
        let mut sample =
            DecodedSample { channels: 1, sample_rate: 1_000, frames: vec![0.1; 1_000] };
        sample.frames[..3].copy_from_slice(&[1.1, -1.2, 1.36]);
        let analysis = analyze_decoded_loudness(&sample).unwrap();
        assert_eq!(analysis.peak_abs, 1.36);
        let ceiling = 10.0f32.powf(-1.0 / 20.0);
        let play_peak = play_normalization_gain_for_analysis(analysis) * analysis.peak_abs;
        assert!((play_peak - 10.0f32.powf(4.0 / 20.0)).abs() < 1e-5);
        assert!(
            (system_bgm_normalization_gain_for_analysis(analysis) - ceiling / 1.36).abs() < 1e-6
        );
        let mut bank = SampleBank::default();
        let sample = std::sync::Arc::new(sample);
        let mut chart = chart();
        // Separate WAV IDs can intentionally layer the very same PCM.
        for id in 0..10 {
            bank.insert_shared_region(SoundId(id), sample.clone(), 0, sample.frame_count());
            chart.bgm_events.push(SoundEvent {
                tick: ChartTick(0),
                sub_tick: 0,
                time: TimeUs(0),
                sound: SoundId(id),
            });
        }
        let analysis = analyze_chart_loudness(&chart, &bank, 1_000).unwrap();
        assert!((analysis.peak_abs - 13.6).abs() < 1e-5);
        assert!(
            (play_normalization_gain_for_analysis(analysis) * analysis.peak_abs
                - 10.0f32.powf(4.0 / 20.0))
            .abs()
                < 1e-5
        );
    }

    #[test]
    fn gated_analysis_ignores_a_long_silent_tail() {
        let sample_rate = 1_000;
        let loud = stereo_frames(0.75, 3 * sample_rate as usize);
        let mut with_tail = loud.clone();
        with_tail.extend(stereo_frames(0.0, 15 * sample_rate as usize));

        let loud =
            analyze_decoded_loudness(&DecodedSample { channels: 2, sample_rate, frames: loud })
                .unwrap();
        let with_tail = analyze_decoded_loudness(&DecodedSample {
            channels: 2,
            sample_rate,
            frames: with_tail,
        })
        .unwrap();

        assert!((loud.loudness_lufs - with_tail.loudness_lufs).abs() < 0.5);
        assert!((loud.short_term_lufs - with_tail.short_term_lufs).abs() < 0.001);
    }

    #[test]
    fn preview_short_term_guard_is_stricter_than_long_form_audio() {
        let sample_rate = 1_000;
        let mut frames = stereo_frames(0.5, 3 * sample_rate as usize);
        frames.extend(stereo_frames(0.2, 30 * sample_rate as usize));
        let sample = DecodedSample { channels: 2, sample_rate, frames };

        let preview = analyze_preview_loudness(&sample).unwrap();
        let long_form = analyze_decoded_loudness(&sample).unwrap();
        let play_gain = play_normalization_gain_for_analysis_with_output_gain(long_form, 0.1);

        assert!(preview.loudness_lufs < PREVIEW_TARGET_LUFS);
        assert!(preview.short_term_lufs > PREVIEW_TARGET_LUFS);
        assert!(preview.normalization_gain < 1.0);
        assert!((long_form.short_term_lufs + 20.0 * play_gain.log10() + 3.0).abs() < 0.001);
        assert_eq!(system_bgm_normalization_gain_for_analysis(long_form), 1.0);
    }

    #[test]
    fn chart_loudness_uses_bgm_and_scheduled_keysounds_once_per_note() {
        let mut samples = SampleBank::default();
        samples.insert(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.25; 48] },
        );
        samples.insert(
            SoundId(2),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.25; 48] },
        );
        samples.insert(
            SoundId(3),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0; 48] },
        );

        let mut chart = chart();
        chart.bgm_events.push(SoundEvent {
            tick: ChartTick(0),
            sub_tick: 0,
            time: TimeUs(0),
            sound: SoundId(1),
        });
        let long_start = NoteEvent {
            id: NoteId(2),
            lane: Lane::Key1,
            kind: NoteKind::LongStart,
            tick: ChartTick(96),
            sub_tick: 0,
            time: TimeUs(500_000),
            sound: Some(SoundId(2)),
            layered_sounds: vec![SoundId(1)],
            damage: None,
        };
        let long_end = NoteEvent {
            id: NoteId(3),
            kind: NoteKind::LongEnd,
            tick: ChartTick(192),
            sub_tick: 0,
            time: TimeUs(1_000_000),
            layered_sounds: Vec::new(),
            ..long_start.clone()
        };
        chart.long_notes.push(LongNotePair {
            lane: Lane::Key1,
            style: LongNoteStyle::ChannelPair,
            mode: None,
            start_note_id: long_start.id,
            end_note_id: long_end.id,
            start_tick: long_start.tick,
            start_sub_tick: 0,
            end_tick: long_end.tick,
            end_sub_tick: 0,
            start_time: long_start.time,
            end_time: long_end.time,
            sound: long_start.sound,
        });
        chart.lane_notes[Lane::Key1.index()].extend([long_start, long_end.clone()]);
        chart.lane_notes[Lane::Key2.index()].push(NoteEvent {
            id: NoteId(1),
            lane: Lane::Key2,
            kind: NoteKind::Tap,
            tick: ChartTick(0),
            sub_tick: 0,
            time: TimeUs(0),
            ..long_end.clone()
        });
        for (index, kind) in [
            NoteKind::Invisible,
            NoteKind::Mine,
            NoteKind::Potion,
            NoteKind::DummyTap,
            NoteKind::DummyLongStart,
            NoteKind::DummyLongEnd,
            NoteKind::DummyMine,
            NoteKind::DummyPotion,
            NoteKind::FreeZoneEnd,
        ]
        .into_iter()
        .enumerate()
        {
            chart.lane_notes[Lane::Key3.index()].push(NoteEvent {
                id: NoteId(4 + index as u32),
                lane: Lane::Key3,
                kind,
                sound: Some(SoundId(3)),
                ..long_end.clone()
            });
        }
        chart.end_time = TimeUs(1_001_000);

        let analysis = analyze_chart_loudness(&chart, &samples, 48_000).unwrap();
        assert_eq!(analysis.peak_abs, 0.5);
        let events = collect_loudness_events(&chart, 48_000);
        assert_eq!(
            events.iter().map(|event| (event.start_frame, event.sound_id)).collect::<Vec<_>>(),
            [
                (0, SoundId(1)),      // BGM
                (24_000, SoundId(2)), // LN start
                (24_000, SoundId(1)), // LN start layer
                (48_000, SoundId(2)), // LN end
                (0, SoundId(2)),      // Tap
            ],
        );
    }

    #[test]
    fn chart_analysis_matches_mixer_restarts_within_and_across_chunks() {
        use crate::engine::AudioEngine;
        use crate::queue::{RestartPolicy, ScheduledSound};

        let rate = 1_000;
        let mut chart = chart();
        let mut engine = AudioEngine::new(rate);
        engine.insert_sample(
            SoundId(1),
            DecodedSample { channels: 1, sample_rate: rate, frames: vec![0.5; 3_000] },
        );
        // A BGM retrigger one frame before the chunk boundary, then a chord
        // of five identical key sounds over a louder BGM on the same frame.
        for frame in [0, 2_047, 2_049] {
            chart.bgm_events.push(SoundEvent {
                tick: ChartTick(0),
                sub_tick: 0,
                time: TimeUs(frame * 1_000),
                sound: SoundId(1),
            });
        }
        chart.key_volume_events.push(bmz_chart::model::ChartVolumeEvent {
            tick: ChartTick(0),
            time: TimeUs(0),
            value: 128,
        });
        for lane in [Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4, Lane::Key5] {
            chart.lane_notes[lane.index()].push(NoteEvent {
                id: NoteId(lane.index() as u32),
                lane,
                kind: NoteKind::Tap,
                tick: ChartTick(0),
                sub_tick: 0,
                time: TimeUs(2_049_000),
                sound: Some(SoundId(1)),
                layered_sounds: vec![],
                damage: None,
            });
        }
        let actual = analyze_chart_loudness(&chart, &engine.samples, rate).unwrap();
        engine.schedule_all(collect_loudness_events(&chart, rate).into_iter().map(|event| {
            ScheduledSound {
                restart_policy: RestartPolicy::StopSameSound,
                ..ScheduledSound::one_shot(event.start_frame, event.sound_id, event.volume, 0.0)
            }
        }));
        let mut pcm =
            DecodedSample { channels: 2, sample_rate: rate, frames: vec![0.0; 5_049 * 2] };
        engine.render_stereo(0, &mut pcm.frames);
        assert_eq!(pcm.frames[2_048 * 2], 0.5);
        assert!(pcm.frames[2_049 * 2] > 0.0 && pcm.frames[2_049 * 2] < 0.5);
        let expected = analyze_decoded_loudness(&pcm).unwrap();
        assert_eq!(actual.peak_abs, 0.5);
        assert_eq!(actual, expected);
    }

    #[test]
    fn chunked_chart_analysis_matches_frame_by_frame_reference() {
        let mut samples = SampleBank::default();
        samples.insert(
            SoundId(1),
            DecodedSample {
                channels: 2,
                sample_rate: 48_000,
                frames: (0..10_000).map(|index| (index % 97) as f32 / 97.0 - 0.5).collect(),
            },
        );
        samples.insert(
            SoundId(2),
            DecodedSample {
                channels: 1,
                sample_rate: 48_000,
                frames: (0..3_000).map(|index| (index % 53) as f32 / 106.0).collect(),
            },
        );
        samples.insert(
            SoundId(3),
            DecodedSample {
                channels: 3,
                sample_rate: 48_000,
                frames: (0..9_000).map(|index| (index % 71) as f32 / 142.0 - 0.25).collect(),
            },
        );

        let mut chart = chart();
        chart.bgm_events.extend([
            SoundEvent { tick: ChartTick(0), sub_tick: 0, time: TimeUs(0), sound: SoundId(1) },
            SoundEvent { tick: ChartTick(1), sub_tick: 0, time: TimeUs(42_666), sound: SoundId(1) },
            SoundEvent { tick: ChartTick(1), sub_tick: 0, time: TimeUs(42_667), sound: SoundId(3) },
        ]);
        chart.lane_notes[0].push(NoteEvent {
            id: NoteId(1),
            lane: bmz_core::lane::Lane::Key1,
            kind: NoteKind::Tap,
            tick: ChartTick(0),
            sub_tick: 0,
            time: TimeUs(20_000),
            sound: Some(SoundId(2)),
            layered_sounds: Vec::new(),
            damage: None,
        });
        chart.end_time = TimeUs(150_000);

        let chunked = analyze_chart_loudness(&chart, &samples, 48_000).unwrap();
        let reference = analyze_chart_loudness_frame_reference(&chart, &samples, 48_000).unwrap();

        assert!((chunked.loudness_lufs - reference.loudness_lufs).abs() < 0.000_001);
        assert!((chunked.short_term_lufs - reference.short_term_lufs).abs() < 0.000_001);
        assert!((chunked.peak_abs - reference.peak_abs).abs() < 0.000_001);
        assert!(
            (play_normalization_gain_for_analysis(chunked)
                - play_normalization_gain_for_analysis(reference))
            .abs()
                < 0.000_001
        );
    }

    fn analyze_chart_loudness_frame_reference(
        chart: &PlayableChart,
        samples: &SampleBank,
        sample_rate: u32,
    ) -> Option<LoudnessAnalysis> {
        #[derive(Clone, Copy)]
        struct ReferenceVoice {
            sound_id: SoundId,
            sample_frame: usize,
            volume: f32,
        }

        let mut loudness = LoudnessAccumulator::new(sample_rate)?;
        let mut weighting = KWeighting::new(sample_rate);
        let mut events = collect_loudness_events(chart, sample_rate);
        if events.is_empty() {
            return None;
        }
        events.sort_by_key(|event| (event.start_frame, event.sound_id.0));
        let duration_frames = analysis_duration_frames(chart, samples, sample_rate, &events);
        let mut active = Vec::<ReferenceVoice>::new();
        let mut next_event = 0usize;

        for absolute_frame in 0..duration_frames {
            while next_event < events.len() && events[next_event].start_frame <= absolute_frame {
                let event = events[next_event];
                active.retain(|voice| voice.sound_id != event.sound_id);
                if samples.get(event.sound_id).is_some() && event.volume > 0.0 {
                    active.push(ReferenceVoice {
                        sound_id: event.sound_id,
                        sample_frame: 0,
                        volume: event.volume,
                    });
                }
                next_event += 1;
            }

            let mut left = 0.0f32;
            let mut right = 0.0f32;
            active.retain_mut(|voice| {
                let Some(sample) = samples.get(voice.sound_id) else {
                    return false;
                };
                if voice.sample_frame >= sample.frame_count() {
                    return false;
                }
                let (sample_left, sample_right) = sample.sample_stereo(voice.sample_frame);
                left += sample_left * voice.volume;
                right += sample_right * voice.volume;
                voice.sample_frame += 1;
                voice.sample_frame < sample.frame_count()
            });
            loudness.push_chart_mix(&[[left, right]], &mut weighting);
        }
        loudness.finish()
    }

    fn stereo_frames(value: f32, frame_count: usize) -> Vec<f32> {
        std::iter::repeat_n([value, value], frame_count).flatten().collect()
    }

    fn chart() -> PlayableChart {
        PlayableChart {
            identity: ChartIdentity { file_md5: [0; 16], file_sha256: [0; 32] },
            metadata: ChartMetadata {
                source_format: Default::default(),
                title: String::new(),
                subtitle: String::new(),
                artist: String::new(),
                subartist: String::new(),
                genre: String::new(),
                difficulty_name: String::new(),
                judge_rank: None,
                judge_rank_spec: None,
                legacy_judge_rank_spec: None,
                lr2_rank: None,
                play_level: String::new(),
                initial_bpm: 120.0,
                total: None,
                stage_file: String::new(),
                banner_file: String::new(),
                backbmp_file: String::new(),
                preview_file: String::new(),
                volwav_percent: 100,
                has_bga: false,
                has_bms_random: false,
                source_url: String::new(),
                append_url: String::new(),
                bms_headers: BTreeMap::new(),
                miss_text: None,
                key_mode: bmz_core::lane::KeyMode::K7,
                long_note_mode: bmz_chart::model::LongNoteMode::Ln,
                long_note_mode_defined: false,
                ..ChartMetadata::default()
            },
            lane_notes: std::array::from_fn(|_| Vec::new()),
            long_notes: Vec::new(),
            bgm_events: Vec::new(),
            bga_events: Vec::new(),
            timing_events: Vec::new(),
            scroll_events: Vec::new(),
            speed_events: Vec::new(),
            judge_rank_events: Vec::new(),
            bgm_volume_events: Vec::new(),
            key_volume_events: Vec::new(),
            text_events: Vec::new(),
            bga_opacity_events: Vec::new(),
            bga_argb_events: Vec::new(),
            swbga_definitions: Vec::new(),
            bga_keybound_events: Vec::new(),
            bga_asset_by_bmp_key: HashMap::new(),
            bar_lines: Vec::<BarLine>::new(),
            sounds: vec![
                SoundAssetRef { id: SoundId(1), path: "bgm.wav".into(), slice: None },
                SoundAssetRef { id: SoundId(2), path: "key.wav".into(), slice: None },
            ],
            bga_assets: Vec::<BgaAssetRef>::new(),
            total_notes: 1,
            end_time: TimeUs(0),
        }
    }
}
