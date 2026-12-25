use super::*;
use crate::config::app_config::AppConfig;
use crate::screens::play_start::{
    PlayStartOptions, apply_arrange_override, apply_queued_replay,
    normalize_battle_replay_for_key_mode, play_session_options_from_start,
};
use crate::storage::beatoraja_replay::{BeatorajaReplayConversion, decode_beatoraja_replay};
use crate::storage::replay::{QueuedCourseReplay, ReplayFile};
use bmz_core::input::InputDeviceKind;
use flate2::write::GzEncoder;
use serde_json::json;
use std::io::Write;

fn chart() -> ImportResult {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.bms");
    std::fs::write(&path, "#BPM 120\n#WAV01 a.wav\n#00119:01\n#00216:01\n").unwrap();
    bmz_chart::import::import_chart(&path, None, false).unwrap()
}

fn imported(mut value: serde_json::Value) -> ReplayFile {
    let chart = chart().chart;
    value["sha256"] = json!(crate::storage::common::hash_to_hex(&chart.identity.file_sha256));
    let mut encoded = GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoded.write_all(value.to_string().as_bytes()).unwrap();
    decode_beatoraja_replay(encoded.finish().unwrap().as_slice())
        .unwrap()
        .to_replay_file(BeatorajaReplayConversion {
            key_mode: chart.source_key_mode(),
            ln_policy: crate::ln_policy::LnScorePolicy::ForceLn,
            judge_constraint: bmz_core::course::CourseJudgeConstraint::Normal,
            device_kind: InputDeviceKind::Keyboard,
            h_random_threshold_ms: Some(125),
            seven_to_nine_type: SevenToNineType::Fixed,
        })
        .unwrap()
}

fn options_for(replay: ReplayFile) -> PlaySessionOptions {
    let mut options = PlayStartOptions {
        key_mode_conversion: KeyModeConversionConfig::SevenToSix,
        seven_to_nine_rule_mode: SevenToNineRuleMode::Keys7,
        ..Default::default()
    };
    apply_queued_replay(
        &mut options,
        &QueuedCourseReplay {
            position: 0,
            chart_id: 1,
            chart_sha256: replay.chart_sha256_bytes().unwrap(),
            replay,
        },
    )
    .unwrap();
    play_session_options_from_start(&AppConfig::default(), options)
}

fn play(options: PlaySessionOptions) -> GameSession {
    let transformed =
        transform_chart_import_with_source(chart(), LegacySource::NotLegacy, &options).unwrap();
    assert!(transformed.score_save_disabled);
    let mut retry = PlayStartOptions::default();
    apply_arrange_override(&mut retry, &transformed.applied_arrange);
    assert_eq!(retry.beatoraja_replay_layout, options.beatoraja_replay_layout);
    assert!(retry.score_save_disabled);
    if retry.beatoraja_replay_layout.and_then(BeatorajaReplayLayout::modifiers).is_some() {
        // A fresh user profile can have incompatible assists on a manual retry.
        retry.assist.mine_mode = crate::config::profile_config::AssistMineMode::AddBlank;
        retry.assist.long_note_mode = crate::config::profile_config::AssistLongNoteMode::Remove;
    }
    let retry = play_session_options_from_start(&AppConfig::default(), retry);
    let retried =
        transform_chart_import_with_source(chart(), LegacySource::NotLegacy, &retry).unwrap();
    let layout = |chart: &PlayableChart| {
        chart
            .lane_notes
            .iter()
            .flatten()
            .map(|note| (note.lane, note.time, note.kind))
            .collect::<Vec<_>>()
    };
    assert_eq!(layout(&retried.chart), layout(&transformed.chart));
    assert!(retried.score_save_disabled);
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(transformed.chart), &profile, options);
    session.audio_clock.running = true;
    session.audio_clock.current_frame.store(9 * 48_000, std::sync::atomic::Ordering::Relaxed);
    bmz_gameplay::session::advance_session_frame(
        &mut session,
        &mut bmz_audio::queue::ScheduledSoundQueue::new(),
    );
    session
}

#[test]
fn legacy_replay_keeps_microsecond_spacing_and_invisible_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.bms");
    let replay = crate::storage::replay::parse_replay(
        r#"
version = 9
chart_sha256 = "0101010101010101010101010101010101010101010101010101010101010101"
played_at = 42
arrange = "SRandom"
arrange_seed = 14
seed_scheme = "beatoraja_24bit_v1"
s_random_scheme = "legacy_40ms_v1"
events = []
"#,
    )
    .unwrap();
    let mut start = PlayStartOptions::default();
    start.assist.mine_mode = crate::config::profile_config::AssistMineMode::AddBlank;
    crate::screens::play_start::apply_replay(&mut start, &replay).unwrap();
    let options = play_session_options_from_start(&AppConfig::default(), start);
    for (interval, notes, expected) in
        [("0.0405", "#00111:0101", Lane::Key1), ("0.04", "#00131:01\n#00111:0001", Lane::Key7)]
    {
        std::fs::write(
            &path,
            format!("#BPM 120\n#WAV01 a.wav\n#00102:{interval}\n{notes}\n#00319:01\n"),
        )
        .unwrap();
        let source = bmz_chart::import::import_chart(&path, None, false).unwrap();
        let transformed =
            transform_chart_import_with_source(source, LegacySource::NotLegacy, &options).unwrap();
        let mut notes: Vec<_> = transformed.chart.lane_notes.iter().flatten().collect();
        notes.sort_by_key(|note| note.time);
        assert_eq!(notes.len(), 3);
        assert_eq!((notes[0].lane, notes[1].lane), (Lane::Key1, expected));
    }
}

#[test]
fn recorded_modifiers_survive_course_loading_and_retry_before_mirror_and_key_conversion() {
    for (conversion, expected_mode, lane) in
        [(0, KeyMode::K7, Lane::Key1), (1, KeyMode::K9, Lane::Key2), (2, KeyMode::K14, Lane::Key1)]
    {
        let mut replay = imported(json!({
            "keyModeConvert": conversion, "sevenToNinePattern": 6, "randomoption": 1,
            "chartModifiers": { "longnoteMode": 3, "longnoteRate": 1.0, "seed": 42 },
            "keylog": [
                {"keycode": i32::from(conversion == 1), "time": 2000, "pressed": true},
                {"keycode": i32::from(conversion == 1), "time": 4000, "pressed": false}
            ]
        }));
        let before = replay.events.clone();
        assert!(
            normalize_battle_replay_for_key_mode(
                &mut replay,
                bmz_core::key_mode::SourceKeyMode::K7
            )
            .is_err()
        );
        assert_eq!(before, replay.events);
        let options = options_for(replay);
        assert!(options.score_save_disabled);
        let session = play(options);
        assert_eq!(session.key_modes().rule().raw(), expected_mode);
        let mut lanes = session
            .chart
            .long_notes
            .iter()
            .map(|pair| {
                assert_eq!(pair.mode, Some(LongNoteMode::Cn));
                assert_eq!((pair.start_time.0, pair.end_time.0), (2_000_000, 4_000_000));
                pair.lane
            })
            .collect::<Vec<_>>();
        lanes.sort_by_key(|lane| lane.index());
        if conversion == 2 {
            assert_eq!(lanes, [lane, Lane::Key14]);
            assert_eq!(session.scored_total_notes, 6);
        } else {
            assert_eq!(lanes, [lane]);
            assert_eq!(session.scored_total_notes, 3);
        }
        assert_eq!(session.score.ex_score(), 4);
    }
}

#[test]
fn single_replay_restores_its_ln_policy_without_overriding_a_course() {
    use crate::ln_policy::{LnPolicySetting, LnScorePolicy};
    use crate::screens::play_start::apply_replay;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.bms");
    std::fs::write(&path, "#BPM 120\n#WAV01 a.wav\n#00159:0101\n").unwrap();
    let profile = ProfileConfig::new_default("default", "Default", 1);
    assert_eq!(profile.play.ln_mode_policy, LnPolicySetting::AutoLn);
    let mut replay = imported(json!({
        "primaryScoringRuleId": "beatoraja",
        "keylog": [{"keycode": 6, "time": 2000, "pressed": true}]
    }));
    replay.ln_policy = "ForceCn".into();
    let mut start = PlayStartOptions::default();
    apply_replay(&mut start, &replay).unwrap();
    let options = play_session_options_from_start(&AppConfig::default(), start);
    let chart = bmz_chart::import::import_chart(&path, None, false).unwrap();
    let prepared =
        transform_chart_import_with_source(chart, LegacySource::NotLegacy, &options).unwrap();
    assert_eq!(prepared.score_key.ln_policy, LnScorePolicy::ForceCn);
    let session = build_game_session(Arc::new(prepared.chart), &profile, options);
    assert_eq!(session.scored_total_notes, 2);
    assert_eq!(options_for(replay.clone()).ln_policy_setting, LnPolicySetting::AutoLn);

    replay.ln_policy = "Unknown".into();
    let mut invalid = PlayStartOptions::default();
    assert!(apply_replay(&mut invalid, &replay).is_err());
    assert!(invalid.replay_player.is_none());
    assert!(invalid.replay_ln_setting.is_none());
}

#[test]
fn native_replay_uses_recorded_rule_for_the_chart_and_judge_but_not_manual_retry() {
    use crate::storage::replay::{load_replay, save_replay};
    use bmz_core::input::InputKind;
    use bmz_core::replay::ReplayEvent;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rank.bms");
    std::fs::write(&path, "#BPM 120\n#RANK 2\n#WAV01 a.wav\n#00119:01\n").unwrap();
    let replay_path = dir.path().join("rank.bmzreplay");
    for (recorded, selected, expected_ex) in [
        (Some(RuleMode::Beatoraja), RuleMode::Lr2Oraja, 1),
        (Some(RuleMode::Lr2Oraja), RuleMode::Beatoraja, 2),
        (None, RuleMode::Lr2Oraja, 2),
    ] {
        let source = bmz_chart::import::import_chart(&path, None, false).unwrap();
        let mut file = ReplayFile::new(
            source.chart.identity.file_sha256,
            1,
            None,
            ArrangeOption::Normal,
            None,
            None,
            vec![ReplayEvent {
                applied_after: None,
                lane: Lane::Key7,
                kind: InputKind::Press,
                time: TimeUs(2_018_000),
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            }],
        );
        file.rule_mode = recorded;
        save_replay(&replay_path, &file).unwrap();
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.play.rule_mode = selected;
        let mut start = PlayStartOptions::default();
        crate::screens::play_start::apply_replay(&mut start, &load_replay(&replay_path).unwrap())
            .unwrap();
        let expected = recorded.unwrap_or(selected);
        assert_eq!(start.playback_rule(selected), expected);
        let mut options = play_session_options_from_start(&AppConfig::default(), start);
        options.rule_mode = selected;
        let transformed =
            transform_chart_import_with_source(source, LegacySource::NotLegacy, &options).unwrap();
        assert_eq!(transformed.score_key.rule_mode, expected);
        let mut session = build_game_session(Arc::new(transformed.chart), &profile, options);
        assert_eq!(session.rule_mode, expected);
        session.audio_clock.running = true;
        session.audio_clock.current_frame.store(5 * 48_000, std::sync::atomic::Ordering::Relaxed);
        bmz_gameplay::session::advance_session_frame(
            &mut session,
            &mut bmz_audio::queue::ScheduledSoundQueue::new(),
        );
        assert_eq!(session.score.ex_score(), expected_ex);
        let mut retry = PlayStartOptions::default();
        apply_arrange_override(&mut retry, &transformed.applied_arrange);
        assert_eq!(retry.playback_rule(profile.play.rule_mode), selected);
    }
}

#[test]
fn imported_layout_uses_its_original_rule_only_while_playing_the_recording() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    for conversion in [1, 2] {
        let file = imported(json!({
            "keyModeConvert": conversion,
            "keylog": [{"keycode": 1, "time": 2000, "pressed": true}]
        }));
        let mut start = PlayStartOptions::default();
        crate::screens::play_start::apply_replay(&mut start, &file).unwrap();
        assert_eq!(start.playback_rule(RuleMode::Lr2), RuleMode::Beatoraja);
        let mut options = play_session_options_from_start(&AppConfig::default(), start);
        options.rule_mode = profile.play.rule_mode;
        assert_eq!(options.chart_rule(), RuleMode::Beatoraja);
        let transformed =
            transform_chart_import_with_source(chart(), LegacySource::NotLegacy, &options).unwrap();
        assert_eq!(transformed.score_key.rule_mode, RuleMode::Beatoraja);
        let session = build_game_session(Arc::new(transformed.chart), &profile, options.clone());
        assert_eq!(session.rule_mode, RuleMode::Beatoraja);
        options.replay_player = None;
        assert_eq!(options.chart_rule(), RuleMode::Lr2);
        assert_eq!(profile.play.rule_mode, RuleMode::Lr2);
    }
    let mut ordinary = options_for(imported(json!({
        "keyModeConvert": 0,
        "keylog": [{"keycode": 1, "time": 2000, "pressed": true}]
    })));
    ordinary.rule_mode = RuleMode::Lr2;
    assert_eq!(ordinary.chart_rule(), RuleMode::Lr2);
}

#[test]
fn explicit_beatoraja_scoring_is_local_to_playback_even_under_a_different_profile() {
    use crate::config::profile_config::JudgeAlgorithmConfig;
    use bmz_gameplay::judge::model::JudgeAlgorithm;

    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    profile.judge.judge_algorithm = JudgeAlgorithmConfig::Lowest;
    profile.play.assist.expand_judge = true;
    profile.play.assist.key_pgreat_rate = 25;
    let file = imported(json!({
        "primaryScoringRuleId": "beatoraja",
        "requestedPrimaryScoringRuleId": "angolmois",
        "judgeAlgorithm": "Score",
        "config": {"judgetype": "Duration"},
        "scoringSettings": {
            "customJudge": true, "keyPerfectGreat": 200, "scratchPerfectGreat": 25
        },
        "keylog": [
            {"keycode": 6, "time": 2028, "pressed": true},
            {"keycode": 7, "time": 4028, "pressed": true}
        ]
    }));
    let mut start = PlayStartOptions { assist: profile.play.assist, ..Default::default() };
    crate::screens::play_start::apply_replay(&mut start, &file).unwrap();
    assert_eq!(start.playback_rule(profile.play.rule_mode), RuleMode::Beatoraja);
    let mut options = play_session_options_from_start(&AppConfig::default(), start);
    options.rule_mode = profile.play.rule_mode;
    let transformed =
        transform_chart_import_with_source(chart(), LegacySource::NotLegacy, &options).unwrap();
    assert_eq!(transformed.score_key.rule_mode, RuleMode::Beatoraja);
    let mut session = build_game_session(Arc::new(transformed.chart), &profile, options);
    assert_eq!(session.rule_mode, RuleMode::Beatoraja);
    assert_eq!(session.judge.core.algorithm, JudgeAlgorithm::Score);
    assert_eq!(session.judge.core.window_rates.scratch, [200, 100, 100]);
    session.audio_clock.running = true;
    session.audio_clock.current_frame.store(9 * 48_000, std::sync::atomic::Ordering::Relaxed);
    bmz_gameplay::session::advance_session_frame(
        &mut session,
        &mut bmz_audio::queue::ScheduledSoundQueue::new(),
    );
    assert_eq!((session.scored_total_notes, session.score.ex_score()), (2, 4));

    let mut retry = PlayStartOptions { assist: profile.play.assist, ..Default::default() };
    apply_arrange_override(&mut retry, &transformed.applied_arrange);
    assert_eq!(retry.playback_rule(profile.play.rule_mode), RuleMode::Lr2);
    let retry = play_session_options_from_start(&AppConfig::default(), retry);
    let manual = build_game_session(Arc::new(chart().chart), &profile, retry);
    assert!(manual.replay_player.is_none());
    assert_eq!(manual.rule_mode, RuleMode::Lr2);
    assert_eq!(manual.judge.core.algorithm, JudgeAlgorithm::Lowest);
    assert_eq!(manual.judge.core.window_rates.keys[0], 25);
}

#[test]
fn seven_to_nine_arranges_before_conversion_and_judges_recorded_pms_buttons() {
    let mut replay = imported(json!({
        "keyModeConvert": 1,
        "sevenToNinePattern": 6,
        "sevenToNineType": 1,
        "sevenToNineHranThresholdBPM": 180,
        "randomoption": 1,
        "keylog": [
            {"keycode": 1, "time": 2000, "pressed": true},
            {"keycode": 8, "time": 4000, "pressed": true}
        ]
    }));
    let before = replay.events.clone();
    assert!(
        normalize_battle_replay_for_key_mode(&mut replay, bmz_core::key_mode::SourceKeyMode::K7)
            .is_err()
    );
    assert_eq!(replay.events, before);
    let options = options_for(replay);
    assert_eq!(options.key_mode_conversion, KeyModeConversionConfig::SevenToNine);
    assert_eq!(options.seven_to_nine_rule_mode, SevenToNineRuleMode::Keys9);
    assert_eq!(options.h_random_threshold_ms, Some(125));
    assert_eq!(
        options.beatoraja_replay_layout,
        Some(BeatorajaReplayLayout::SevenToNine { threshold_ms: 84, modifiers: None })
    );
    let mut wrong_chart = chart();
    wrong_chart.chart.metadata.key_modes =
        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K9);
    assert!(
        transform_chart_import_with_source(wrong_chart, LegacySource::NotLegacy, &options).is_err()
    );
    let session = play(options);
    assert_eq!(session.key_modes().rule().raw(), KeyMode::K9);
    assert!(session.replay_lane_projection.is_none());
    assert_eq!(session.chart.lane_notes[Lane::Key2.index()].len(), 1);
    assert_eq!(session.chart.lane_notes[Lane::Key9.index()].len(), 1);
    assert_eq!((session.scored_total_notes, session.score.ex_score()), (2, 4));
}

#[test]
fn double_mirror_auto_moves_original_scratches_before_random_ex() {
    // 1P RANDOM EX swaps key 7 with the empty scratch. 2P keeps key 14.
    let replay = imported(json!({
        "keyModeConvert": 2,
        "doubleMirrorScratch": 1,
        "randomoption": 8,
        "laneShufflePattern": [[0, 1, 2, 3, 4, 5, 7, 6], null],
        "keylog": [
            {"keycode": 7, "time": 2000, "pressed": true},
            {"keycode": 15, "time": 2000, "pressed": true}
        ]
    }));
    let options = options_for(replay);
    assert_eq!(options.key_mode_conversion, KeyModeConversionConfig::Off);
    let mut wrong_chart = chart();
    wrong_chart.chart.metadata.key_modes =
        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14);
    assert!(
        transform_chart_import_with_source(wrong_chart, LegacySource::NotLegacy, &options).is_err()
    );
    let session = play(options);
    assert_eq!(session.key_modes().rule().raw(), KeyMode::K14);
    assert_eq!(session.chart.bgm_events.len(), 2);
    assert!(!session.auto_scratch_lanes[Lane::Scratch.index()]);
    assert_eq!(session.chart.lane_notes[Lane::Scratch.index()].len(), 1);
    assert_eq!(session.chart.lane_notes[Lane::Key14.index()].len(), 1);
    assert_eq!((session.scored_total_notes, session.score.ex_score()), (2, 4));
}
