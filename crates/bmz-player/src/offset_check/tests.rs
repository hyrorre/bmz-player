use super::*;
use crate::config::profile_config::PLAY_MODE_CONFIG_MODES;
use bmz_chart::model::NoteKind;
use bmz_core::time::TimeUs;
use bmz_gameplay::session::INPUT_OFFSET_AUTO_ADJUST_MAX_US;
use std::path::{Path, PathBuf};

#[test]
fn the_check_chart_of_every_key_mode_imports_without_diagnostics() {
    for mode in PLAY_MODE_CONFIG_MODES {
        let dir = tempfile::tempdir().unwrap();
        let path = write_chart(dir.path(), mode).unwrap();
        let imported = bmz_chart::import::import_chart(&path, Some(1), true).unwrap();
        assert!(imported.warnings.is_empty(), "{mode:?}: {:?}", imported.warnings);
        let chart = imported.chart;
        assert_eq!(chart.metadata.key_modes, bmz_core::key_mode::PlayKeyModes::from_import(mode));
        assert!(chart.metadata.kaleid.diagnostics.is_empty(), "{mode:?}");

        let mut notes = Vec::new();
        for note in chart.lane_notes.iter().flatten() {
            assert_eq!(note.kind, NoteKind::Tap);
            // The notes to press make no sound of their own.
            let sound = note.sound.expect("a silent sound");
            assert!(
                chart
                    .sounds
                    .iter()
                    .any(|asset| { asset.id == sound && asset.path.ends_with(SILENT_FILE) })
            );
            notes.push((note.time, note.lane));
        }
        notes.sort_unstable_by_key(|(time, _)| *time);
        assert_eq!(notes.len(), (LAST_BEAT - FIRST_BEAT + 1) as usize);
        assert_eq!(notes[0].0, TimeUs(1_600_000));
        assert!(notes.windows(2).all(|pair| pair[1].0.0 - pair[0].0.0 == 400_000));
        let mut lanes: Vec<_> = notes[..4].iter().map(|(_, lane)| *lane).collect();
        assert!(lanes.iter().all(|lane| !lane.is_scratch_or_wheel()), "{mode:?}: {lanes:?}");
        lanes.sort_unstable_by_key(|lane| *lane as usize);
        lanes.dedup();
        assert_eq!(lanes.len(), 4, "{mode:?}");

        let mut clicks: Vec<_> = chart.bgm_events.iter().map(|event| event.time).collect();
        clicks.sort_unstable();
        let times: Vec<_> = notes.iter().map(|(time, _)| *time).collect();
        assert_eq!(clicks, times, "{mode:?}");
        // Between two clicks, both may be with the audio engine.
        let near = clicks_near(&chart.bgm_events, TimeUs(20_200_000));
        let near: Vec<_> = near.iter().map(|click| click.time.0).collect();
        assert_eq!(near, [20_000_000, 20_400_000]);
    }
}

#[test]
fn the_click_file_loads_as_the_generated_sample() {
    let dir = tempfile::tempdir().unwrap();
    write_chart(dir.path(), KeyMode::K7).unwrap();
    let sample = bmz_audio::loader::SampleLoader::load(
        &mut bmz_audio::loader::WavSampleLoader,
        &dir.path().join(CLICK_FILE),
    )
    .unwrap();
    assert_eq!((sample.sample_rate, sample.channels), (CLICK_RATE, 1));
    assert_eq!(sample.frames.len(), 1_764);
}

#[test]
fn the_offset_stays_in_the_range_automatic_adjustment_uses() {
    assert_eq!(clamp_offset_us(900_000), 500_000);
    assert_eq!(clamp_offset_us(-900_000), -500_000);
    assert!(at_offset_limit(-500_000) && !at_offset_limit(499_000));
    assert_eq!(OFFSET_LIMIT_US, INPUT_OFFSET_AUTO_ADJUST_MAX_US);
}

#[test]
fn click_starts_at_once_and_fades_out() {
    let sample = click_sample(48_000, CLICK_HZ);
    assert_eq!(sample.frames.len(), 1_920);
    let peak = |frames: &[f32]| frames.iter().fold(0.0_f32, |peak, frame| peak.max(frame.abs()));
    assert!(peak(&sample.frames[..48]) > 0.4);
    assert!(peak(&sample.frames[1_700..]) < 0.01);
}

fn check_dir(root: &Path, pid: u32) -> PathBuf {
    let dir = root.join(format!("{DIR_PREFIX}{pid}"));
    write_chart(&dir, KeyMode::K7).unwrap();
    dir
}

#[test]
fn only_finished_processes_lose_their_own_check_files() {
    let root = tempfile::tempdir().unwrap();
    let gone = check_dir(root.path(), 11);
    let running = check_dir(root.path(), 22);
    let own = check_dir(root.path(), 33);
    let shared = check_dir(root.path(), 44);
    std::fs::write(shared.join("keep.txt"), "not ours").unwrap();
    let other = root.path().join(format!("{DIR_PREFIX}notes"));
    std::fs::create_dir(&other).unwrap();

    remove_stale_dirs(root.path(), 33, |pid| pid == 22);
    assert!(!gone.exists());
    assert!(running.join(CHART_FILE).is_file() && own.join(CHART_FILE).is_file());
    assert!(shared.join("keep.txt").is_file() && !shared.join(CLICK_FILE).exists());
    assert!(other.is_dir());
}

#[cfg(windows)]
#[test]
fn a_junction_is_not_followed() {
    let root = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join(CHART_FILE), "someone else's").unwrap();
    let junction = root.path().join(format!("{DIR_PREFIX}55"));
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(elsewhere.path())
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());

    remove_stale_dirs(root.path(), 1, |_| false);
    assert!(write_chart(&junction, KeyMode::K7).is_err());
    assert!(elsewhere.path().join(CHART_FILE).is_file());
    std::fs::remove_dir(junction).unwrap();
}

#[test]
fn a_folder_that_stays_is_retried_a_few_times_and_then_left() {
    let root = tempfile::tempdir().unwrap();
    let dir = check_dir(root.path(), 66);
    std::fs::write(dir.join("keep.txt"), "not ours").unwrap();
    let mut now = Instant::now();
    let mut leftover = Leftover::remove(dir.clone(), now).expect("the folder stays");
    leftover = leftover.retry(now).expect("too early to try");
    assert_eq!(leftover.attempts, 1);
    for attempt in 2..=RETRIES {
        now += RETRY_AFTER;
        leftover = leftover.retry(now).unwrap();
        assert_eq!(leftover.attempts, attempt);
    }
    assert!(leftover.retry(now + RETRY_AFTER).is_none());

    let leftover = Leftover::remove(dir.clone(), now).unwrap();
    std::fs::remove_file(dir.join("keep.txt")).unwrap();
    assert!(leftover.retry(now + RETRY_AFTER).is_none());
    assert!(!dir.exists());
}

#[test]
fn the_press_reading_takes_the_judge_errors_and_averages_the_last_16() {
    let mut ring = bmz_gameplay::hit_error::HitErrorRing::default();
    let snapshot =
        |ring: &bmz_gameplay::hit_error::HitErrorRing| bmz_render::snapshot::HitErrorRingSnapshot {
            values: ring.values,
            times_ms: ring.times_ms,
            details: ring.details,
            sequence: ring.sequence,
            index: ring.index,
        };
    let mut presses = PressStats::default();
    presses.update(&snapshot(&ring));
    assert_eq!((presses.samples(), presses.last_ms(), presses.average_ms()), (0, None, None));

    ring.push_judgement(bmz_core::judge::Judge::Bad, -180_000);
    ring.push_judgement(bmz_core::judge::Judge::Great, -20_600);
    presses.update(&snapshot(&ring));
    // Nothing is taken twice.
    presses.update(&snapshot(&ring));
    assert_eq!(presses.samples(), 2);
    // The last one is cut like the skin's number, the average is rounded.
    assert_eq!((presses.last_ms(), presses.average_ms()), (Some(-20), Some(-100)));

    // The early mistake leaves the average after 16 more presses.
    for _ in 0..16 {
        ring.push_judgement(bmz_core::judge::Judge::PGreat, 8_000);
    }
    presses.update(&snapshot(&ring));
    assert_eq!(presses.samples(), 16);
    assert_eq!((presses.last_ms(), presses.average_ms()), (Some(8), Some(8)));

    // After a reset only later presses count, not those still in the ring.
    presses.reset();
    presses.update(&snapshot(&ring));
    assert_eq!((presses.samples(), presses.last_ms()), (0, None));
    ring.push_judgement(bmz_core::judge::Judge::Great, -30_000);
    presses.update(&snapshot(&ring));
    assert_eq!((presses.samples(), presses.average_ms()), (1, Some(-30)));
}
