use super::*;
use bmz_core::key_mode::InputKeyMode;

#[test]
fn cli_overrides_reach_game_session_and_auto_scratch() {
    let crate::cli::Command::Run(options) = crate::cli::parse_command([
        "chart.bms",
        "--gauge",
        "hard",
        "--gas",
        "off",
        "--hispeed",
        "3",
        "--auto-scratch",
        "on",
        "--bga",
        "off",
    ])
    .unwrap() else {
        panic!()
    };
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.set_cli_play(options.play_overrides);
    let session = build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    assert_eq!(session.gauge.selected, GaugeType::Hard);
    assert_eq!(session.hispeed, 3.0);
    assert!(!session.bga_enabled);
    assert!(session.autoplay.is_some());
    let autoplay = session.autoplay.as_ref().unwrap();
    assert!(autoplay.is_lane_enabled(Lane::Scratch));
    assert!(autoplay.is_lane_enabled(Lane::Scratch2));
    assert!(!autoplay.is_lane_enabled(Lane::Key1));
    profile.clear_cli_play();
    let session = build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    assert!(session.autoplay.is_none());
}

#[test]
fn cli_auto_scratch_does_not_autoplay_a_replay() {
    let crate::cli::Command::Run(options) =
        crate::cli::parse_command(["chart.bms", "--auto-scratch", "on"]).unwrap()
    else {
        panic!()
    };
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.set_cli_play(options.play_overrides);
    let session = build_game_session(
        Arc::new(chart()),
        &profile,
        PlaySessionOptions {
            replay_player: Some(ReplayPlayer::default()),
            ..PlaySessionOptions::default()
        },
    );
    // A replay follows its recorded inputs; the CLI override is for live play.
    assert!(session.autoplay.is_none());
}

#[test]
fn profile_auto_scratch_plays_only_scratch_lanes() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let options = PlaySessionOptions {
        assist: AssistOptionConfig { auto_scratch: true, ..Default::default() },
        ..Default::default()
    };
    let session = build_game_session(Arc::new(chart()), &profile, options);
    let autoplay = session.autoplay.as_ref().expect("AUTO SCRATCH autoplays the scratch lanes");
    assert!(!autoplay.is_full());
    assert!(autoplay.is_lane_enabled(Lane::Scratch));
    assert!(autoplay.is_lane_enabled(Lane::Scratch2));
    assert!(!autoplay.is_lane_enabled(Lane::Key1));
}

#[test]
fn profile_auto_scratch_does_not_judge_or_combo_the_scratch() {
    let mut source = chart();
    source.lane_notes = std::array::from_fn(|_| Vec::new());
    source.long_notes.clear();
    let mut scratch = note(1, Lane::Scratch, 1_000_000);
    scratch.sound = Some(bmz_core::ids::SoundId(7));
    source.lane_notes[Lane::Scratch.index()].push(scratch);
    source.lane_notes[Lane::Key1.index()].push(note(2, Lane::Key1, 3_000_000));
    source.total_notes = 2;
    source.end_time = TimeUs(4_000_000);
    let options = PlaySessionOptions {
        assist: AssistOptionConfig { auto_scratch: true, ..Default::default() },
        ..Default::default()
    };
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.judge.input_offset_us = -50_000;
    let mut session = build_game_session(Arc::new(source), &profile, options);
    assert_eq!(session.scored_total_notes, 1);
    let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
    session.audio_clock.schedule_ahead = false;
    for now in [999_999, 1_000_000] {
        session.audio_clock.pause_at(TimeUs(now));
        bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
        let sounds: Vec<_> = audio.drain_all().map(|sound| sound.sound_id).collect();
        if now == 1_000_000 {
            assert_eq!(sounds, [bmz_core::ids::SoundId(7)]);
        } else {
            assert!(sounds.is_empty());
        }
    }
    session.audio_clock.pause_at(TimeUs(1_500_000));
    bmz_gameplay::session::advance_session_frame(&mut session, &mut audio);
    assert!(audio.is_empty());

    assert_eq!(session.score.ex_score(), 0);
    assert_eq!(session.score.combo, 0);
    assert_eq!(session.score.bp(), 0);
    assert_eq!(
        session.chart.notes_for_lane(Lane::Scratch)[0].kind,
        bmz_chart::model::NoteKind::DummyTap
    );
}

#[test]
fn build_game_session_uses_profile_play_settings() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.note_retention = true;
    profile.judge.input_offset_us = 123;
    let chart = Arc::new(chart());

    let options = PlaySessionOptions { autoplay: true, ..PlaySessionOptions::default() };
    let session = build_game_session(chart, &profile, options);

    assert_eq!(session.state, PlayState::Ready);
    assert_eq!(session.gauge.selected, GaugeType::Normal);
    assert!(session.autoplay.is_some());
    assert_eq!(session.offsets.input_offset_us, 123);
    assert!((session.audio_mix.master_volume - 0.5).abs() < 1e-6);
    assert_eq!(session.audio_clock.sample_rate, 48_000);
    assert_eq!(session.hispeed, 2.0);
    assert_eq!(session.hidden_cover, 0.0);
    assert!(session.bga_enabled);
    assert_eq!(session.poor_bga_duration_us, 500_000);
    assert_eq!(session.bga_stretch, 1);
    assert!(session.note_retention);
}

#[test]
fn build_game_session_uses_visual_offset_auto_adjust_from_profile() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.judge.visual_offset_auto_adjust = true;
    let session = build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());

    assert!(session.input_offset_auto_adjust_enabled);
    assert!(session.input_offset_auto_adjust.is_some());
}

fn auto_opponent() -> BattleOpponentOptions {
    BattleOpponentOptions {
        ghost: None,
        replay_player: None,
        replay_judge_rate_percent: 100,
        gauge: None,
        arrange: ArrangeOption::Normal,
        arrange_2p: ArrangeOption::Normal,
        double_option: DoubleOption::Off,
        arrange_seed: None,
        arrange_seed_2p: None,
        legacy_arrange_seed: false,
        packed_seed: None,
        lr2_seed: None,
        bms_random_choices: None,
        bms_switch_choices: None,
        arrange_pattern: None,
        s_random_scheme: SRandomScheme::default(),
        s_random_scheme_2p: None,
        h_random_threshold_ms: None,
        lr2_read_version: Default::default(),
        bmz_chart_modifiers: None,
    }
}

#[test]
fn g_battle_auto_scratch_keeps_the_opponents_scratch_and_free_zone() {
    for (mode, key) in [(KeyMode::K5, "11"), (KeyMode::K7, "19")] {
        let (path, library, id) = super::cases_04::register_temp_bms(&format!(
            "#BPM 120\n#WAV01 scratch.wav\n#001{key}:01\n#002SG:01\n#00316:01\n#004SG:01\n"
        ));
        for independent in [false, true] {
            let session = load_game_session_for_chart(
                &library,
                id,
                &ProfileConfig::new_default("default", "Default", 1),
                PlaySessionOptions {
                    session_mode: SessionMode::GBattle,
                    assist: AssistOptionConfig { auto_scratch: true, ..Default::default() },
                    battle_opponent: independent.then(auto_opponent),
                    ..Default::default()
                },
            )
            .unwrap();
            let chart = &session.chart;
            assert_eq!(chart.source_key_mode().raw(), mode);
            assert_eq!(session.scored_total_notes, 1);
            assert_eq!(chart.bgm_events.len(), 1);
            assert_eq!(chart.notes_for_lane(Lane::Scratch)[0].kind, NoteKind::DummyTap);
            let display = chart.notes_for_lane(Lane::Scratch2);
            assert_eq!(display[0].kind, NoteKind::Tap, "{mode:?} independent={independent}");
            assert_eq!(display[0].sound, Some(chart.bgm_events[0].sound));
            let [zone] = chart.metadata.free_zones.as_slice() else { panic!("missing 2P zone") };
            assert_eq!(zone.lane, Lane::Scratch2);
            assert_eq!(zone.inner_notes, [display[0].id]);
            assert_eq!(zone.note_id, display[1].id);
            if independent {
                let rival = session.opponent.independent.as_ref().unwrap();
                assert_eq!(rival.chart.notes_for_lane(Lane::Scratch)[0].kind, NoteKind::Tap);
                assert_eq!(rival.chart.metadata.free_zones[0].lane, Lane::Scratch);
                assert_eq!(rival.scored_total_notes, 2);
            }
        }
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn g_battle_auto_scratch_keeps_both_opponent_wheels() {
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    let path = data.paths.data_dir.join("wheels.bmson");
    std::fs::write(&path, r#"{
        "version":"1.0.0",
        "info":{"mode_hint":"keyboard-24k","title":"KB","artist":"Test","genre":"Test","level":1,"resolution":240,"init_bpm":120,"judge_rank":2},
        "sound_channels":[{"name":"a.wav","notes":[
            {"x":1,"y":960,"l":0,"c":false},
            {"x":25,"y":1200,"l":0,"c":false},
            {"x":26,"y":1440,"l":0,"c":false}
        ]}]
    }"#).unwrap();
    let id =
        crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 100)
            .unwrap()
            .chart_id;
    let session = load_game_session_for_chart(
        &boot.library_db,
        id,
        &boot.profile_config,
        PlaySessionOptions {
            session_mode: SessionMode::GBattle,
            assist: AssistOptionConfig { auto_scratch: true, ..Default::default() },
            battle_opponent: Some(auto_opponent()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(session.scored_total_notes, 1);
    assert_eq!(session.chart.bgm_events.len(), 2);
    for (own, display) in [(Lane::WheelUp, Lane::WheelUp2), (Lane::WheelDown, Lane::WheelDown2)] {
        assert_eq!(session.chart.notes_for_lane(own)[0].kind, NoteKind::DummyTap);
        assert_eq!(session.chart.notes_for_lane(display)[0].kind, NoteKind::Tap);
    }
}

fn native_opponent_session(mode: KeyMode, primary: Lane, session_mode: SessionMode) -> GameSession {
    let mut player = chart();
    player.metadata.key_modes = PlayKeyModes::from_import(mode);
    player.end_time = TimeUs(2_000_000);
    let mut opponent = player.clone();
    player.lane_notes[primary.index()].push(note(1, primary, 1_000_000));
    opponent.lane_notes[Lane::Key1.index()].push(note(1, Lane::Key1, 1_000_000));
    build_game_session(
        Arc::new(player),
        &ProfileConfig::new_default("default", "Default", 1),
        PlaySessionOptions {
            session_mode,
            battle_opponent: Some(auto_opponent()),
            opponent_chart: Some(Arc::new(opponent)),
            ..Default::default()
        },
    )
}

#[test]
fn non_expanded_opponent_does_not_publish_into_the_players_judgement() {
    for mode in [
        KeyMode::K4,
        KeyMode::K6,
        KeyMode::K8,
        KeyMode::K9,
        KeyMode::K10,
        KeyMode::K14,
        KeyMode::K48,
    ] {
        for session_mode in [SessionMode::GBattle, SessionMode::AutoplayBattle] {
            let mut session = native_opponent_session(mode, Lane::Key2, session_mode);
            session.audio_clock.pause_at(TimeUs(1_000_000));
            bmz_gameplay::session::advance_session_frame(
                &mut session,
                &mut bmz_audio::queue::ScheduledSoundQueue::new(),
            );
            let rival = session.opponent.independent.as_ref().unwrap();
            assert_eq!(rival.score.past_notes, 1, "{mode:?}");
            assert!(
                session.recent_judgements.iter().all(|judge| judge.lane == Lane::Key2),
                "{mode:?} {session_mode:?}"
            );
            assert_eq!(
                session.recent_judgements.len(),
                usize::from(session_mode.primary_autoplay())
            );
            assert!(!rival.publish_display_judgements);
        }
    }
}

#[test]
fn non_expanded_opponent_keeps_both_sides_of_the_players_native_dp_field() {
    use crate::screens::play_snapshot::{
        PlayRenderSnapshotCache, PlayfieldProjection, build_render_snapshot,
    };
    let now = TimeUs(980_000);
    for session_mode in [SessionMode::Normal, SessionMode::AutoplayBattle] {
        let session = native_opponent_session(KeyMode::K14, Lane::Key14, session_mode);
        let cache = PlayRenderSnapshotCache::from_chart(&session.chart);
        let mut snapshot = build_render_snapshot(&session, now, &[], None);
        assert_eq!(snapshot.visible_notes[Lane::Key14.index()].len(), 1);
        let [projection, ..] = PlayfieldProjection::pool(&session, &cache);
        projection.project(&mut snapshot, now, &mut Default::default());
        assert_eq!(snapshot.visible_notes[Lane::Key14.index()].len(), 1, "{session_mode:?}");
        assert!(snapshot.visible_notes[Lane::Key1.index()].is_empty());
    }
}

#[test]
fn g_battle_keeps_primary_input_offset_auto_adjust_enabled() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.judge.visual_offset_auto_adjust = true;
    let mut battle_chart = chart();
    battle_chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K7);
    let opponent_chart = Arc::new(battle_chart.clone());
    expand_opponent_for_test(&mut battle_chart);
    let session = build_game_session(
        Arc::new(battle_chart),
        &profile,
        PlaySessionOptions {
            session_mode: SessionMode::GBattle,
            battle_opponent: Some(auto_opponent()),
            opponent_chart: Some(opponent_chart),
            ..PlaySessionOptions::default()
        },
    );

    assert!(session.input_offset_auto_adjust.is_some());
    assert!(session.replay_lane_mask.is_none());
    assert!(session.opponent.independent.is_some());
    let opponent = session.opponent.independent.as_ref().unwrap();
    assert!(opponent.replay_player.is_none());
    assert!(opponent.autoplay.is_some());
    assert!(opponent.display_uses_primary_arrangement);
    assert!(opponent.publish_display_judgements);
    assert_eq!(session.key_modes().rule().raw(), KeyMode::K7);
}

#[test]
fn g_battle_ghost_restarts_on_the_new_layout_and_rejects_wrong_note_counts() {
    use crate::screens::play_start::{
        BattleTarget, BattleTargetPlayback, PlayStartOptions, SeedScheme,
        play_session_options_from_start,
    };
    use bmz_core::judge::Judge;
    let target = BattleTarget {
        provider: "local".into(),
        score_id: String::new(),
        player_id: String::new(),
        player_name: "MYBEST".into(),
        rank: 0,
        ex_score: 1,
        gauge: Some(GaugeType::Hard),
        playback: BattleTargetPlayback::Seed {
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOption::Off,
            packed_seed: None,
            seed_scheme: SeedScheme::Unknown,
        }
        .with_ghost(vec![Judge::Great], 1)
        .unwrap(),
    };
    let profile = ProfileConfig::new_default("default", "Default", 1);
    for (lane, displayed) in [(Lane::Key1, Lane::Key8), (Lane::Key7, Lane::Key14)] {
        let mut options = play_session_options_from_start(
            &Default::default(),
            PlayStartOptions {
                session_mode: SessionMode::GBattle,
                battle_target: Some(target.clone()),
                ..Default::default()
            },
        );
        let mut opponent = chart();
        opponent.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K7);
        opponent.lane_notes[Lane::Key1.index()].push(note(1, Lane::Key1, 1_000_000));
        options.opponent_chart = Some(Arc::new(opponent));
        let mut primary = chart();
        primary.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K7);
        primary.lane_notes[lane.index()].push(note(1, lane, 1_000_000));
        expand_opponent_for_test(&mut primary);
        assert_eq!(primary.lane_notes[displayed.index()].len(), 1);
        let primary = Arc::new(primary);
        let mut session = build_game_session(primary.clone(), &profile, options.clone());
        session.audio_clock.pause_at(TimeUs(1_000_000));
        bmz_gameplay::session::advance_session_frame(
            &mut session,
            &mut bmz_audio::queue::ScheduledSoundQueue::new(),
        );
        let rival = session.opponent.independent.as_ref().unwrap();
        assert!(rival.autoplay.is_none() && rival.ghost.is_some());
        assert_eq!(rival.score.ex_score(), 1);
        assert_eq!(session.score.past_notes, 0);
        assert_eq!(session.recent_judgements.last().unwrap().lane, displayed);
        // A native DP chart has no display-only lanes for opponent judgements.
        let mut native = (*primary).clone();
        native.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K14);
        native.metadata.source_note_counts = None;
        let dp = build_game_session(Arc::new(native), &profile, options.clone());
        assert_eq!(dp.key_modes().rule().raw(), KeyMode::K14);
        assert!(!dp.display_only_lane_mask.iter().any(|&masked| masked));
        let rival = dp.opponent.independent.unwrap();
        assert!(rival.ghost.is_some() && !rival.publish_display_judgements);
        options.battle_opponent.as_mut().unwrap().ghost =
            Some(Arc::from([Judge::Great, Judge::Poor]));
        let fallback = build_game_session(primary, &profile, options);
        let rival = fallback.opponent.independent.unwrap();
        assert!(rival.autoplay.is_some() && rival.ghost.is_none());
    }
}

#[test]
fn battle_target_uses_battle_presentation_while_preserving_session_mode() {
    for (mode, index) in [(SessionMode::Normal, 0), (SessionMode::GBattle, 4)] {
        assert_battle_target_session_mode(mode, index);
    }
}

fn assert_battle_target_session_mode(mode: SessionMode, index: u8) {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut primary = chart();
    primary.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K7);
    primary.lane_notes[Lane::Key1.index()].push(note(1, Lane::Key1, 1_000_000));
    expand_opponent_for_test(&mut primary);
    // The cloned opponent note is presentation-only, so the chart semantic
    // total remains owned by the one primary note.
    primary.total_notes = 1;
    let mut opponent = chart();
    opponent.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K7);
    let session = build_game_session(
        Arc::new(primary),
        &profile,
        PlaySessionOptions {
            session_mode: mode,
            battle_opponent: Some(BattleOpponentOptions {
                replay_player: Some(ReplayPlayer::default()),
                ..auto_opponent()
            }),
            opponent_chart: Some(Arc::new(opponent)),
            ..PlaySessionOptions::default()
        },
    );

    assert_eq!(session.session_mode_index, index);
    assert_eq!(session.key_modes().rule().raw(), KeyMode::K7);
    assert!(session.display_only_lane_mask[Lane::Key8.index()]);
    assert!(session.opponent.independent.is_some());
    assert_eq!(session.scored_total_notes, 1);
    assert_eq!(
        session.opponent.independent.as_ref().unwrap().publish_display_judgements,
        mode == SessionMode::GBattle
    );
}

#[test]
fn seven_to_nine_7k_rule_uses_7k_judgement_and_projects_7k_replay() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.show_replay_inputs = true;
    let mut converted = chart();
    converted.lane_notes[Lane::Scratch.index()].push(note(1, Lane::Scratch, 1_000_000));
    converted.total_notes = 1;
    assert!(apply_seven_to_nine(
        &mut converted,
        SevenToNinePattern::Sc9Key1To7,
        Default::default(),
        125
    ));
    let replay = bmz_core::replay::ReplayEvent {
        applied_after: None,
        lane: Lane::Scratch,
        kind: InputKind::Press,
        // At NORMAL rank, 22 ms is inside 7K scratch PGREAT (22.5 ms) and outside 9K PGREAT (20 ms).
        time: TimeUs(1_022_000),
        device_kind: bmz_core::input::InputDeviceKind::Keyboard,
        scratch_direction: None,
    };
    let mut session = build_game_session(
        Arc::new(converted),
        &profile,
        PlaySessionOptions {
            key_mode_conversion: KeyModeConversionConfig::SevenToNine,
            seven_to_nine_pattern: SevenToNinePattern::Sc9Key1To7,
            seven_to_nine_rule_mode: SevenToNineRuleMode::Keys7,
            replay_player: Some(ReplayPlayer::new(vec![replay])),
            ..PlaySessionOptions::default()
        },
    );

    assert_eq!(session.key_modes().input().raw(), KeyMode::K9);
    assert_eq!(session.key_modes().rule().raw(), KeyMode::K7);
    assert!(session.replay_lane_projection.is_some());
    let presses = session.replay_player.as_ref().unwrap().display_presses.as_deref().unwrap();
    assert_eq!(presses.len(), 1);
    assert_eq!(presses[0].lane, Lane::Key9);
    assert!(matches!(presses[0].judgement, Some((bmz_core::judge::Judge::PGreat, _))));
    let judgements = bmz_gameplay::session::process_replay_inputs(&mut session, TimeUs(1_022_000));
    assert_eq!(judgements.len(), 1);
    assert_eq!(judgements[0].lane, Lane::Key9);
    assert_eq!(judgements[0].judge, bmz_core::judge::Judge::PGreat);
}

#[test]
fn requested_conversion_does_not_reinterpret_native_nine_key_charts() {
    let profile = ProfileConfig::new_default("test", "Test", 1);
    let mut native = chart();
    native.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K9);
    let session = build_game_session(
        Arc::new(native),
        &profile,
        PlaySessionOptions {
            key_mode_conversion: KeyModeConversionConfig::SevenToNine,
            seven_to_nine_rule_mode: SevenToNineRuleMode::Keys7,
            ..Default::default()
        },
    );
    assert_eq!(session.key_modes().rule().raw(), KeyMode::K9);
    assert!(session.replay_lane_projection.is_none());
    assert_eq!(
        session.base_judge_windows,
        bmz_gameplay::judge::window::judge_windows_for_keymode_and_rule_mode(
            RuleKeyMode::K9,
            session.rule_mode
        )
    );
}

#[test]
fn session_uses_source_mode_presentation_settings_for_battle_layout() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.normalize_play_mode_configs();
    profile.lane.hispeed = 2.75;
    profile.lane.target_green_number = 285;
    profile.judge.visual_offset_us = 6_000;
    profile.sync_active_play_mode();
    profile.activate_play_mode(InputKeyMode::K14);
    profile.lane.hispeed = 4.5;
    profile.lane.target_green_number = 220;
    profile.judge.visual_offset_us = -12_000;
    profile.sync_active_play_mode();

    let mut battle_chart = chart();
    expand_opponent_for_test(&mut battle_chart);
    let session =
        build_game_session(Arc::new(battle_chart), &profile, PlaySessionOptions::default());

    assert_eq!(session.key_modes().input().raw(), KeyMode::K7);
    assert_eq!(session.hispeed, 2.75);
    assert_eq!(session.target_green_number, 285);
    assert_eq!(session.offsets.visual_offset_us, 6_000);
}

#[test]
fn autoplay_battle_keeps_genuine_double_chart_lanes_scored() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut double_chart = chart();
    double_chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K10);
    double_chart.lane_notes[Lane::Key1.index()].push(note(1, Lane::Key1, 1_000_000));
    double_chart.lane_notes[Lane::Key8.index()].push(note(2, Lane::Key8, 1_000_000));
    double_chart.total_notes = 2;

    let session = build_game_session(
        Arc::new(double_chart),
        &profile,
        PlaySessionOptions {
            session_mode: SessionMode::AutoplayBattle,
            ..PlaySessionOptions::default()
        },
    );

    assert_eq!(session.key_modes().rule().raw(), KeyMode::K10);
    assert_eq!(session.scored_total_notes, 2);
    assert!(!session.display_only_lane_mask[Lane::Key8.index()]);
    assert!(session.opponent.score.is_none());
    assert!(session.autoplay.is_some());
}

#[test]
fn autoplay_battle_marks_only_expanded_single_play_lanes_as_display_only() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut expanded_chart = chart();
    expanded_chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K5);
    expanded_chart.lane_notes[Lane::Key1.index()].push(note(1, Lane::Key1, 1_000_000));
    expanded_chart.total_notes = 1;
    expand_opponent_for_test(&mut expanded_chart);

    let session = build_game_session(
        Arc::new(expanded_chart),
        &profile,
        PlaySessionOptions {
            session_mode: SessionMode::AutoplayBattle,
            ..PlaySessionOptions::default()
        },
    );

    assert_eq!(session.key_modes().rule().raw(), KeyMode::K5);
    assert_eq!(session.scored_total_notes, 1);
    assert!(session.display_only_lane_mask[Lane::Key8.index()]);
    assert!(session.opponent.score.is_some());
}

#[test]
fn g_battle_off_autoplays_only_the_expanded_opponent_lanes() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut expanded_chart = chart();
    expand_opponent_for_test(&mut expanded_chart);
    let session = build_game_session(
        Arc::new(expanded_chart),
        &profile,
        PlaySessionOptions { session_mode: SessionMode::GBattle, ..PlaySessionOptions::default() },
    );

    let autoplay = session.autoplay.as_ref().expect("BATTLE OFF opponent autoplay");
    assert!(!autoplay.is_lane_enabled(Lane::Scratch));
    assert!(!autoplay.is_lane_enabled(Lane::Key1));
    assert!(autoplay.is_lane_enabled(Lane::Scratch2));
    assert!(autoplay.is_lane_enabled(Lane::Key8));
    assert!(autoplay.is_lane_enabled(Lane::Key14));
}

#[test]
fn build_game_session_uses_release_bounce_settings_from_profile() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.input.keyboard_release_bounce_ms = 50;
    profile.input.controller_release_bounce_ms = 100;

    let session = build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());

    assert_eq!(
        session.input_system.bounce_filter.config(),
        bmz_gameplay::input::bounce::InputBounceConfig {
            keyboard_threshold_us: 50_000,
            controller_threshold_us: 100_000,
        }
    );
}

#[test]
fn build_game_session_applies_judge_algorithm_from_profile() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.judge.judge_algorithm = JudgeAlgorithmConfig::Duration;

    let duration = build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    assert_eq!(duration.judge.core.algorithm, JudgeAlgorithm::Duration);
}

#[test]
fn placeholder_session_visuals_use_visual_offset_for_skin_judge_timing() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.judge.input_offset_us = 3_000;
    profile.judge.visual_offset_us = 4_000;
    profile.judge.visual_offset_auto_adjust = true;
    let options = PlaySessionOptions::default();
    let mut snapshot = bmz_render::snapshot::RenderSnapshot::default();

    apply_placeholder_session_visuals(
        &mut snapshot,
        &profile,
        PlayKeyModes::from_import(KeyMode::K7),
        &options,
    );

    assert_eq!(snapshot.judge_timing_offset_ms, 4);
    assert!(snapshot.judge_timing_auto_adjust);
}

#[test]
fn placeholder_session_visuals_preserve_preloaded_meta_images() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let options = PlaySessionOptions::default();
    let stagefile_size = bmz_render::skin::SkinImageSize { width: 320.0, height: 240.0 };
    let mut snapshot = bmz_render::snapshot::RenderSnapshot {
        stagefile_background: true,
        stagefile_image_size: Some(stagefile_size),
        backbmp_background: true,
        ..Default::default()
    };

    apply_placeholder_session_visuals(
        &mut snapshot,
        &profile,
        PlayKeyModes::from_import(KeyMode::K7),
        &options,
    );

    assert!(snapshot.stagefile_background);
    assert_eq!(snapshot.stagefile_image_size, Some(stagefile_size));
    assert!(snapshot.backbmp_background);
}

#[test]
fn placeholder_session_visuals_initialize_floating_hispeed_for_ready_display() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.lane.floating_policy = FloatingPolicyConfig::Locked;
    profile.lane.target_green_number = 300;
    // Stale value from a different BPM should not leak into READY display.
    profile.lane.hispeed = 4.0;
    let options =
        PlaySessionOptions { hs_fix: HsFixOption::StartBpm, ..PlaySessionOptions::default() };
    let mut snapshot =
        bmz_render::snapshot::RenderSnapshot { now_bpm: 240.0, ..Default::default() };

    apply_placeholder_session_visuals(
        &mut snapshot,
        &profile,
        PlayKeyModes::from_import(KeyMode::K7),
        &options,
    );

    assert!((snapshot.hispeed - 2.0).abs() < f32::EPSILON);
    assert_eq!(snapshot.hispeed_mode_index, 1);
    assert_eq!(snapshot.note_display_duration_ms, 500);
}

#[test]
fn placeholder_session_visuals_use_hsfix_to_select_hispeed_mode() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.lane.hispeed = 4.0;
    profile.lane.target_green_number = 300;
    let options = PlaySessionOptions::default();
    let mut snapshot =
        bmz_render::snapshot::RenderSnapshot { now_bpm: 240.0, ..Default::default() };

    apply_placeholder_session_visuals(
        &mut snapshot,
        &profile,
        PlayKeyModes::from_import(KeyMode::K7),
        &options,
    );

    assert_eq!(snapshot.hispeed, 4.0);
    assert_eq!(snapshot.hispeed_mode_index, 0);
}

#[test]
fn placeholder_session_visuals_apply_no_speed_constraint() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.lane.hispeed = 4.0;
    profile.lane.sudden = 400;
    profile.lane.lift = 200;
    profile.lane.hidden = 300;
    profile.play.lane_effect = LaneEffectConfig::HiddenSudden;
    let options = PlaySessionOptions {
        hs_fix: HsFixOption::MaxBpm,
        speed_constraint: bmz_core::course::CourseSpeedConstraint::NoSpeed,
        ..PlaySessionOptions::default()
    };
    let mut snapshot = bmz_render::snapshot::RenderSnapshot {
        now_bpm: 240.0,
        max_bpm: 480.0,
        ..Default::default()
    };

    apply_placeholder_session_visuals(
        &mut snapshot,
        &profile,
        PlayKeyModes::from_import(KeyMode::K7),
        &options,
    );

    assert_eq!(snapshot.hispeed, 1.0);
    assert_eq!(snapshot.hispeed_mode_index, 0);
    assert_eq!(snapshot.lane_cover, 0.0);
    assert_eq!(snapshot.lift, 0.0);
    assert_eq!(snapshot.hidden_cover, 0.0);
}

#[test]
fn placeholder_session_visuals_match_session_bga_modes() {
    for (mode, profile_autoplay, option_autoplay, replay, expected) in [
        (BgaModeConfig::On, false, false, false, true),
        (BgaModeConfig::Auto, false, false, false, false),
        (BgaModeConfig::Auto, false, true, false, true),
        (BgaModeConfig::Auto, false, false, true, true),
        // The stored auto_play setting does not make a start AUTOPLAY.
        (BgaModeConfig::Auto, true, false, false, false),
        (BgaModeConfig::Off, true, true, false, false),
    ] {
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.play.bga = mode;
        profile.play.auto_play = profile_autoplay;
        let options = PlaySessionOptions {
            autoplay: option_autoplay,
            replay_player: replay.then(ReplayPlayer::default),
            ..PlaySessionOptions::default()
        };
        let mut snapshot = bmz_render::snapshot::RenderSnapshot::default();

        apply_placeholder_session_visuals(
            &mut snapshot,
            &profile,
            PlayKeyModes::from_import(KeyMode::K7),
            &options,
        );
        let session = build_game_session(Arc::new(chart()), &profile, options);

        assert_eq!(snapshot.bga_enabled, expected, "mode={mode:?}");
        assert_eq!(snapshot.bga_enabled, session.bga_enabled, "mode={mode:?}");
    }
}

#[test]
fn placeholder_session_visuals_expose_score_save_and_play_modes() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    for (options, save, replay, practice) in [
        (PlaySessionOptions::default(), true, false, false),
        (
            PlaySessionOptions { autoplay: true, ..PlaySessionOptions::default() },
            false,
            false,
            false,
        ),
        (
            PlaySessionOptions {
                replay_player: Some(ReplayPlayer::default()),
                ..PlaySessionOptions::default()
            },
            false,
            true,
            false,
        ),
        (
            PlaySessionOptions {
                session_mode: SessionMode::Practice,
                ..PlaySessionOptions::default()
            },
            false,
            false,
            true,
        ),
        (
            PlaySessionOptions { score_save_disabled: true, ..PlaySessionOptions::default() },
            false,
            false,
            false,
        ),
        (
            PlaySessionOptions {
                assist_runtime: bmz_gameplay::session::AssistRuntime {
                    level: bmz_gameplay::session::AssistLevel::Assist,
                    ..Default::default()
                },
                ..PlaySessionOptions::default()
            },
            false,
            false,
            false,
        ),
    ] {
        let mut snapshot = bmz_render::snapshot::RenderSnapshot::default();
        apply_placeholder_session_visuals(
            &mut snapshot,
            &profile,
            PlayKeyModes::from_import(KeyMode::K7),
            &options,
        );
        assert_eq!(snapshot.score_save_enabled, save);
        assert_eq!(snapshot.replay_playback, replay);
        assert_eq!(snapshot.practice_mode, practice);
    }

    let mut battle_snapshot = bmz_render::snapshot::RenderSnapshot::default();
    apply_placeholder_session_visuals(
        &mut battle_snapshot,
        &profile,
        PlayKeyModes::try_new(SourceKeyMode::new(KeyMode::K7), KeyTransformation::OpponentBattle)
            .unwrap(),
        &PlaySessionOptions { session_mode: SessionMode::GBattle, ..PlaySessionOptions::default() },
    );
    assert!(!battle_snapshot.replay_playback);
    assert!(battle_snapshot.score_save_enabled);
}

#[test]
fn the_stored_autoplay_setting_does_not_change_a_normal_start() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.session_mode = Some(SessionMode::Autoplay);
    profile.play.auto_play = true;
    let options = PlaySessionOptions::default();
    let mut snapshot = bmz_render::snapshot::RenderSnapshot::default();

    apply_placeholder_session_visuals(
        &mut snapshot,
        &profile,
        PlayKeyModes::from_import(KeyMode::K7),
        &options,
    );
    let session = build_game_session(Arc::new(chart()), &profile, options);

    assert!(!snapshot.autoplay);
    assert!(snapshot.score_save_enabled);
    assert!(session.autoplay.is_none());
}

#[test]
fn practice_session_disables_autoplay() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.lane.constant_enabled = true;
    let options = PlaySessionOptions {
        session_mode: SessionMode::Practice,
        autoplay: true,
        ..PlaySessionOptions::default()
    };
    let mut snapshot = bmz_render::snapshot::RenderSnapshot::default();

    apply_placeholder_session_visuals(
        &mut snapshot,
        &profile,
        PlayKeyModes::from_import(KeyMode::K7),
        &options,
    );
    let session = build_game_session(Arc::new(chart()), &profile, options);

    assert!(snapshot.practice_mode);
    assert!(!snapshot.autoplay);
    assert!(!snapshot.score_save_enabled);
    assert!(session.autoplay.is_none());
    assert!(!session.constant_enabled);
}

#[test]
fn placeholder_session_visuals_match_session_bga_expand() {
    for (expand, expected) in
        [(BgaExpandConfig::Full, 0), (BgaExpandConfig::KeepAspect, 1), (BgaExpandConfig::Off, 8)]
    {
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        profile.play.bga_expand = expand;
        let options = PlaySessionOptions::default();
        let mut snapshot = bmz_render::snapshot::RenderSnapshot::default();

        apply_placeholder_session_visuals(
            &mut snapshot,
            &profile,
            PlayKeyModes::from_import(KeyMode::K7),
            &options,
        );
        let session = build_game_session(Arc::new(chart()), &profile, options);

        assert_eq!(snapshot.bga_stretch, expected, "expand={expand:?}");
        assert_eq!(snapshot.bga_stretch, session.bga_stretch, "expand={expand:?}");
    }
}

#[test]
fn build_game_session_picks_gauge_property_from_chart_keymode() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let mut chart_k5 = chart();
    chart_k5.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K5);
    let mut chart_k7 = chart();
    chart_k7.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K7);

    let session_k5 =
        build_game_session(Arc::new(chart_k5), &profile, PlaySessionOptions::default());
    let session_k7 =
        build_game_session(Arc::new(chart_k7), &profile, PlaySessionOptions::default());

    // FIVEKEYS CLASS: PG/GR=0.01, BAD=-0.5。SEVENKEYS CLASS: PG=0.15, BAD=-1.5。
    assert_eq!(class_gauge_values(&session_k5)[0], 0.01);
    assert_eq!(class_gauge_values(&session_k5)[3], -0.5);
    assert_eq!(class_gauge_values(&session_k7)[0], 0.15);
    assert_eq!(class_gauge_values(&session_k7)[3], -1.5);
}

#[test]
fn build_game_session_uses_gauge_property_override() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    // チャートは K7 だが、option で LR2 を強制する。
    let options =
        PlaySessionOptions { gauge_property: Some(GaugeProperty::Lr2), ..Default::default() };
    let session = build_game_session(Arc::new(chart()), &profile, options);

    // LR2 CLASS: BAD=-2.0、PG=0.10。
    assert_eq!(class_gauge_values(&session)[3], -2.0);
    assert_eq!(class_gauge_values(&session)[0], 0.10);
}

#[test]
fn lr2oraja_course_gauge_override_reaches_gas_and_carried_gauge() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Lr2Oraja;
    let lr2 = build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());
    assert_eq!(class_gauge_values(&lr2)[3], -2.0);

    let mut options =
        PlaySessionOptions { gauge_property: Some(GaugeProperty::SevenKeys), ..Default::default() };
    options.gauge_auto_shift = bmz_gameplay::gauge::GaugeAutoShiftMode::BestClear;
    let mut session = build_game_session(Arc::new(chart()), &profile, options);
    assert_eq!(class_gauge_values(&session), [0.15, 0.12, 0.06, -1.5, -3.0, -1.5]);
    session.gauge.set_initial_value(25.0);
    let carry = session.gauge.carry_values();
    session.gauge.set_initial_values(&carry);
    assert_eq!(session.gauge.carry_values(), carry);
}

#[test]
fn course_and_custom_rates_apply_after_rank_on_both_sides() {
    use bmz_chart::model::{JudgeRankKind, JudgeRankSpec};
    use bmz_core::course::CourseJudgeConstraint;

    let mut chart = chart();
    chart.metadata.judge_rank_spec = Some(JudgeRankSpec { value: 2, kind: JudgeRankKind::BmsRank });
    let chart = Arc::new(chart);
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    let mut options = PlaySessionOptions::default();
    options.assist.expand_judge = true;
    options.assist.key_pgreat_rate = 100;
    options.assist.key_great_rate = 100;
    options.assist.key_good_rate = 200;
    options.assist.scratch_pgreat_rate = 100;
    options.assist.scratch_great_rate = 100;
    options.assist.scratch_good_rate = 100;
    let session = build_game_session(chart.clone(), &profile, options.clone());
    assert_eq!(session.judge.core.windows.bands(true)[2], 165_000);
    assert_eq!(session.judge.core.windows.bands(false)[2], 210_000);

    profile.play.rule_mode = RuleMode::Lr2Oraja;
    for (constraint, expected) in [
        (CourseJudgeConstraint::NoGood, [18_000, 40_000, 40_000]),
        (CourseJudgeConstraint::NoGreat, [18_000, 18_000, 18_000]),
    ] {
        options.judge_constraint = constraint;
        let session = build_game_session(chart.clone(), &profile, options.clone());
        let set = session.judge.core.window_set;
        assert_eq!(set.note.bands(false), expected);
        assert_eq!(set.scratch.bands(true), expected);
        assert_eq!(set.long_note_end.bands(false), [100_000; 3]);
        assert_eq!(set.long_scratch_end.bands(true), [100_000; 3]);
    }
    profile.play.rule_mode = RuleMode::Dx;
    for rate in [50, 200] {
        options.assist.key_good_rate = rate;
        options.judge_constraint = CourseJudgeConstraint::Normal;
        let session = build_game_session(chart.clone(), &profile, options.clone());
        assert_eq!(session.judge.core.windows.bands(false), [16_666, 33_333, 116_666]);
        options.judge_constraint = CourseJudgeConstraint::NoGood;
        let session = build_game_session(chart.clone(), &profile, options.clone());
        assert_eq!(session.judge.core.windows.bands(false), [16_666, 33_333, 33_333]);
    }
}

#[test]
fn build_game_session_applies_lr2oraja_rule_mode() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Lr2Oraja;

    let session = build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());

    assert_eq!(session.rule_mode, RuleMode::Lr2Oraja);
    assert_eq!(session.base_judge_window.pgreat_us, 21_000);
    assert_eq!(session.base_judge_window.empty_poor_slow_us, 0);
    let hard = session
        .gauge
        .gauges
        .iter()
        .find(|g| g.definition.gauge_type == GaugeType::Hard)
        .expect("Hard gauge present");
    assert_eq!(hard.definition.guts, &[(32.0, 0.6)]);
    assert_eq!(hard.definition.death, 2.0);
}

#[test]
fn build_game_session_applies_dx_rule_mode() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = RuleMode::Dx;

    let session = build_game_session(Arc::new(chart()), &profile, PlaySessionOptions::default());

    assert_eq!(session.rule_mode, RuleMode::Dx);
    assert_eq!(session.base_judge_window.pgreat_us, 16_666);
    assert_eq!(session.judge.core.windows.pgreat_us, 16_666);
    let hard = session
        .gauge
        .gauges
        .iter()
        .find(|g| g.definition.gauge_type == GaugeType::Hard)
        .expect("Hard gauge present");
    assert_eq!(hard.definition.values, [0.16, 0.16, 0.0, -4.5, -9.0, -4.5]);
}
