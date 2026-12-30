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

fn imported(value: serde_json::Value) -> ReplayFile {
    imported_for(&chart().chart, value, Some(125))
}

fn imported_for(
    chart: &PlayableChart,
    mut value: serde_json::Value,
    threshold: Option<u32>,
) -> ReplayFile {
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
            h_random_threshold_ms: threshold,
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
        &mut bmz_audio_contract::queue::ScheduledSoundQueue::new(),
    );
    session
}

#[test]
fn native_chart_modifiers_reproduce_notes_damage_and_scroll_for_replay_course_and_retry() {
    use crate::config::profile_config::{
        AssistLongNoteMode as Ln, AssistMineMode as Mine, AssistScrollMode as Scroll,
    };
    use crate::storage::replay::{load_replay, save_replay};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("modifiers.bms");
    let replay_path = dir.path().join("source.bmzreplay");
    std::fs::write(
        &path,
        "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#00111:0101\n#00112:00010001\n#00219:0101\n#00312:01\n",
    )
    .unwrap();
    let transform = |options: PlayStartOptions| {
        let source = bmz_chart::import::import_chart(&path, None, false).unwrap();
        let options = play_session_options_from_start(&AppConfig::default(), options);
        transform_chart_import_with_source(source, LegacySource::NotLegacy, &options).unwrap()
    };
    let notes = |chart: &PlayableChart| {
        chart
            .lane_notes
            .iter()
            .flatten()
            .map(|note| (note.lane, note.time, note.kind, note.damage))
            .collect::<Vec<_>>()
    };
    let holds = |chart: &PlayableChart| {
        chart
            .long_notes
            .iter()
            .map(|pair| (pair.lane, pair.start_time, pair.end_time, pair.mode))
            .collect::<Vec<_>>()
    };
    for (ln, rate, mines, scroll, expected) in [
        (Ln::Off, 1.0, Mine::Off, Scroll::Off, Some((0, 0, 0))),
        (Ln::AddLn, 1.0, Mine::Off, Scroll::Off, Some((5, 0, 0))),
        (Ln::Off, 1.0, Mine::AddRandom, Scroll::Off, Some((0, 10, 0))),
        (Ln::Off, 1.0, Mine::AddNear, Scroll::Off, Some((0, 12, 0))),
        (Ln::Off, 1.0, Mine::AddBlank, Scroll::Off, Some((0, 57, 0))),
        (Ln::Off, 1.0, Mine::Off, Scroll::Add, Some((0, 0, 4))),
        (Ln::AddLn, 1.0, Mine::AddBlank, Scroll::Add, Some((5, 52, 4))),
        (Ln::AddLn, 0.5, Mine::AddRandom, Scroll::Add, None),
    ] {
        let assist = AssistOptionConfig {
            long_note_mode: ln,
            long_note_rate: rate,
            mine_mode: mines,
            scroll_mode: scroll,
            scroll_rate: 0.5,
            scroll_section: 1,
            ..Default::default()
        };
        let partial = rate < 1.0;
        let original = transform(PlayStartOptions {
            assist,
            arrange: if partial { ArrangeOption::Random } else { ArrangeOption::Normal },
            arrange_seed: Some(if partial { 0 } else { 42 }),
            random_trainer_seed: partial.then_some(555),
            ..Default::default()
        });
        assert!(original.assist_runtime.score_update_enabled());
        assert!(!original.score_save_disabled);
        let applied = &original.applied_arrange;
        let modifiers = applied.bmz_chart_modifiers.unwrap();
        if let Some(expected) = expected {
            let count = (
                original.chart.long_notes.len(),
                original
                    .chart
                    .lane_notes
                    .iter()
                    .flatten()
                    .filter(|n| n.kind == NoteKind::Mine)
                    .count(),
                original.chart.scroll_events.iter().filter(|e| e.factor != 1.0).count(),
            );
            assert_eq!(count, expected, "{assist:?}");
        } else {
            assert_eq!((modifiers.seed, applied.seed), (0, Some(555)));
            assert!((1..5).contains(&original.chart.long_notes.len()));
        }
        let file = ReplayFile::new(
            original.chart.identity.file_sha256,
            1,
            None,
            applied.arrange,
            applied.seed,
            applied.pattern.clone(),
            vec![],
        )
        .with_bmz_modifiers(modifiers);
        save_replay(&replay_path, &file).unwrap();
        let file = load_replay(&replay_path).unwrap();
        let profile = AssistOptionConfig {
            mark_note: true,
            judge_area: true,
            mine_mode: Mine::AddNear,
            long_note_mode: Ln::AddLn,
            long_note_rate: 0.1,
            scroll_mode: Scroll::Add,
            ..Default::default()
        };
        let mut single = PlayStartOptions { assist: profile, ..Default::default() };
        crate::screens::play_start::apply_replay(&mut single, &file).unwrap();
        assert!(single.assist.mark_note && single.assist.judge_area);
        let mut course = PlayStartOptions::default();
        apply_queued_replay(
            &mut course,
            &QueuedCourseReplay {
                replay: file,
                chart_id: 1,
                chart_sha256: original.chart.identity.file_sha256,
                position: 0,
            },
        )
        .unwrap();
        let single = transform(single);
        let mut retry = PlayStartOptions { assist: profile, ..Default::default() };
        apply_arrange_override(&mut retry, &single.applied_arrange);
        assert!(retry.replay_player.is_none());
        for restored in [single, transform(course), transform(retry)] {
            assert_eq!(notes(&restored.chart), notes(&original.chart));
            assert_eq!(holds(&restored.chart), holds(&original.chart));
            assert_eq!(restored.chart.scroll_events, original.chart.scroll_events);
            assert_eq!(restored.applied_arrange.bmz_chart_modifiers, Some(modifiers));
            assert!(!restored.score_save_disabled);
        }
    }
}

#[test]
fn dynamic_branches_keep_the_modifier_seed_drawn_before_the_lane_seed() {
    use crate::config::profile_config::{AssistMineMode, AssistScrollMode};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("branch.bms");
    std::fs::write(&path, "#BPM 120\n#WAV01 a.wav\n#CONDITIONAL 1\n#WHEN SCORE==0\n#00111:0101\n#DEFAULT\n#00112:0101\n#ENDCONDITIONAL\n#00219:0101\n#00312:01\n").unwrap();
    let source = bmz_chart::import::import_chart(&path, None, false).unwrap();
    let options = PlaySessionOptions {
        arrange: ArrangeOption::Random,
        arrange_seed: Some(0),
        random_trainer_seed: Some(555),
        assist: AssistOptionConfig {
            mine_mode: AssistMineMode::AddRandom,
            scroll_mode: AssistScrollMode::Add,
            scroll_section: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    let transformed =
        transform_chart_import_with_source(source, LegacySource::NotLegacy, &options).unwrap();
    assert_eq!(transformed.applied_arrange.seed, Some(555));
    let chart = &transformed.chart;
    let program = chart.metadata.conditional.as_ref().unwrap();
    for branch in [0, 1] {
        let materialized = program.materialize(&[Some(branch)]).unwrap();
        assert_eq!(chart.scroll_events, materialized.scroll_events);
        let mines = |c: &PlayableChart| {
            c.lane_notes
                .iter()
                .flatten()
                .filter_map(|n| n.damage.map(|d| (n.time, d)))
                .collect::<Vec<_>>()
        };
        if branch == 1 {
            assert_eq!(mines(&materialized), mines(chart));
        }
    }
}

#[test]
fn imported_s_random_uses_integer_milliseconds_and_hidden_notes_do_not_block_repeats() {
    use crate::storage::replay::{load_replay, save_replay};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("timing.bme");
    let replay_path = dir.path().join("timing.bmzreplay");
    for (length, hidden, second, final_ms) in [
        ("0.04", false, 7, 4080),
        ("0.0405", false, 7, 4081),
        ("0.041", false, 1, 4082),
        ("0.04", true, 1, 4080),
    ] {
        let notes = if hidden { "#00131:01\n#00111:0001" } else { "#00111:0101" };
        std::fs::write(
            &path,
            format!(
                "#PLAYER 1\n#BPM 120\n#RANK 2\n#WAV01 a.wav\n#00102:{length}\n{notes}\n#00319:01\n"
            ),
        )
        .unwrap();
        let source = bmz_chart::import::import_chart(&path, None, false).unwrap();
        let mut keylog = vec![
            json!({"keycode":0,"time":2000,"pressed":true}),
            json!({"keycode":0,"time":2010,"pressed":false}),
        ];
        if hidden {
            keylog.clear();
        }
        keylog.push(json!({"keycode":second - 1,"time":2040,"pressed":true}));
        keylog.push(json!({"keycode":2,"time":final_ms,"pressed":true}));
        let file = imported_for(
            &source.chart,
            json!({
                "randomoption":4, "randomoptionseed":14, "keylog":keylog,
            }),
            None,
        );
        save_replay(&replay_path, &file).unwrap();
        let mut start = PlayStartOptions::default();
        crate::screens::play_start::apply_replay(&mut start, &load_replay(&replay_path).unwrap())
            .unwrap();
        let options = play_session_options_from_start(&AppConfig::default(), start);
        assert_eq!(options.s_random_scheme, SRandomScheme::BeatorajaV1);
        let transformed =
            transform_chart_import_with_source(source, LegacySource::NotLegacy, &options).unwrap();
        let mut notes: Vec<_> = transformed.chart.lane_notes.iter().flatten().collect();
        notes.sort_by_key(|note| note.time);
        assert_eq!(notes.iter().map(|n| n.lane.index()).collect::<Vec<_>>(), [1, second, 3]);
        assert_eq!(notes[0].kind == NoteKind::Invisible, hidden);
        let profile = ProfileConfig::new_default("default", "Default", 1);
        let mut session = build_game_session(Arc::new(transformed.chart), &profile, options);
        session.audio_clock.running = true;
        session.audio_clock.current_frame.store(7 * 48_000, std::sync::atomic::Ordering::Relaxed);
        bmz_gameplay::session::advance_session_frame(
            &mut session,
            &mut bmz_audio::queue::ScheduledSoundQueue::new(),
        );
        assert_eq!(session.score.ex_score(), if hidden { 4 } else { 6 });
    }
}

#[test]
fn imported_per_note_arrangements_keep_the_recorded_threshold_and_lane_order() {
    use crate::storage::replay::parse_replay;
    // Lane sequences from beatoraja's NoteShuffleModifier with seed 14.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shuffle.bme");
    let normal = "#00102:0.0405\n#00111:0101\n#00319:01";
    let hidden = "#00102:0.04\n#00131:01\n#00111:0001\n#00319:01";
    let hran = "#00102:0.1255\n#00111:0101\n#00319:01";
    let fractions = "#00102:0.0405\n#00111:01010101\n#00202:0.0405\n#00211:01010101\n#00319:01";
    let long =
        "#LNTYPE 1\n#00151:0101\n#00112:00010000\n#00213:01\n#00319:01\n#00412:0101\n#00511:01";
    let dp =
        "#00111:01\n#00112:01\n#00121:01\n#00122:01\n#00219:01\n#00229:01\n#00316:01\n#00326:01";
    for (chart, option, threshold, expected) in [
        (normal, 9, None, &[6, 5, 5][..]),
        (fractions, 4, None, &[1, 7, 4, 3, 6, 2, 5, 7, 6]),
        (fractions, 9, None, &[6, 5, 4, 0, 2, 4, 7, 0, 5]),
        (hidden, 9, None, &[6, 3, 5]),
        (normal, 7, None, &[0, 1, 0]),
        (hidden, 7, None, &[6, 0, 0]),
        (hran, 6, None, &[1, 7, 3]),
        (hran, 6, Some(100), &[1, 1, 3]),
        (hidden, 6, None, &[1, 1, 3]),
        (long, 4, None, &[1, 7, 1, 3, 2, 6, 4, 3]),
        (long, 9, None, &[6, 5, 6, 3, 1, 4, 7, 3]),
        (dp, 7, None, &[0, 1, 14, 15, 0, 15, 0, 15]),
    ] {
        let player = if chart == dp { 2 } else { 1 };
        std::fs::write(&path, format!("#PLAYER {player}\n#BPM 120\n#WAV01 a.wav\n{chart}\n"))
            .unwrap();
        let source = bmz_chart::import::import_chart(&path, None, false).unwrap();
        let file = imported_for(
            &source.chart,
            json!({
                "randomoption":option,"randomoption2":option,"randomoptionseed":14,"randomoption2seed":14,
                "keylog":[{"keycode":1,"time":2000,"pressed":true}]
            }),
            threshold,
        );
        let loaded = parse_replay(&toml::to_string(&file).unwrap()).unwrap();
        let mut start = PlayStartOptions { h_random_threshold_ms: Some(999), ..Default::default() };
        crate::screens::play_start::apply_replay(&mut start, &loaded).unwrap();
        assert_eq!(start.h_random_threshold_ms, Some(threshold.unwrap_or(125)));
        let options = play_session_options_from_start(&AppConfig::default(), start);
        let prepared =
            transform_chart_import_with_source(source, LegacySource::NotLegacy, &options).unwrap();
        let mut lanes: Vec<_> = prepared
            .chart
            .lane_notes
            .iter()
            .flatten()
            .map(|note| (note.time, note.lane.index()))
            .collect();
        lanes.sort_unstable();
        if chart == fractions {
            // 2,080,999 us for the shuffle, 2,081,000 us on the scoring clock.
            assert_eq!(lanes[4].0, TimeUs(2_081_000));
        }
        assert_eq!(
            lanes.iter().map(|l| l.1).collect::<Vec<_>>(),
            expected,
            "{chart}, option={option}"
        );
    }
}

#[test]
fn ed_rian_replays_recorded_branches_independently_of_static_random() {
    use crate::storage::replay::parse_replay;
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};
    let path = std::path::Path::new("branches.bme");
    let chart = |body: &str| {
        let source = format!(
            "#PLAYER 1\n#BPM 120\n#RANK 2\n#WAV01 a.wav\n{body}\n#RANDOM 2\n#IF 1\n#00319:01\n#ENDIF\n#ENDRANDOM\n"
        );
        import_chart_bytes_with_assets(
            path,
            source.as_bytes(),
            BmsRandomSource::Choices { random: vec![1], switches: Vec::new() },
            AssetLookup::Declared,
        )
        .unwrap()
    };
    let conditional =
        "#CONDITIONAL 1\n#WHEN SCORE==0\n#00111:01\n#DEFAULT\n#00112:01\n#ENDCONDITIONAL";
    let replay = |source: &PlayableChart, branches: serde_json::Value| {
        let file = imported_for(
            source,
            json!({
                "rand":[1], "conditionalBranches":branches,
                "keylog":[{"keycode":0,"time":2000,"pressed":true},{"keycode":6,"time":6000,"pressed":true}]
            }),
            None,
        );
        let file = parse_replay(&toml::to_string(&file).unwrap()).unwrap();
        assert_eq!(file.bms_random_choices.as_deref(), Some(&[1][..]));
        let mut start = PlayStartOptions::default();
        crate::screens::play_start::apply_replay(&mut start, &file).unwrap();
        play_session_options_from_start(&AppConfig::default(), start)
    };
    for (branches, branch, ex, message) in [
        (json!([0]), 0, 4, "ED-rianの記録枝を復元"),
        (json!([1]), 1, 2, "ED-rianの記録枝を復元"),
        (json!(null), 1, 2, "DEFAULTで参考再生"),
    ] {
        let source = chart(conditional);
        let options = replay(&source.chart, branches);
        let prepared =
            transform_chart_import_with_source(source, LegacySource::NotLegacy, &options).unwrap();
        assert!(prepared.chart.metadata.kaleid.diagnostics.iter().any(|d| d.contains(message)));
        let profile = ProfileConfig::new_default("default", "Default", 1);
        let mut session = build_game_session(Arc::new(prepared.chart), &profile, options);
        session.audio_clock.running = true;
        session.audio_clock.current_frame.store(9 * 48_000, std::sync::atomic::Ordering::Relaxed);
        bmz_gameplay::session::advance_session_frame(
            &mut session,
            &mut bmz_audio::queue::ScheduledSoundQueue::new(),
        );
        assert_eq!(session.conditional.decisions[0].branch, branch);
        assert_eq!(session.conditional.decisions[0].time, TimeUs(2_000_000));
        assert_eq!(session.score.ex_score(), ex, "{:?}", session.chart.lane_notes);
    }
    for (body, branches) in [
        (conditional, json!([])),
        (conditional, json!([0, 1])),
        (conditional, json!([2])),
        ("", json!([0])),
    ] {
        let source = chart(body);
        let options = replay(&source.chart, branches);
        assert!(
            transform_chart_import_with_source(source, LegacySource::NotLegacy, &options).is_err()
        );
    }
}

#[test]
fn ed_rian_battle_validates_the_opponent_chart_and_replays_only_the_opponent_branch() {
    let path = std::path::Path::new("battle.bme");
    let source = b"#PLAYER 1\n#BPM 120\n#RANK 2\n#WAV01 a.wav\n#RANDOM 2\n#IF 1\n#CONDITIONAL 1\n#WHEN SCORE==0\n#00112:01\n#DEFAULT\n#00111:01\n#ENDCONDITIONAL\n#ENDIF\n#ENDRANDOM\n#00319:01\n";
    let load = |request: &PlaySessionOptions| {
        let import = bmz_chart::import::import_chart_bytes_with_random_source(
            path,
            source,
            bms_random_source_for_chart(request),
            false,
        )?;
        Ok(PlayChartImport {
            source: path.into(),
            import,
            legacy_source: LegacySource::NotLegacy,
            archive_resources: None,
        })
    };
    let mut options = PlaySessionOptions {
        session_mode: SessionMode::GBattle,
        rule_mode: RuleMode::Dx,
        bms_random_choices: Some(vec![2]),
        ..Default::default()
    };
    let host = load(&options).unwrap().import.chart;
    assert!(host.metadata.conditional.is_none());
    for (random, branch) in [(1, 2), (2, 1), (1, 1)] {
        let file = imported_for(
            &host,
            json!({
                "rand":[random], "conditionalBranches":[branch],
                "primaryScoringRuleId":"beatoraja",
                "keylog":[{"keycode":0,"time":2000,"pressed":true},{"keycode":6,"time":6000,"pressed":true}]
            }),
            None,
        );
        options.battle_opponent = Some(BattleOpponentOptions {
            replay_player: Some(file.player()),
            bms_random_choices: file.bms_random_choices,
            ..super::legacy_reread_tests::battle_opponent_options()
        });
        let result = load_session_charts(&options, load);
        if random != 1 || branch != 1 {
            assert!(result.is_err());
            continue;
        }
        let (prepared, opponent) = result.unwrap();
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.play.rule_mode = RuleMode::Dx;
        options.opponent_chart = opponent;
        let mut session = build_game_session(Arc::new(prepared.chart), &profile, options.clone());
        session.audio_clock.running = true;
        session.audio_clock.current_frame.store(9 * 48_000, std::sync::atomic::Ordering::Relaxed);
        bmz_gameplay::session::advance_session_frame(
            &mut session,
            &mut bmz_audio::queue::ScheduledSoundQueue::new(),
        );
        assert_eq!(session.rule_mode, RuleMode::Dx);
        assert!(session.conditional.decisions.is_empty());
        let opponent = session.opponent.independent.as_ref().unwrap();
        assert_eq!(opponent.conditional.decisions[0].branch, 1);
        assert_eq!(opponent.score.ex_score(), 4);
    }
}

#[test]
fn ed_rian_branch_indices_follow_the_evaluation_time_of_the_selected_chart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("retimed.bme");
    std::fs::write(&path, "#PLAYER 1\n#BPM 120\n#WAV01 a.wav\n#BPM01 240\n#STOP01 192\n#CONDITIONAL 1\n#WHEN SCORE==0\n#00108:01\n#00109:01\n#00202:0.5\n#DEFAULT\n#ENDCONDITIONAL\n#CONDITIONAL 3\n#WHEN SCORE==0\n#00411:01\n#DEFAULT\n#00419:01\n#ENDCONDITIONAL\n").unwrap();
    let source = bmz_chart::import::import_chart(&path, None, false).unwrap();
    assert_eq!(source.chart.metadata.conditional_evaluation_times[1], TimeUs(6_000_000));
    let file = imported_for(
        &source.chart,
        json!({
            "conditionalBranches":[0,0],
            "keylog":[{"keycode":0,"time":5500,"pressed":true}]
        }),
        None,
    );
    let options = options_for(file);
    let prepared =
        transform_chart_import_with_source(source, LegacySource::NotLegacy, &options).unwrap();
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut session = build_game_session(Arc::new(prepared.chart), &profile, options);
    session.audio_clock.running = true;
    session.audio_clock.current_frame.store(9 * 48_000, std::sync::atomic::Ordering::Relaxed);
    bmz_gameplay::session::advance_session_frame(
        &mut session,
        &mut bmz_audio::queue::ScheduledSoundQueue::new(),
    );
    assert_eq!(session.conditional.decisions[1].time, TimeUs(4_500_000));
    assert!(
        !session
            .chart
            .metadata
            .kaleid
            .diagnostics
            .iter()
            .any(|d| d.contains("再計算と一致しません"))
    );
    assert_eq!(session.score.ex_score(), 2);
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
        &mut bmz_audio_contract::queue::ScheduledSoundQueue::new(),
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
