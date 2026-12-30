use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use bmz_audio::engine::AudioEngine;
use bmz_audio::ffmpeg_loader::FfmpegSampleLoader;
use bmz_audio::loader::{
    LoadedSampleStatus, ParallelSampleDecode, SampleLoader, load_chart_samples,
    load_chart_samples_parallel_with_progress,
};
use bmz_audio::sample::DecodedSample;
use bmz_audio_contract::queue::{RestartPolicy, ScheduledSound};
use bmz_chart::model::{NoteKind, PlayableChart};
use bmz_chart::sound_asset::sound_candidates_with;
use bmz_chart::volume::{chart_channel_volume_factor, chart_volume_at_time};
use bmz_core::ids::SoundId;
use bmz_core::time::TimeUs;

use crate::storage::library_db::{ChartDistributionSecond, LibraryDatabase};

pub const GENERATED_PREVIEW_VERSION: u32 = 6;
pub const GENERATED_PREVIEW_DURATION_MS: i64 = 18_000;

const GENERATED_PREVIEW_KEY_PREFIX: &str = "generated-preview";
const GENERATED_PREVIEW_DENSITY_WINDOW_SECONDS: usize = 8;
const GENERATED_PREVIEW_LEAD_MS: i64 = 500;
const GENERATED_PREVIEW_PREROLL_MS: i64 = 2_000;
const GENERATED_PREVIEW_FADE_IN_MS: i64 = 500;
const GENERATED_PREVIEW_FADE_OUT_MS: i64 = 1_000;
/// 生成専用 worker は decode 中にも実行権を譲り、短い ASIO バッファを優先する。
const GENERATED_PREVIEW_DECODE_YIELD_INTERVAL_PACKETS: usize = 8;
/// Keysound decode threads for a Select preview: low-priority, and a quarter of the cores
/// (1..=4) since the Select screen keeps playing audio and scrolling meanwhile.
fn generated_preview_decode_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |cores| (cores.get() / 4).clamp(1, 4))
}
const RENDER_CHUNK_FRAMES: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GeneratedPreviewKey {
    pub chart_id: i64,
    pub start_ms: i64,
}

pub fn generated_preview_cache_key(chart_id: i64, start_ms: i64) -> String {
    format!("{GENERATED_PREVIEW_KEY_PREFIX}|{GENERATED_PREVIEW_VERSION}|{chart_id}|{start_ms}")
}

pub(crate) fn generated_preview_cache_key_for_source(
    chart_id: i64,
    start_ms: i64,
    folder: &str,
) -> String {
    generated_preview_cache_key_with_stamp(
        chart_id,
        start_ms,
        folder,
        crate::chart_asset::archive_asset_stamp(folder).as_deref(),
    )
}

pub(crate) fn generated_preview_cache_key_with_stamp(
    chart_id: i64,
    start_ms: i64,
    folder: &str,
    stamp: Option<&str>,
) -> String {
    use std::hash::{Hash, Hasher};
    let mut key = generated_preview_cache_key(chart_id, start_ms);
    if let Some(stamp) = stamp {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (folder, stamp).hash(&mut hash);
        key.push_str(&format!("|archive-{:016x}", hash.finish()));
    }
    key
}

pub fn parse_generated_preview_cache_key(key: &str) -> Option<GeneratedPreviewKey> {
    let mut parts = key.split('|');
    let prefix = parts.next()?;
    if prefix != GENERATED_PREVIEW_KEY_PREFIX {
        return None;
    }
    let version = parts.next()?.parse::<u32>().ok()?;
    if version != GENERATED_PREVIEW_VERSION {
        return None;
    }
    let chart_id = parts.next()?.parse::<i64>().ok()?;
    let start_ms = parts.next()?.parse::<i64>().ok()?;
    if parts.next().is_some_and(|part| {
        !part
            .strip_prefix("archive-")
            .is_some_and(|stamp| stamp.len() == 16 && stamp.bytes().all(|b| b.is_ascii_hexdigit()))
    }) || parts.next().is_some()
        || chart_id <= 0
        || start_ms < 0
    {
        return None;
    }
    Some(GeneratedPreviewKey { chart_id, start_ms })
}

pub fn fallback_preview_start_ms(
    distribution: &[ChartDistributionSecond],
    length_ms: i64,
) -> Option<i64> {
    let length_seconds = seconds_from_ms(length_ms);
    if distribution.is_empty() && length_seconds == 0 {
        return None;
    }

    if distribution.is_empty() {
        return Some(fallback_start_second(length_seconds) as i64 * 1_000);
    }

    let window = GENERATED_PREVIEW_DENSITY_WINDOW_SECONDS.min(distribution.len()).max(1);
    let latest_distribution_start = distribution.len().saturating_sub(window);
    let first_search_start = (distribution.len() * 25 / 100).min(latest_distribution_start);
    let last_search_start = (distribution.len() * 80 / 100).min(latest_distribution_start);

    let mut best_start = first_search_start;
    let mut best_density = 0.0_f32;
    let target_center = distribution.len() as f32 * 0.55;

    for start in first_search_start..=last_search_start {
        let end = start + window;
        let density = distribution[start..end].iter().map(weighted_distribution_notes).sum::<f32>();
        let center = start as f32 + window as f32 * 0.5;
        let center_penalty = (center - target_center).abs() * 0.001;
        let score = density - center_penalty;
        let best_center = best_start as f32 + window as f32 * 0.5;
        let best_score = best_density - (best_center - target_center).abs() * 0.001;
        if score > best_score {
            best_start = start;
            best_density = density;
        }
    }

    let selected_start = if best_density > 0.0 {
        best_start
    } else {
        fallback_start_second(length_seconds.max(distribution.len()))
    };
    let start_ms = (selected_start as i64).saturating_mul(1_000);
    Some((start_ms - GENERATED_PREVIEW_LEAD_MS).max(0))
}

pub fn render_generated_preview_for_chart(
    library_db_path: &Path,
    chart_id: i64,
    start_ms: i64,
    sample_rate: u32,
    expected_cache_key: Option<&str>,
) -> Result<DecodedSample> {
    let db = LibraryDatabase::open(library_db_path)
        .with_context(|| format!("open library db {}", library_db_path.display()))?;
    // Archive entries stay in memory while `_resolved` lives, through the render below.
    let (source, _resolved, import) =
        db.load_chart_source_with_assets(chart_id, bmz_chart::import::BmsRandomSource::Seed(None))?;
    anyhow::ensure!(source.chart.chart_id == chart_id, "chart source changed during preview load");
    let check_generation = || -> Result<()> {
        if let Some(expected) = expected_cache_key {
            anyhow::ensure!(
                generated_preview_cache_key_for_source(
                    chart_id,
                    start_ms,
                    &source.chart.folder_path
                ) == expected,
                "archive changed during generated preview load"
            );
        }
        Ok(())
    };
    check_generation()?;
    let make_loader = || {
        // Decode threads start here; keep them behind the audio callback like this worker.
        lower_current_thread_priority();
        Box::new(FfmpegSampleLoader::with_packet_yield_interval(
            GENERATED_PREVIEW_DECODE_YIELD_INTERVAL_PACKETS,
        )) as Box<dyn SampleLoader + Send>
    };
    let mut loader = make_loader();
    let sample = render_generated_preview_sample(
        &import.chart,
        start_ms,
        GENERATED_PREVIEW_DURATION_MS,
        sample_rate,
        &mut *loader,
        Some(ParallelSampleDecode {
            threads: generated_preview_decode_threads(),
            make_loader: &make_loader,
        }),
    )?;
    check_generation()?;
    Ok(sample)
}

pub(crate) fn render_generated_preview_sample(
    chart: &PlayableChart,
    start_ms: i64,
    duration_ms: i64,
    sample_rate: u32,
    loader: &mut dyn SampleLoader,
    parallel: Option<ParallelSampleDecode<'_>>,
) -> Result<DecodedSample> {
    if sample_rate == 0 {
        bail!("generated preview sample rate must be non-zero");
    }
    if duration_ms <= 0 {
        bail!("generated preview duration must be positive");
    }

    let start_us = start_ms.max(0).saturating_mul(1_000);
    let end_us = start_us.saturating_add(duration_ms.saturating_mul(1_000));
    let (sound_ids, events) = collect_preview_sounds(chart, start_us, end_us, loader);
    if sound_ids.is_empty() {
        bail!("generated preview has no sounds in the selected window");
    }

    let mut filtered_chart = chart.clone();
    filtered_chart.sounds.retain(|sound| sound_ids.contains(&sound.id));

    let mut engine = AudioEngine::new(sample_rate);
    let reports = match parallel {
        Some(parallel) => load_chart_samples_parallel_with_progress(
            &mut engine,
            &filtered_chart,
            parallel,
            |_, _| {},
        ),
        None => load_chart_samples(&mut engine, &filtered_chart, loader),
    }?;
    if reports.iter().all(|report| matches!(report.status, LoadedSampleStatus::Failed(_))) {
        let failures = reports
            .iter()
            .filter_map(|report| match &report.status {
                LoadedSampleStatus::Loaded => None,
                LoadedSampleStatus::Failed(error) => {
                    Some(format!("{}: {error}", report.path.display()))
                }
            })
            .collect::<Vec<_>>()
            .join("; ");
        bail!("generated preview failed to load chart samples: {failures}");
    }

    engine.schedule_all(events.into_iter().map(|event| {
        let volumes =
            if event.is_key { &chart.key_volume_events } else { &chart.bgm_volume_events };
        let volume = chart_channel_volume_factor(chart_volume_at_time(volumes, event.time));
        let frame = time_us_to_frame(event.time.0, sample_rate);
        ScheduledSound {
            restart_policy: RestartPolicy::StopSameSound,
            ..ScheduledSound::one_shot(frame, event.sound, volume, 0.0)
        }
        .with_chart_slice(chart)
    }));

    let frame_count = frames_from_ms(duration_ms, sample_rate);
    let start_frame = time_us_to_frame(start_us, sample_rate);
    let mut frames = vec![0.0_f32; frame_count.saturating_mul(2)];
    let mut rendered = 0_usize;
    while rendered < frame_count {
        let chunk_frames = RENDER_CHUNK_FRAMES.min(frame_count - rendered);
        let frame_offset = rendered * 2;
        let frame_end = frame_offset + chunk_frames * 2;
        engine.render_stereo(
            start_frame.saturating_add(rendered as u64),
            &mut frames[frame_offset..frame_end],
        );
        rendered += chunk_frames;
    }

    apply_preview_envelope_and_limit(&mut frames, sample_rate);
    let peak = peak_abs(&frames);
    if peak < 0.0001 {
        bail!("generated preview rendered silence");
    }

    Ok(DecodedSample { channels: 2, sample_rate, frames })
}

#[derive(Clone, Copy)]
struct PreviewEvent {
    time: TimeUs,
    sound: SoundId,
    is_key: bool,
}

fn collect_preview_sounds(
    chart: &PlayableChart,
    preview_start_us: i64,
    end_us: i64,
    loader: &mut dyn SampleLoader,
) -> (HashSet<SoundId>, Vec<PreviewEvent>) {
    let mut events = Vec::new();
    let mut sound_ids = HashSet::new();
    let mut latest = HashMap::new();
    let mut collect = |event: PreviewEvent| {
        if event.time.0 > preview_start_us {
            sound_ids.insert(event.sound);
            events.push(event);
        } else {
            // StopSameSound applies across lanes and BGM. A later restart
            // inside the preview must not suppress the tail at its start.
            let last = latest.entry(event.sound).or_insert(event);
            if event.time >= last.time {
                *last = event;
            }
        }
    };
    // At equal times the mixer processes keys after BGM, so keys win ties.
    for event in chart.bgm_events.iter().take_while(|event| event.time.0 <= end_us) {
        collect(PreviewEvent { time: event.time, sound: event.sound, is_key: false });
    }
    for lane in &chart.lane_notes {
        for note in lane.iter().take_while(|note| note.time.0 <= end_us) {
            if !matches!(note.kind, NoteKind::Invisible | NoteKind::Mine) {
                for sound in note.sounds() {
                    collect(PreviewEvent { time: note.time, sound, is_key: true });
                }
            }
        }
    }

    let preroll_start_us = preview_start_us.saturating_sub(GENERATED_PREVIEW_PREROLL_MS * 1_000);
    let resolver = bmz_song_resource::FileResolver::default();
    let mut durations_ms = HashMap::new();
    for asset in &chart.sounds {
        let Some(event) = latest.remove(&asset.id) else { continue };
        if event.time.0 >= preroll_start_us {
            sound_ids.insert(event.sound);
            events.push(event);
            continue;
        }
        let elapsed_us = preview_start_us.saturating_sub(event.time.0) as u64;
        let slice_start = asset.slice.map_or(0, |slice| slice.start_us);
        if asset.slice.and_then(|slice| slice.duration_us).is_some_and(|len| len <= elapsed_us) {
            continue;
        }
        // The mixer already skips expired voices on catch-up. Reuse the sample
        // needed by a note or BGM in the window without opening its file twice.
        if sound_ids.contains(&event.sound) {
            events.push(event);
            continue;
        }
        let needed_us = slice_start.saturating_add(elapsed_us);
        // Keep candidates without a duration hint for the decoder to resolve.
        // Add one millisecond because the hint is rounded down to whole ms.
        if sound_candidates_with(&resolver, &asset.path).any(|path| {
            durations_ms
                .entry(path.clone())
                .or_insert_with(|| loader.duration_ms_hint(&path))
                .is_none_or(|ms| {
                    (ms.max(0) as u64).saturating_add(1).saturating_mul(1_000) > needed_us
                })
        }) {
            sound_ids.insert(event.sound);
            events.push(event);
        }
    }

    events.sort_by_key(|event| (event.time, event.sound));
    (sound_ids, events)
}

fn weighted_distribution_notes(distribution: &ChartDistributionSecond) -> f32 {
    let tap_like = distribution.key_taps
        + distribution.scratch_taps
        + distribution.key_long_heads
        + distribution.scratch_long_heads;
    let long_bodies = distribution.key_long_bodies + distribution.scratch_long_bodies;
    tap_like as f32 + long_bodies as f32 * 0.25
}

fn fallback_start_second(length_seconds: usize) -> usize {
    if length_seconds == 0 {
        return 0;
    }
    let target = length_seconds * 45 / 100;
    let latest = length_seconds.saturating_sub(GENERATED_PREVIEW_DURATION_MS as usize / 1_000);
    target.min(latest)
}

fn seconds_from_ms(length_ms: i64) -> usize {
    if length_ms <= 0 { 0 } else { ((length_ms as u64).saturating_add(999) / 1_000) as usize }
}

fn frames_from_ms(duration_ms: i64, sample_rate: u32) -> usize {
    let frames =
        (duration_ms.max(1) as u128).saturating_mul(sample_rate as u128).saturating_add(999)
            / 1_000;
    frames.min(usize::MAX as u128) as usize
}

fn time_us_to_frame(time_us: i64, sample_rate: u32) -> u64 {
    if time_us <= 0 {
        return 0;
    }
    (time_us as u128)
        .saturating_mul(sample_rate as u128)
        .saturating_add(999_999)
        .saturating_div(1_000_000)
        .min(u64::MAX as u128) as u64
}

fn apply_preview_envelope_and_limit(frames: &mut [f32], sample_rate: u32) {
    if frames.is_empty() {
        return;
    }

    let frame_count = frames.len() / 2;
    let fade_in_frames = frames_from_ms(GENERATED_PREVIEW_FADE_IN_MS, sample_rate).min(frame_count);
    let fade_out_frames =
        frames_from_ms(GENERATED_PREVIEW_FADE_OUT_MS, sample_rate).min(frame_count);
    for frame_index in 0..fade_in_frames {
        let gain = fade_gain(frame_index, fade_in_frames, false);
        for channel in 0..2 {
            frames[frame_index * 2 + channel] *= gain;
        }
    }
    for frame_index in 0..fade_out_frames {
        let gain = fade_gain(frame_index, fade_out_frames, true);
        let output_frame = frame_count - fade_out_frames + frame_index;
        for channel in 0..2 {
            frames[output_frame * 2 + channel] *= gain;
        }
    }

    let peak = peak_abs(frames);
    if peak > 0.98 {
        let scale = 0.98 / peak;
        for sample in frames {
            *sample *= scale;
        }
    }
}

fn fade_gain(frame_index: usize, fade_frames: usize, invert: bool) -> f32 {
    if fade_frames <= 1 {
        return 1.0;
    }
    let progress = frame_index as f32 / (fade_frames - 1) as f32;
    if invert { 1.0 - progress } else { progress }
}

fn peak_abs(frames: &[f32]) -> f32 {
    frames.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
}

/// Keeps a background FFmpeg decode from taking short ASIO callback deadlines.
#[cfg(windows)]
pub(crate) fn lower_current_thread_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    let updated = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    if updated == 0 {
        tracing::debug!("failed to lower generated preview worker priority");
    }
}

#[cfg(not(windows))]
pub(crate) fn lower_current_thread_priority() {}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    use bmz_audio::loader::{SampleLoadError, SampleLoader};
    use bmz_audio::sample::DecodedSample;
    use bmz_chart::model::{
        BarLine, ChartMetadata, ChartVolumeEvent, JudgeRankEvent, NoteEvent, PlayableChart,
        ScrollEvent, SoundAssetRef, SoundEvent, SpeedEvent, TimingEvent,
    };
    use bmz_core::chart::ChartIdentity;
    use bmz_core::ids::{NoteId, SoundId};
    use bmz_core::lane::Lane;
    use bmz_core::time::{ChartTick, TimeUs};

    use super::*;

    #[derive(Default)]
    struct TestLoader {
        samples: HashMap<PathBuf, DecodedSample>,
        duration_hints_ms: HashMap<PathBuf, i64>,
        duration_probes: Vec<PathBuf>,
        loaded_paths: Vec<PathBuf>,
    }

    impl SampleLoader for TestLoader {
        fn load(&mut self, path: &Path) -> Result<DecodedSample, SampleLoadError> {
            self.loaded_paths.push(path.to_path_buf());
            self.samples.get(path).cloned().ok_or_else(|| SampleLoadError::Decode {
                path: path.to_path_buf(),
                message: "missing test sample".to_owned(),
            })
        }

        fn duration_ms_hint(&mut self, path: &Path) -> Option<i64> {
            self.duration_probes.push(path.to_path_buf());
            self.duration_hints_ms.get(path).copied()
        }
    }

    #[test]
    fn fallback_preview_start_prefers_dense_middle_window() {
        let mut distribution = vec![ChartDistributionSecond::default(); 100];
        for item in distribution.iter_mut().take(20).skip(10) {
            item.key_taps = 3;
        }
        for item in distribution.iter_mut().take(58).skip(50) {
            item.key_taps = 10;
        }
        for item in distribution.iter_mut().take(94).skip(90) {
            item.key_taps = 30;
        }

        let start_ms = fallback_preview_start_ms(&distribution, 100_000).unwrap();

        assert_eq!(start_ms, 49_500);
    }

    #[test]
    fn fallback_preview_weights_long_bodies_lower_than_taps() {
        let mut distribution = vec![ChartDistributionSecond::default(); 80];
        for item in distribution.iter_mut().take(28).skip(20) {
            item.key_long_bodies = 20;
        }
        for item in distribution.iter_mut().take(58).skip(50) {
            item.key_taps = 6;
        }

        let start_ms = fallback_preview_start_ms(&distribution, 80_000).unwrap();

        assert_eq!(start_ms, 49_500);
    }

    #[test]
    fn preview_from_the_first_second_has_a_usable_cache_key() {
        for key_taps in [0, 1] {
            let distribution = [ChartDistributionSecond { key_taps, ..Default::default() }];
            let start_ms = fallback_preview_start_ms(&distribution, 1_000).unwrap();
            let key = generated_preview_cache_key(42, start_ms);
            assert_eq!(
                parse_generated_preview_cache_key(&key),
                Some(GeneratedPreviewKey { chart_id: 42, start_ms: 0 })
            );
        }
    }

    #[test]
    fn generated_preview_key_round_trips() {
        let key = generated_preview_cache_key(42, 15_000);
        assert_eq!(
            parse_generated_preview_cache_key(&key),
            Some(GeneratedPreviewKey { chart_id: 42, start_ms: 15_000 })
        );
        assert_eq!(parse_generated_preview_cache_key("folder|preview.ogg"), None);
        assert_eq!(parse_generated_preview_cache_key("generated-preview|5|42|15000"), None);
    }

    #[test]
    fn generated_preview_applies_requested_fade_in_and_out() {
        let mut frames = vec![0.5; 2_000 * 2];

        apply_preview_envelope_and_limit(&mut frames, 1_000);

        assert_eq!(frames[0], 0.0);
        assert!((frames[250 * 2] - 0.25).abs() < 0.001);
        assert_eq!(frames[499 * 2], 0.5);
        assert_eq!(frames[1_000 * 2], 0.5);
        assert!((frames[1_500 * 2] - 0.25).abs() < 0.001);
        assert_eq!(frames[(2_000 - 1) * 2], 0.0);
    }

    #[test]
    fn render_generated_preview_keeps_bgm_started_before_window() {
        let temp =
            tempfile::Builder::new().prefix("bmz-generated-preview-test-").tempdir().unwrap();
        let temp_dir = temp.path();
        let sample_path = temp_dir.join("bgm.wav");
        fs::write(&sample_path, b"dummy").unwrap();

        let sample_rate = 1_000;
        let chart = test_chart_with_bgm(sample_path.clone());
        let mut loader = TestLoader::default();
        loader.samples.insert(
            sample_path,
            DecodedSample { channels: 1, sample_rate, frames: vec![1.0; 5_000] },
        );

        let sample =
            render_generated_preview_sample(&chart, 1_000, 1_000, sample_rate, &mut loader, None)
                .unwrap();

        assert_eq!(sample.channels, 2);
        assert_eq!(sample.sample_rate, sample_rate);
        let middle_left = sample.frames[500 * 2];
        assert!(middle_left > 0.45);
    }

    #[test]
    fn preview_keeps_long_layered_keys_until_a_bgm_restart() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main.wav");
        let layer = dir.path().join("layer.wav");
        let short = dir.path().join("short.wav");
        for path in [&main, &layer, &short] {
            fs::write(path, b"dummy").unwrap();
        }
        let mut chart = test_chart_with_bgm(main.clone());
        chart.sounds.extend([
            SoundAssetRef { id: SoundId(2), path: layer.clone(), slice: None },
            SoundAssetRef { id: SoundId(3), path: short.clone(), slice: None },
        ]);
        // The tap replaces the BGM at 0s. Its original key volume must survive
        // both the volume change at 2s and the preview starting at 5s.
        chart.key_volume_events = vec![
            ChartVolumeEvent { tick: ChartTick(0), time: TimeUs(0), value: 51 },
            ChartVolumeEvent { tick: ChartTick(2), time: TimeUs(2_000_000), value: 255 },
        ];
        chart.lane_notes[Lane::Key1.index()].push(NoteEvent {
            id: NoteId(1),
            lane: Lane::Key1,
            kind: NoteKind::Tap,
            tick: ChartTick(1),
            sub_tick: 0,
            time: TimeUs(1_000_000),
            sound: Some(SoundId(1)),
            layered_sounds: vec![SoundId(2), SoundId(3)],
            damage: None,
        });
        chart.bgm_events.push(SoundEvent {
            tick: ChartTick(6),
            sub_tick: 0,
            time: TimeUs(5_750_000),
            sound: SoundId(1),
        });
        let mut loader = TestLoader::default();
        let mut frames = vec![0.6; 6_000];
        frames[4_000..].fill(0.4);
        loader.samples.insert(main, DecodedSample { channels: 1, sample_rate: 1_000, frames });
        loader.samples.insert(
            layer.clone(),
            DecodedSample { channels: 1, sample_rate: 1_000, frames: vec![0.1; 6_000] },
        );
        loader.duration_hints_ms.insert(layer.clone(), 6_000);
        loader.duration_hints_ms.insert(short.clone(), 900);

        let sample =
            render_generated_preview_sample(&chart, 5_000, 1_000, 1_000, &mut loader, None)
                .unwrap();
        assert!((sample.frames[500 * 2] - 0.05).abs() < 0.001);
        assert!((sample.frames[750 * 2] - 0.155).abs() < 0.001);
        assert_eq!(loader.duration_probes, [layer, short.clone()]);
        assert!(!loader.loaded_paths.contains(&short));
    }

    #[test]
    fn render_generated_preview_skips_invisible_note_sounds() {
        let temp = tempfile::Builder::new()
            .prefix("bmz-generated-preview-invisible-test-")
            .tempdir()
            .unwrap();
        let temp_dir = temp.path();
        let tap_path = temp_dir.join("tap.wav");
        let invisible_path = temp_dir.join("invisible.wav");
        fs::write(&tap_path, b"dummy").unwrap();
        fs::write(&invisible_path, b"dummy").unwrap();

        let sample_rate = 1_000;
        let mut chart = test_chart_with_bgm(tap_path.clone());
        chart.bgm_events.clear();
        chart.sounds = vec![
            SoundAssetRef { id: SoundId(1), path: tap_path.clone(), slice: None },
            SoundAssetRef { id: SoundId(2), path: invisible_path.clone(), slice: None },
        ];
        chart.lane_notes[Lane::Key1.index()].extend([
            NoteEvent {
                id: NoteId(1),
                lane: Lane::Key1,
                kind: NoteKind::Tap,
                tick: ChartTick(0),
                sub_tick: 0,
                time: TimeUs(0),
                sound: Some(SoundId(1)),
                layered_sounds: Vec::new(),
                damage: None,
            },
            NoteEvent {
                id: NoteId(2),
                lane: Lane::Key1,
                kind: NoteKind::Invisible,
                tick: ChartTick(0),
                sub_tick: 0,
                time: TimeUs(0),
                sound: Some(SoundId(2)),
                layered_sounds: Vec::new(),
                damage: None,
            },
        ]);
        let mut loader = TestLoader::default();
        loader.samples.insert(
            tap_path.clone(),
            DecodedSample { channels: 1, sample_rate, frames: vec![0.5; 1_000] },
        );
        loader.samples.insert(
            invisible_path.clone(),
            DecodedSample { channels: 1, sample_rate, frames: vec![1.0; 1_000] },
        );

        let sample =
            render_generated_preview_sample(&chart, 0, 1_000, sample_rate, &mut loader, None)
                .unwrap();

        assert!((sample.frames[500 * 2] - 0.25).abs() < 0.001);
        assert!(loader.loaded_paths.contains(&tap_path));
        assert!(!loader.loaded_paths.contains(&invisible_path));
    }

    #[test]
    fn render_generated_preview_uses_bgm_duration_before_window() {
        let temp = tempfile::Builder::new()
            .prefix("bmz-generated-preview-lookback-test-")
            .tempdir()
            .unwrap();
        let temp_dir = temp.path();

        let sample_rate = 1_000;
        let mut chart = test_chart_with_bgm(temp_dir.join("unused.wav"));
        chart.bgm_events.clear();
        chart.sounds.clear();

        let mut loader = TestLoader::default();
        let mut early_path = None;
        let mut long_path = None;
        let mut distant_path = None;
        let mut window_path = None;
        for index in 0..64 {
            let declared_path = temp_dir.join(format!("bgm-{index}.wav"));
            let path = if index == 10 {
                temp_dir.join(format!("bgm-{index}.ogg"))
            } else {
                declared_path.clone()
            };
            let file_bytes = if index == 10 { b"dummy".to_vec() } else { vec![0; 1_024] };
            fs::write(&path, file_bytes).unwrap();
            let sound_id = SoundId(index as u32 + 1);
            chart.sounds.push(SoundAssetRef { id: sound_id, path: declared_path, slice: None });
            chart.bgm_events.push(SoundEvent {
                tick: ChartTick(index as u64 * 3_840),
                sub_tick: 0,
                time: TimeUs(index as i64 * 1_000_000),
                sound: sound_id,
            });
            let duration_ms = if matches!(index, 0 | 10) { 70_000 } else { 1_000 };
            let gain = if index == 10 { 0.5 } else { 0.25 };
            let frames = vec![gain; duration_ms];
            loader.samples.insert(path.clone(), DecodedSample { channels: 1, sample_rate, frames });
            if index != 0 {
                loader.duration_hints_ms.insert(path.clone(), duration_ms as i64);
            }
            if index == 0 {
                early_path = Some(path.clone());
            } else if index == 10 {
                long_path = Some(path.clone());
            } else if index == 4 {
                distant_path = Some(path.clone());
            } else if index == 50 {
                window_path = Some(path.clone());
            }
        }
        chart.bgm_events.insert(
            51,
            SoundEvent {
                tick: ChartTick(64 * 3_840),
                sub_tick: 0,
                time: TimeUs(50_750_000),
                sound: SoundId(11),
            },
        );
        chart.lane_notes[Lane::Key1.index()].push(NoteEvent {
            id: NoteId(1),
            lane: Lane::Key1,
            kind: NoteKind::Tap,
            tick: ChartTick(51 * 3_840),
            sub_tick: 0,
            time: TimeUs(50_900_000),
            sound: Some(SoundId(13)),
            layered_sounds: Vec::new(),
            damage: None,
        });

        let sample =
            render_generated_preview_sample(&chart, 50_000, 1_000, sample_rate, &mut loader, None)
                .unwrap();

        assert!((sample.frames[500 * 2] - 0.5).abs() < 0.001);
        assert!((sample.frames[750 * 2] - 0.25).abs() < 0.001);
        // Of the 48 pre-preroll sounds, one restarts as BGM and one as a tap.
        assert_eq!(loader.duration_probes.len(), 46);
        assert!(!loader.duration_probes.contains(long_path.as_ref().unwrap()));
        assert!(!loader.duration_probes.contains(&temp_dir.join("bgm-12.wav")));
        assert!(loader.loaded_paths.len() < 20, "loaded paths: {:?}", loader.loaded_paths);
        assert!(loader.loaded_paths.contains(&early_path.unwrap()));
        assert!(loader.loaded_paths.contains(&long_path.unwrap()));
        assert!(loader.loaded_paths.contains(&window_path.unwrap()));
        assert!(!loader.loaded_paths.contains(&distant_path.unwrap()));
    }

    fn test_chart_with_bgm(sample_path: PathBuf) -> PlayableChart {
        PlayableChart {
            identity: ChartIdentity { file_md5: [0; 16], file_sha256: [0; 32] },
            metadata: ChartMetadata::default(),
            lane_notes: std::array::from_fn(|_| Vec::<NoteEvent>::new()),
            long_notes: Vec::new(),
            bgm_events: vec![SoundEvent {
                tick: ChartTick(0),
                sub_tick: 0,
                time: TimeUs(0),
                sound: SoundId(1),
            }],
            bga_events: Vec::new(),
            timing_events: Vec::<TimingEvent>::new(),
            scroll_events: Vec::<ScrollEvent>::new(),
            speed_events: Vec::<SpeedEvent>::new(),
            judge_rank_events: Vec::<JudgeRankEvent>::new(),
            bgm_volume_events: Vec::<ChartVolumeEvent>::new(),
            key_volume_events: Vec::<ChartVolumeEvent>::new(),
            text_events: Vec::new(),
            bga_opacity_events: Vec::new(),
            bga_argb_events: Vec::new(),
            swbga_definitions: Vec::new(),
            bga_keybound_events: Vec::new(),
            bga_asset_by_bmp_key: HashMap::new(),
            bar_lines: Vec::<BarLine>::new(),
            sounds: vec![SoundAssetRef { id: SoundId(1), path: sample_path, slice: None }],
            bga_assets: Vec::new(),
            total_notes: 0,
            end_time: TimeUs(5_000_000),
        }
    }
}
