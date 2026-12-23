use super::*;
use crate::storage::replay::{is_replay_file_path, load_replay_player_for_chart};
use bmz_core::input::{InputKind, InputSource};

fn day(player: &Path) -> PathBuf {
    let dir = player.join("replaylog/2026-12/07");
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn outputs(paths: &ProfilePaths) -> Vec<PathBuf> {
    let dir = history_directory(&paths.replay_dir).join("2026-12/07");
    let mut files: Vec<_> = fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).collect();
    files.sort();
    files
}

fn changes(db: &ScoreDatabase) -> i64 {
    db.conn().query_row("SELECT total_changes()", [], |row| row.get(0)).unwrap()
}

#[test]
fn history_names_keep_calendar_and_collision_suffixes_distinct_from_slots() {
    let parse = |name: &str| history::HistoryName::from_path(Path::new(name)).map(|v| v.is_some());
    assert!(parse("20240229_235959_4.brd").unwrap());
    assert!(!parse("0202020202_07.brd").unwrap());
    for malformed in [
        "20230229_000000.brd",
        "21000229_115959.brd",
        "20260431_000000.brd",
        "20261212_006000.brd",
        "20261212_215960.brd",
        "20261212_215959_0.brd",
        "20261212_215959_1_2.brd",
        "replaylog/2026-12/12/invalid_1.brd",
    ] {
        assert!(parse(malformed).is_err(), "{malformed}");
    }
}

#[test]
fn rejected_history_conversion_does_not_create_date_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = profile_paths(tmp.path());
    let (library, mut scores) = databases();
    let source = day(&tmp.path().join("player")).join("20261207_120000.brd");
    let mut invalid = replay_value();
    invalid["randomoption"] = json!(99);
    fs::write(&source, gzip(invalid.to_string().as_bytes())).unwrap();
    let request = ImportBeatorajaReplaysRequest::new(&source);
    let root = history_directory(&paths.replay_dir);
    for directory in [&root, &root.join("2026-12"), &root.join("2026-12/07")] {
        let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!((report.unsupported, report.imported), (1, 0), "{report:?}");
        assert!(!directory.exists());
        fs::create_dir(directory).unwrap();
    }
    fs::write(&source, replay_bytes()).unwrap();
    let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
    assert_eq!(report.history_imported, 1);
}

#[test]
fn replaylog_restores_cn_and_custom_judge_before_modifying_the_chart() {
    use crate::config::app_config::AppConfig;
    use crate::ln_policy::LnScorePolicy;
    use crate::screens::play_session::{prepare_play_chart, scored_chart_metrics_from_prepared};
    use crate::screens::play_start::{
        PlayStartOptions, apply_replay, play_session_options_from_start,
    };

    let tmp = tempfile::tempdir().unwrap();
    let player = tmp.path().join("source");
    let path = tmp.path().join("source.bms");
    fs::write(&path, "#TITLE Recorded CN\n#BPM 120\n#WAV01 a.wav\n#00159:0101\n").unwrap();
    let (mut library, mut scores) = databases();
    let imported =
        crate::storage::import::import_chart_file(&mut library, &path, None, Some(1), 0).unwrap();
    let hash = imported.chart.identity.file_sha256;
    let mut value = replay_value();
    value["sha256"] = json!(crate::storage::common::hash_to_hex(&hash));
    value["mode"] = json!(1);
    value["primaryScoringRuleId"] = json!("beatoraja");
    value["scoringSettings"] = json!({"customJudge": true, "scratchGreat": 125});
    value["chartModifiers"] = json!({"seed": 1, "scrollMode": 1});
    let source = day(&player).join("20261207_120000.brd");
    fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
    let paths = profile_paths(tmp.path());
    let request = ImportBeatorajaReplaysRequest::new(&source);
    let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
    assert_eq!(report.history_imported, 1, "{report:?}");
    let files = outputs(&paths);
    assert_eq!(files.len(), 1);
    let file = load_replay(&files[0]).unwrap();
    assert_eq!(file.ln_policy, LnScorePolicy::ForceCn.as_str());
    assert!(file.recorded_judge_assist);
    let mut start = PlayStartOptions::default();
    apply_replay(&mut start, &file).unwrap();
    let mut options = play_session_options_from_start(&AppConfig::default(), start);
    options.rule_mode = RuleMode::Lr2;
    let prepared = prepare_play_chart(&library, imported.chart_id, &options, false).unwrap();
    assert_eq!(prepared.score_key.ln_policy, LnScorePolicy::ForceCn);
    assert_eq!(prepared.score_key.rule_mode, RuleMode::Beatoraja);
    assert_eq!(scored_chart_metrics_from_prepared(&prepared).total_notes, 2);
    assert!(prepared.score_save_disabled);
    assert!(prepared.chart.metadata.beatoraja_modifier_total.is_some());
    let again = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
    assert_eq!(again.unchanged, 1);
    assert_eq!(outputs(&paths), files);
}

#[test]
fn player_import_keeps_log_suffixes_out_of_slots_and_plays_the_converted_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let player = tmp.path().join("source");
    let dir = day(&player);
    fs::create_dir_all(player.join("replay")).unwrap();
    fs::write(player.join("config_player.json"), br#"{"hranThresholdBPM":100}"#).unwrap();
    let slot = player.join("replay").join(format!("{}_1.brd", "02".repeat(32)));
    fs::write(&slot, replay_bytes()).unwrap();
    for suffix in ["", "_1", "_5"] {
        fs::write(dir.join(format!("20261207_133100{suffix}.brd")), replay_bytes()).unwrap();
    }
    let paths = profile_paths(tmp.path());
    let (library, mut scores) = databases();
    let import = |scores: &mut ScoreDatabase, source: &Path| {
        let request = ImportBeatorajaReplaysRequest::new(source);
        import_beatoraja_replays(&library, scores, &paths, &request).unwrap()
    };
    let report = import(&mut scores, &player);
    assert_eq!((report.scanned, report.imported, report.history_imported), (4, 4, 3));
    assert_eq!(report.unsupported, 0);
    assert_eq!(import(&mut scores, &player.join("replay")).unchanged, 1);
    let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
    let slots = scores.replay_slots_for_chart(key).unwrap();
    let saved = slots[1].as_ref().unwrap();
    assert_eq!(saved.source_path, slot.to_string_lossy());
    assert_eq!(slots.iter().flatten().count(), 1);
    let slot_bytes = fs::read(paths.root_dir.join(&saved.replay_path)).unwrap();
    let files = outputs(&paths);
    assert_eq!(files.len(), 3);
    for path in &files {
        assert!(is_replay_file_path(path) && path.to_string_lossy().contains("Import Target"));
        assert_eq!(load_replay(path).unwrap().h_random_threshold_ms, Some(150));
        let mut playback = load_replay_player_for_chart(path, [2; 32]).unwrap();
        let inputs = playback.poll_until(TimeUs(20_000));
        assert_eq!(inputs.len(), 2);
        assert_eq!(inputs[0].source, InputSource::Replay);
        assert_eq!((inputs[0].kind, inputs[1].kind), (InputKind::Press, InputKind::Release));
    }
    let before = changes(&scores);
    for root in [&player.join("replaylog"), &player.join("replaylog/2026-12"), &dir] {
        assert_eq!(import(&mut scores, root).unchanged, 3);
    }
    let mut request = ImportBeatorajaReplaysRequest::new(dir.join("20261207_133100_1.brd"));
    request.overwrite_protected_slots = true;
    request.device_kind = InputDeviceKind::Controller;
    request.replace_device_kind = true;
    let updated = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
    assert_eq!((updated.history_imported, updated.replaced), (1, 1));
    assert_eq!(outputs(&paths), files);
    let file = files.iter().find(|f| f.to_string_lossy().contains("133100_1 ")).unwrap();
    let replay = load_replay(file).unwrap();
    assert_eq!(replay.events[0].device_kind, InputDeviceKind::Controller);
    assert_eq!(import(&mut scores, &dir).unchanged, 3);
    assert_eq!(replay.h_random_threshold_ms, Some(150));
    assert_eq!(changes(&scores), before, "history must not modify score.db");
    assert_eq!(scores.replay_slots_for_chart(key).unwrap(), slots);
    assert_eq!(fs::read(paths.root_dir.join(&saved.replay_path)).unwrap(), slot_bytes);
}

#[test]
fn histories_distinguish_sources_and_repair_only_the_corresponding_recording() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = profile_paths(&tmp.path().join("profile-base-".repeat(9)));
    let (library, mut scores) = databases();
    let before = changes(&scores);
    let import = |scores: &mut ScoreDatabase, source: &Path| {
        import_beatoraja_replays(
            &library,
            scores,
            &paths,
            &ImportBeatorajaReplaysRequest::new(source),
        )
        .unwrap()
    };
    let filename = "20261207_140000_2.brd";
    let a = day(&tmp.path().join("a")).join(filename);
    let b = day(&tmp.path().join("b")).join(filename);
    let copy = tmp.path().join(filename);
    fs::write(&a, replay_bytes()).unwrap();
    fs::copy(&a, &copy).unwrap();
    let mut different = replay_value();
    different["randomoptionseed"] = json!(95);
    fs::write(&b, gzip(different.to_string().as_bytes())).unwrap();
    assert_eq!(import(&mut scores, &a).history_imported, 1);
    let path_a = outputs(&paths).remove(0);
    #[cfg(windows)]
    assert!(path_a.as_os_str().len() > 260, "exercise Windows long paths");
    let original = fs::read(&path_a).unwrap();
    // Changing a chart's text encoding can update its title without changing its hash.
    library.conn().execute("UPDATE charts SET title = ?1", ["../再読込:新しい曲名"]).unwrap();
    assert_eq!(import(&mut scores, &copy).unchanged, 1);
    assert_eq!(import(&mut scores, &b).history_imported, 1);
    let files = outputs(&paths);
    assert_eq!(files.len(), 2);
    let path_b = files.iter().find(|file| **file != path_a).unwrap();
    assert!(path_b.file_name().unwrap().to_string_lossy().contains("再読込：新しい曲名"));
    let untouched = fs::read(path_b).unwrap();

    let mut old = load_replay(&path_a).unwrap();
    old.input_excludes_start_margin = false;
    fs::write(&path_a, toml::to_string(&old).unwrap()).unwrap();
    assert_eq!(import(&mut scores, &a).replaced, 1);
    let mut corrupt = original.clone();
    corrupt[0] ^= 1;
    fs::write(&path_a, corrupt).unwrap();
    assert_eq!(import(&mut scores, &a).replaced, 1);
    assert_eq!(import(&mut scores, &a).unchanged, 1);
    fs::write(&a, b"invalid gzip").unwrap();
    assert_eq!(import(&mut scores, &a).unsupported, 1);
    assert_eq!(fs::read(&path_a).unwrap(), original);
    assert_eq!(fs::read(path_b).unwrap(), untouched);
    assert_eq!(outputs(&paths), files);
    assert_eq!(changes(&scores), before);
}

#[test]
fn log_scan_is_bounded_cancellable_and_keeps_valid_files_among_bad_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = profile_paths(tmp.path());
    let (library, mut scores) = databases();
    let before = changes(&scores);
    let player = tmp.path().join("player");
    let dir = day(&player);
    for stamp in ["000001", "000002"] {
        fs::write(dir.join(format!("20261207_{stamp}.brd")), replay_bytes()).unwrap();
    }
    fs::create_dir_all(dir.join("nested")).unwrap();
    fs::write(dir.join("nested/20261207_000003.brd"), replay_bytes()).unwrap();
    fs::write(dir.join("20261207_250000.brd"), replay_bytes()).unwrap();
    fs::write(dir.join("20261208_010101.brd"), replay_bytes()).unwrap();
    fs::write(dir.join("invalid_1.brd"), replay_bytes()).unwrap();
    fs::write(dir.join("20261207_000004.brd"), b"invalid gzip").unwrap();
    fs::write(
        dir.join("20261207_000005.brd"),
        gzip(json!([replay_value()]).to_string().as_bytes()),
    )
    .unwrap();
    let mut missing = replay_value();
    missing["sha256"] = json!("05".repeat(32));
    fs::write(dir.join("20261207_000006.brd"), gzip(missing.to_string().as_bytes())).unwrap();
    let mut empty = replay_value();
    empty["keyinput"] = json!("");
    fs::write(dir.join("20261207_000007.brd"), gzip(empty.to_string().as_bytes())).unwrap();
    let request = ImportBeatorajaReplaysRequest::new(&player);
    let first = import_beatoraja_replays_with_progress(
        &library,
        &mut scores,
        &paths,
        &request,
        |_| {},
        || true,
    )
    .unwrap();
    assert!(first.cancelled && first.scanned == 0 && !paths.replay_dir.exists());
    let stop = Cell::new(false);
    let partial = import_beatoraja_replays_with_progress(
        &library,
        &mut scores,
        &paths,
        &request,
        |progress| {
            assert_eq!(progress.total, 9);
            stop.set(progress.done == 1);
        },
        || stop.get(),
    )
    .unwrap();
    assert!(partial.cancelled);
    assert_eq!((partial.scanned, partial.history_imported, outputs(&paths).len()), (1, 1, 1));
    let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
    assert_eq!((report.scanned, report.history_imported, report.unchanged), (9, 1, 1));
    assert_eq!((report.unsupported, report.missing_chart, report.empty_input), (5, 1, 1));
    assert_eq!(outputs(&paths).len(), 2);
    assert_eq!(changes(&scores), before);
}

#[cfg(unix)]
#[test]
fn log_scan_and_output_refuse_linked_directories() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let paths = profile_paths(tmp.path());
    let (library, mut scores) = databases();
    let player = tmp.path().join("player");
    let dir = day(&player);
    let outside = tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("20261208_120000.brd"), replay_bytes()).unwrap();
    symlink(&outside, dir.with_file_name("08")).unwrap();
    paths.ensure_dirs().unwrap();
    symlink(&outside, history_directory(&paths.replay_dir)).unwrap();
    fs::write(dir.join("20261207_120000.brd"), replay_bytes()).unwrap();
    let report = import_beatoraja_replays(
        &library,
        &mut scores,
        &paths,
        &ImportBeatorajaReplaysRequest::new(&player),
    )
    .unwrap();
    assert_eq!((report.scanned, report.unsupported, report.imported), (1, 1, 0));
    assert!(!outside.join("2026-12").exists());
}
