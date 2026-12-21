use std::cell::{Cell, RefCell};
use std::sync::Arc;

use bmz_audio::command::{AudioEngineCommand, AudioEngineHandle, SoundPlaybackWatch};
use bmz_audio::loudness::{
    MusicNormalization, analyze_decoded_loudness, play_normalization_gain_for_analysis,
};
use bmz_audio::sample::DecodedSample;
use bmz_core::ids::SoundId;

/// 選曲プレビュー用の予約 SoundId。システム音 (100_000 帯) および chart キー音と衝突しない。
pub const CHART_PREVIEW_SOUND_ID: SoundId = SoundId(100_050);
const CHART_PREVIEW_SOUND_IDS: [SoundId; 4] =
    [SoundId(100_050), SoundId(100_051), SoundId(100_052), SoundId(100_053)];
const CHART_PREVIEW_ATTACK_FADE_MS: u32 = 10;
const CHART_PREVIEW_RELEASE_FADE_MS: u32 = 10;
const VOLUME_EPSILON: f32 = 0.000_1;

/// The selection cache, active preview and audio thread share immutable PCM.
/// Prepare both playback modes on the loading worker, even if normalization is currently off.
#[derive(Clone)]
pub struct PreparedSelectPreview {
    pub(crate) sample: Arc<DecodedSample>,
    pub(crate) normalization: MusicNormalization,
}

impl PreparedSelectPreview {
    /// Accept PCM already rendered or decoded with size checks at the output rate.
    pub fn from_output_sample(sample: impl Into<Arc<DecodedSample>>) -> Self {
        let sample = sample.into();
        let normalization = analyze_decoded_loudness(&sample)
            .map(|analysis| {
                tracing::debug!(
                    loudness_lufs = analysis.loudness_lufs,
                    short_term_lufs = analysis.short_term_lufs,
                    sample_peak = analysis.peak_abs,
                    normalization_gain = play_normalization_gain_for_analysis(analysis),
                    "analyzed select preview loudness"
                );
                MusicNormalization::prepare(&sample, analysis)
            })
            .unwrap_or(MusicNormalization::Gain(1.0));
        Self { sample, normalization }
    }

    pub(crate) fn pcm_bytes(&self) -> usize {
        // Processed.original shares the same allocation as self.sample.
        let extra = self.normalization.replacement(true).map_or(0, |s| s.frames.capacity());
        (self.sample.frames.capacity() + extra) * size_of::<f32>()
    }
}

/// 選曲画面のプレビュー音源を system audio engine 上で再生する。
pub struct SelectChartPreview {
    engine: AudioEngineHandle,
    active_slot: Cell<Option<usize>>,
    last_volume: Cell<Option<f32>>,
    normalization: RefCell<MusicNormalization>,
    normalization_enabled: Cell<bool>,
    playback_watch: RefCell<Option<SoundPlaybackWatch>>,
}

impl SelectChartPreview {
    pub fn new(engine: AudioEngineHandle) -> Self {
        let commands = CHART_PREVIEW_SOUND_IDS
            .iter()
            .copied()
            .map(|id| AudioEngineCommand::ReserveSampleSlot { id })
            .collect::<Vec<_>>();
        engine.push_commands(commands);
        Self {
            engine,
            active_slot: Cell::new(None),
            last_volume: Cell::new(None),
            normalization: RefCell::new(MusicNormalization::Gain(1.0)),
            normalization_enabled: Cell::new(false),
            playback_watch: RefCell::new(None),
        }
    }

    pub fn stop(&self) {
        if self.active_slot.get().is_none() {
            return;
        }
        let commands = CHART_PREVIEW_SOUND_IDS
            .iter()
            .copied()
            .map(|id| AudioEngineCommand::StopSound { id })
            .collect::<Vec<_>>();
        if self.engine.push_commands(commands) {
            self.active_slot.set(None);
            self.last_volume.set(None);
            self.normalization.replace(MusicNormalization::Gain(1.0));
            self.playback_watch.replace(None);
        }
    }

    pub fn is_finished(&self) -> bool {
        self.playback_watch.borrow().as_ref().is_some_and(SoundPlaybackWatch::is_finished)
    }

    pub fn set_volume(&self, volume: f32) {
        self.set_mix(volume, self.normalization_enabled.get());
    }

    pub fn set_mix(&self, volume: f32, normalize: bool) {
        let Some(active_slot) = self.active_slot.get() else {
            return;
        };
        let id = CHART_PREVIEW_SOUND_IDS[active_slot];
        let normalization = self.normalization.borrow();
        let volume = preview_volume(volume, &normalization, normalize);
        let changed = self.normalization_enabled.get() != normalize;
        let applied = if changed && let Some(sample) = normalization.replacement(normalize) {
            // Keep the current slot, playback position, fade and one-shot watch.
            self.engine.push_commands(vec![
                AudioEngineCommand::InsertPreparedSample { id, sample: Arc::clone(sample) },
                AudioEngineCommand::SetSoundVolume { id, volume },
            ])
        } else if self.last_volume.get().is_some_and(|last| volume_matches(last, volume)) {
            self.normalization_enabled.set(normalize);
            return;
        } else {
            self.engine.set_sound_volume(id, volume)
        };
        if applied {
            self.last_volume.set(Some(volume));
            self.normalization_enabled.set(normalize);
        }
    }

    pub fn output_sample_rate(&self) -> u32 {
        self.engine.output_sample_rate()
    }

    pub(crate) fn engine(&self) -> AudioEngineHandle {
        self.engine.clone()
    }

    pub fn play_sample(&self, sample: DecodedSample, volume: f32, loop_playback: bool) -> bool {
        self.play_prepared(
            PreparedSelectPreview {
                sample: Arc::new(sample),
                normalization: MusicNormalization::Gain(1.0),
            },
            volume,
            loop_playback,
            false,
        )
    }

    pub fn play_prepared(
        &self,
        prepared: PreparedSelectPreview,
        volume: f32,
        loop_playback: bool,
        normalize: bool,
    ) -> bool {
        let output_sample_rate = self.engine.output_sample_rate();
        let PreparedSelectPreview { sample, normalization } = prepared;
        let sample = normalization.replacement(normalize).cloned().unwrap_or(sample);
        let volume = preview_volume(volume, &normalization, normalize);
        let fade_in_frames = attack_fade_frames(output_sample_rate);
        let fade_out_frames = release_fade_frames(output_sample_rate);
        let next_slot = self.next_slot();
        let next_id = CHART_PREVIEW_SOUND_IDS[next_slot];
        let mut commands = Vec::with_capacity(5);
        if let Some(active_slot) = self.active_slot.get() {
            commands.push(AudioEngineCommand::StopSoundWithFadeOut {
                id: CHART_PREVIEW_SOUND_IDS[active_slot],
                fade_out_frames,
            });
        }
        commands.extend([
            AudioEngineCommand::StopSound { id: next_id },
            self.engine.prepared_sample_command(next_id, sample),
            AudioEngineCommand::PlayNowWithFadeIn {
                sound_id: next_id,
                volume,
                loop_playback,
                fade_in_frames,
            },
        ]);
        let watch = if loop_playback {
            None
        } else {
            let (command, watch) = AudioEngineCommand::watch_sound(next_id);
            commands.push(command);
            Some(watch)
        };
        if self.engine.push_commands(commands) {
            self.active_slot.set(Some(next_slot));
            self.last_volume.set(Some(volume));
            self.normalization_enabled.set(normalize);
            self.normalization.replace(normalization);
            self.playback_watch.replace(watch);
            true
        } else {
            false
        }
    }

    fn next_slot(&self) -> usize {
        self.active_slot.get().map(|slot| (slot + 1) % CHART_PREVIEW_SOUND_IDS.len()).unwrap_or(0)
    }
}

fn attack_fade_frames(sample_rate: u32) -> u32 {
    if sample_rate == 0 {
        return 0;
    }
    (sample_rate / 1_000).saturating_mul(CHART_PREVIEW_ATTACK_FADE_MS).max(1)
}

fn release_fade_frames(sample_rate: u32) -> u32 {
    if sample_rate == 0 {
        return 0;
    }
    (sample_rate / 1_000).saturating_mul(CHART_PREVIEW_RELEASE_FADE_MS).max(1)
}

fn preview_volume(volume: f32, normalization: &MusicNormalization, enabled: bool) -> f32 {
    normalize_volume(volume) * if enabled { normalization.volume_gain() } else { 1.0 }
}

fn normalize_volume(volume: f32) -> f32 {
    if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 }
}

fn volume_matches(left: f32, right: f32) -> bool {
    (left - right).abs() <= VOLUME_EPSILON
}

#[cfg(test)]
mod tests {
    use bmz_audio::engine::AudioEngine;

    use super::*;

    #[test]
    fn chart_preview_sound_id_avoids_system_and_chart_ranges() {
        const { assert!(CHART_PREVIEW_SOUND_ID.0 >= 100_050) };
        const { assert!((CHART_PREVIEW_SOUND_ID.0 as usize) < 10_000_000) };
    }

    #[test]
    fn stop_is_noop_without_loaded_sample() {
        let engine = AudioEngineHandle::new(AudioEngine::default());
        let preview = SelectChartPreview::new(engine);
        preview.stop();
    }

    #[test]
    fn set_volume_updates_looping_preview_voice() {
        let engine = AudioEngineHandle::new(AudioEngine::new(1_000));
        let mut processor = engine.processor();
        let preview = SelectChartPreview::new(engine);
        assert!(preview.play_sample(
            DecodedSample { channels: 1, sample_rate: 1_000, frames: vec![1.0, 1.0] },
            1.0,
            true,
        ));

        let mut output = vec![0.0; 2];
        processor.render_stereo(0, &mut output);
        preview.set_volume(0.25);
        let mut output = vec![0.0; 2];
        processor.render_stereo(10, &mut output);

        assert_eq!(output, vec![0.25, 0.25]);
    }

    #[test]
    fn set_volume_skips_redundant_updates() {
        let engine = AudioEngineHandle::new(AudioEngine::new(1_000));
        let preview = SelectChartPreview::new(engine.clone());
        assert!(preview.play_sample(
            DecodedSample { channels: 1, sample_rate: 1_000, frames: vec![1.0, 1.0] },
            0.5,
            true,
        ));

        preview.set_volume(0.5);
        preview.set_volume(0.5 + VOLUME_EPSILON / 2.0);

        assert_eq!(engine.diagnostics().submitted, 7);
        preview.set_volume(0.5 + VOLUME_EPSILON * 1.25);
        assert_eq!(engine.diagnostics().submitted, 8);
    }

    #[test]
    fn play_sample_uses_short_attack_fade() {
        let engine = AudioEngineHandle::new(AudioEngine::new(1_000));
        let mut processor = engine.processor();
        let preview = SelectChartPreview::new(engine);
        assert!(preview.play_sample(
            DecodedSample { channels: 1, sample_rate: 1_000, frames: vec![1.0, 1.0] },
            1.0,
            true,
        ));

        let mut output = vec![0.0; 2];
        processor.render_stereo(0, &mut output);
        assert_eq!(output, vec![0.0, 0.0]);

        let mut output = vec![0.0; 2];
        processor.render_stereo(10, &mut output);
        assert_eq!(output, vec![1.0, 1.0]);
    }

    #[test]
    fn play_sample_fades_out_previous_slot_while_new_slot_fades_in() {
        let engine = AudioEngineHandle::new(AudioEngine::new(1_000));
        let mut processor = engine.processor();
        let preview = SelectChartPreview::new(engine);
        assert!(preview.play_sample(
            DecodedSample { channels: 1, sample_rate: 1_000, frames: vec![1.0; 32] },
            1.0,
            true,
        ));
        let mut output = vec![0.0; 20];
        processor.render_stereo(0, &mut output);

        assert!(preview.play_sample(
            DecodedSample { channels: 1, sample_rate: 1_000, frames: vec![0.5; 32] },
            1.0,
            true,
        ));
        let mut output = vec![0.0; 22];
        processor.render_stereo(10, &mut output);

        assert!(output[0] > 0.9, "old preview should start release near its current level");
        assert!(
            output[20] >= 0.49 && output[20] <= 0.51,
            "new preview should finish attack after the short crossfade"
        );
    }

    #[test]
    fn prepared_preview_toggles_without_restarting_or_losing_the_one_shot_watch() {
        let engine = AudioEngineHandle::new(AudioEngine::new(1_000));
        let mut processor = engine.processor();
        let preview = SelectChartPreview::new(engine.clone());
        let frames = (1..=20).map(|n| n as f32 / 1_000.0).collect::<Vec<_>>();
        let prepared = PreparedSelectPreview::from_output_sample(DecodedSample {
            channels: 1,
            sample_rate: 1_000,
            frames: frames.clone(),
        });
        let cached = prepared.clone();
        assert!(Arc::ptr_eq(&cached.sample, &prepared.sample));
        assert!(Arc::ptr_eq(
            cached.normalization.replacement(true).unwrap(),
            prepared.normalization.replacement(true).unwrap()
        ));
        assert!(preview.play_prepared(prepared, 0.5, false, true));
        assert!(processor.render_stereo(0, &mut [0.0; 20]));
        for (i, enabled) in (10..20).zip([true, false, true, true, false].into_iter().cycle()) {
            let volume = if i == 12 { 0.0 } else { 0.5 };
            preview.set_mix(volume, enabled);
            let submitted = engine.diagnostics().submitted;
            preview.set_mix(volume, enabled);
            assert_eq!(engine.diagnostics().submitted, submitted);
            assert!(!preview.is_finished());
            let mut frame = [0.0; 2];
            assert!(processor.render_stereo(i as u64, &mut frame));
            let gain = if enabled { bmz_audio::loudness::MAX_PLAY_GAIN } else { 1.0 };
            assert_eq!(frame, [frames[i] * gain * volume; 2]);
        }
        assert!(preview.is_finished());
        assert_eq!(cached.sample.frames, frames);
        assert!(preview.play_prepared(cached, 1.0, true, false));
        let mut looped = [0.0; 42];
        assert!(processor.render_stereo(20, &mut looped));
        assert_eq!(looped[40], frames[0]);
        assert!(!preview.is_finished());
    }

    #[test]
    fn normalized_preview_loops_the_prepared_peak_without_repeating_the_attack() {
        let engine = AudioEngineHandle::new(AudioEngine::new(1_000));
        let mut processor = engine.processor();
        let preview = SelectChartPreview::new(engine);
        let mut frames = vec![0.01; 64];
        frames[21] = 1.0;
        let prepared = PreparedSelectPreview::from_output_sample(DecodedSample {
            channels: 1,
            sample_rate: 1_000,
            frames,
        });
        assert!(preview.play_prepared(prepared, 0.5, true, true));
        let mut output = [0.0; 64 * 2 * 3];
        assert!(processor.render_stereo(0, &mut output));
        let [first, second, third] = output.as_chunks::<128>().0 else { unreachable!() };
        assert!(first[0] < second[0]);
        assert_eq!(&first[20..], &second[20..]);
        assert_eq!(second, third);
        assert!((second[42] - 0.5 * 10.0_f32.powf(-2.0 / 20.0)).abs() < 1e-6);
        assert!(!preview.is_finished());
    }

    #[test]
    fn prepared_preview_attenuates_after_resampling_and_preserves_the_raw_mix() {
        let sample =
            DecodedSample { channels: 2, sample_rate: 500, frames: [0.5, -0.5].repeat(20) };
        let prepared = PreparedSelectPreview::from_output_sample(sample.resampled_to(1_000));
        assert_eq!(prepared.sample.sample_rate, 1_000);
        assert_eq!(prepared.sample.frame_count(), 40);
        assert!(prepared.normalization.replacement(true).is_none());
        let gain = prepared.normalization.volume_gain();
        assert!(gain > 0.0 && gain < 1.0);
        let engine = AudioEngineHandle::new(AudioEngine::new(1_000));
        let mut processor = engine.processor();
        let preview = SelectChartPreview::new(engine);
        assert!(preview.play_prepared(prepared, 0.5, true, true));
        assert!(processor.render_stereo(0, &mut [0.0; 20]));
        for (i, enabled) in [true, false, true].into_iter().enumerate() {
            preview.set_mix(0.5, enabled);
            let mut frame = [0.0; 2];
            assert!(processor.render_stereo(10 + i as u64, &mut frame));
            let value = if enabled { 0.25 * gain } else { 0.25 };
            assert_eq!(frame, [value, -value]);
        }
    }

    #[test]
    fn play_sample_prepares_sample_at_engine_output_rate() {
        let engine = AudioEngineHandle::new(AudioEngine::new(2_000));
        let mut processor = engine.processor();
        let preview = SelectChartPreview::new(engine.clone());

        assert!(preview.play_sample(
            DecodedSample { channels: 1, sample_rate: 1_000, frames: vec![0.0, 1.0] },
            1.0,
            true,
        ));
        processor.apply_pending_commands_for_tests();

        let (_, samples) = engine.clone_sample_bank().unwrap();
        let sample = samples.get(CHART_PREVIEW_SOUND_ID).unwrap();
        assert_eq!(sample.sample_rate(), 2_000);
        assert_eq!(
            (0..sample.frame_count())
                .map(|frame| sample.sample_stereo(frame).0)
                .collect::<Vec<_>>(),
            vec![0.0, 0.5, 1.0, 1.0]
        );
    }
}
