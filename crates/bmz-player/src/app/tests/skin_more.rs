use super::*;
use bmz_core::key_mode::SourceKeyMode;

#[test]
fn local_battle_profiles_use_independent_lamp_ex_and_miss_records() {
    use crate::storage::score_db::{ScoreDatabase, fixture_score_record};
    let dir = tempfile::tempdir().unwrap();
    let records = [("one", 1800, ClearType::Hard, 5), ("two", 1610, ClearType::ExHard, 9)];
    let bests = records.map(|(name, ex, lamp, misses)| {
        let mut db = ScoreDatabase::open(&dir.path().join(name)).unwrap();
        crate::storage::migration::run_score_migrations(db.conn_mut()).unwrap();
        for (score, clear, bp) in
            [(ex, ClearType::Easy, 30), (ex - 50, lamp, 25), (ex - 100, ClearType::Normal, misses)]
        {
            let mut play = fixture_score_record(score, clear);
            play.total_notes = 1000;
            play.score.judges.fast_bad = bp;
            play.played_at += i64::from(ex - score);
            db.insert_score(&play).unwrap();
        }
        let play = fixture_score_record(ex, lamp);
        let key = ScoreKey::new(play.chart_sha256, play.ln_policy);
        crate::app::local_battle::battle_best(&db, key).unwrap()
    });
    for (best, (_, ex, lamp, misses)) in bests.into_iter().zip(records) {
        assert_eq!(best.clear, Some(lamp));
        assert_eq!(best.ex_score, Some(ex));
        assert_eq!(best.bp, Some(misses));
    }
}

#[test]
fn local_battle_result_load_agrees_with_draw_and_ignores_solo_targets() {
    use bmz_render::snapshot::{LocalBattleSnapshot, OpponentRenderSnapshot};
    for (other_ex, other_notes, aborted, flags) in [
        (3, 4, false, [true, false, false]),
        (5, 4, false, [false, true, false]),
        (4, 4, false, [false, false, true]),
        (2, 3, false, [false; 3]),
        (3, 4, true, [false; 3]),
    ] {
        let mut summary = debug_boot_result_summary();
        summary.ex_score = 4;
        summary.total_notes = 4;
        summary.target_ex_score = Some(1);
        let mut opponent = OpponentRenderSnapshot::for_local_player(LocalBattleSnapshot {
            primary_failed: true,
            aborted,
            ..Default::default()
        });
        opponent.ex_score = other_ex;
        opponent.total_notes = other_notes;
        summary.battle_opponent = Some(opponent);
        use crate::screens::result_model::BattleBest;
        assert!(summary.apply_battle_scores([
            BattleBest { ex_score: Some(6), bp: Some(1), clear: Some(ClearType::Easy) },
            BattleBest { ex_score: Some(0), bp: Some(4), clear: Some(ClearType::Failed) },
        ]));
        assert_eq!(summary.previous_best_bp, Some(1));
        assert_eq!(summary.previous_best_clear_type, Some(ClearType::Easy));
        let p2 = summary.battle_opponent.as_ref().unwrap().local.as_ref().unwrap();
        assert_eq!(p2.best_clear, Some(ClearType::Failed));
        assert_eq!(p2.best_bp, Some(4));
        assert_eq!(summary.previous_best_ex_score, Some(6));
        assert_eq!(summary.target_ex_score, Some(other_ex));
        let mut state = bmz_skin::LuaLoadRuntimeState::default();
        apply_result_summary_lua_load_state(&mut state, &summary, "", "", "");
        assert_eq!(state.number_values[&20741], 0);
        assert_eq!(state.number_values[&121], other_ex as i32);
        assert_eq!(state.number_values[&20743], 4);
        assert_eq!(state.number_values[&20747], other_ex as i32 - 4);
        assert_eq!(state.number_values[&152], -2);
        assert!(state.option_values[&20705]);
        assert_eq!(state.option_values[&20729], aborted);
        for base in [352, 20707] {
            assert_eq!([0, 1, 2].map(|i| state.option_values[&(base + i)]), flags);
        }
    }
}

#[test]
fn local_battle_lua_load_uses_the_registered_gauge_and_keeps_select_target_separate() {
    use crate::config::profile_config::{GaugeAutoShiftConfig, GaugeTypeConfig};
    use bmz_core::key_mode::{KeyTransformation, PlayKeyModes};
    let profile = ProfileConfig::new_default("host", "Host", 0);
    let mut player = crate::local_battle::Player2Options::from_profile(&profile, true);
    player.gauge = GaugeTypeConfig::Hard;
    player.shift_mut(SourceKeyMode::K7).unwrap().gauge_auto_shift =
        GaugeAutoShiftConfig::HardToGroove;
    player.shift_mut(SourceKeyMode::K5).unwrap().gauge_auto_shift = GaugeAutoShiftConfig::Off;
    player.mode5.hispeed = 2.25;
    player.mode7.hispeed = 3.25;
    let modes = PlayKeyModes::try_new(
        SourceKeyMode::K5,
        KeyTransformation::LocalBattle { auto_scratch: false },
    )
    .unwrap();
    let second = player.snapshot_for_source(SourceKeyMode::K7, modes.input(), false);
    let mut select = bmz_skin::LuaLoadRuntimeState::default();
    apply_local_battle_lua_load_state(&mut select, SkinKind::Select, Some(&second), "OFF");
    assert_eq!(select.event_index_values[&41], 0);
    assert_eq!(select.event_index_values[&20710], 3);
    let start = PlayStartOptions {
        session_mode: SessionMode::LocalBattle,
        local_battle: Some(Box::new(player)),
        ..Default::default()
    };
    let play = lua_runtime_state_for_play(
        &start,
        None,
        "Host",
        SourceKeyMode::K7,
        bmz_render::snapshot::SkinAttemptState::resolved(modes),
    );
    assert_eq!(play.event_index_values[&41], 3);
    assert_eq!(play.event_index_values[&20711], 2);
    assert_eq!(play.number_values[&11], 225);
    assert_eq!(select.number_values[&121], i32::MIN);
    assert_eq!(play.number_values[&121], 0);
    assert_eq!(play.text_values[&1], "GUEST");
    assert_eq!(play.text_values[&20743], "Host");
}

#[test]
fn local_battle_decide_and_reloaded_play_use_records_then_current_scores() {
    let player = bmz_render::snapshot::LocalBattleSnapshot {
        name: "Right".into(),
        bests: [Some(91), Some(95)],
        ..Default::default()
    };
    let mut state = bmz_skin::LuaLoadRuntimeState::default();
    state.text_values.insert(2, "Left".into());
    apply_local_battle_lua_load_state(&mut state, SkinKind::Decide, Some(&player), "OFF");
    assert_eq!(state.number_values[&121], 95);
    assert_eq!(state.number_values[&20743], 91);
    assert_eq!(state.number_values[&20747], i32::MIN);
    apply_battle_score_refs(&mut state, &player, Some([60, 41]));
    assert_eq!(state.text_values[&1], "Right");
    assert_eq!(state.text_values[&20743], "Left");
    assert_eq!(state.number_values[&121], 41);
    assert_eq!(state.number_values[&20743], 60);
    assert_eq!(state.number_values[&20747], -19);
}

#[test]
fn local_battle_play_and_result_load_select_the_played_scratch_options_on_each_side() {
    use bmz_render::snapshot::{LocalBattleSnapshot, OpponentRenderSnapshot};
    for primary in [true, false] {
        let mut summary = debug_boot_result_summary();
        summary.battle_opponent =
            Some(OpponentRenderSnapshot::for_local_player(LocalBattleSnapshot {
                primary_auto_scratch: primary,
                auto_scratch: !primary,
                ..Default::default()
            }));
        let mut state = bmz_skin::LuaLoadRuntimeState::default();
        apply_result_summary_lua_load_state(&mut state, &summary, "", "", "");
        let mut profile = ProfileConfig::new_default("host", "Host", 0);
        profile.play.assist.auto_scratch = !primary;
        assert_eq!(scene_state::result_snapshot(&summary, &profile).auto_scratch, primary);
        let mut player = crate::local_battle::Player2Options::from_profile(&profile, true);
        player.auto_scratch = !primary;
        player.mode7.hispeed = 3.25;
        player.mode7.sudden = 250;
        player.mode7.lane_effect = crate::config::profile_config::LaneEffectConfig::Sudden;
        let p2 = player.snapshot(bmz_core::key_mode::InputKeyMode::K7, primary);
        let mut start = PlayStartOptions {
            session_mode: SessionMode::LocalBattle,
            local_battle: Some(Box::new(player)),
            ..Default::default()
        };
        start.assist.auto_scratch = primary;
        let play =
            lua_runtime_state_for_play(&start, None, "Host", SourceKeyMode::K7, Default::default());
        assert_eq!(play.number_values[&11], 325);
        assert_eq!(play.number_values[&15], 250);
        assert_eq!(play.number_values[&317], p2.duration_ms);
        assert_eq!(play.event_index_values[&41], p2.gauge_type);
        assert_eq!(play.event_index_values[&51], 2);
        for state in [state, play] {
            assert_eq!(
                [54, 55, 56, 57].map(|id| state.option_values[&id]),
                [!primary, primary, primary, !primary]
            );
            assert_eq!(state.number_values[&20713], i32::from(!primary));
            assert_eq!([20730, 20731].map(|id| state.option_values[&id]), [primary, !primary]);
        }
    }
}

#[test]
fn play_and_result_lua_load_preserve_a_lone_subtitle_and_subartist() {
    let facts = crate::screens::play_snapshot::PlaySkinChartFacts {
        subtitle: "Sub".to_string(),
        subartist: "GuestArtist".to_string(),
        ..Default::default()
    };
    let mut play = bmz_skin::LuaLoadRuntimeState::default();
    apply_play_chart_facts_lua_load_state(&mut play, &facts);

    let mut summary = debug_boot_result_summary();
    summary.title.clear();
    summary.subtitle.clone_from(&facts.subtitle);
    summary.artist.clear();
    summary.subartist.clone_from(&facts.subartist);
    let mut result = bmz_skin::LuaLoadRuntimeState::default();
    apply_result_summary_lua_load_state(&mut result, &summary, "", "", "");

    for state in [play, result] {
        assert_eq!(state.text_values[&10], "");
        assert_eq!(state.text_values[&11], "Sub");
        assert_eq!(state.text_values[&12], "Sub");
        assert_eq!(state.text_values[&14], "");
        assert_eq!(state.text_values[&15], "GuestArtist");
        assert_eq!(state.text_values[&16], "GuestArtist");
    }
}

#[test]
fn play_and_result_lua_load_use_the_rounded_freq_rate_for_song_metadata() {
    let facts = crate::screens::play_snapshot::PlaySkinChartFacts {
        title: "曲名".into(),
        subtitle: "Sub".into(),
        main_bpm: 120.0,
        min_bpm: 80.0,
        max_bpm: 1000.0,
        ..Default::default()
    };
    let mut summary = debug_boot_result_summary();
    summary.graph = Default::default();
    summary.title.clone_from(&facts.title);
    summary.subtitle.clone_from(&facts.subtitle);
    summary.min_bpm = facts.min_bpm;
    summary.max_bpm = facts.max_bpm;
    summary.initial_bpm = facts.main_bpm;
    summary.main_bpm = facts.main_bpm;
    let mut play = bmz_skin::LuaLoadRuntimeState { freq_semitones: 3, ..Default::default() };
    let mut result = play.clone();
    apply_play_chart_facts_lua_load_state(&mut play, &facts);
    apply_result_summary_lua_load_state(&mut result, &summary, "", "", "");
    for state in [play, result] {
        assert_eq!(state.text_values[&10], "[1.19x] 曲名");
        assert_eq!(state.text_values[&12], "[1.19x] 曲名 Sub");
        assert_eq!([90, 91, 92, 160].map(|id| state.number_values[&id]), [1190, 95, 142, 142]);
    }
}

#[test]
fn chart_hashes_are_available_during_lua_load_and_cleared_without_a_chart() {
    let root = std::env::temp_dir().join(format!(
        "bmz-chart-hashes-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("skin.luaskin");
    std::fs::write(
        &path,
        r#"
        local s = require('main_state')
        return {type=0, text={
            {id='md5', constantText=s.text(1030)},
            {id='sha256', constantText=s.text('songhashsha256')}
        }}
    "#,
    )
    .unwrap();
    let mut state = bmz_skin::LuaLoadRuntimeState::default();
    for byte in [Some(0xab), Some(0x12), None] {
        apply_chart_hashes_lua_load_state(&mut state, byte.map(|b| [b; 16]), byte.map(|b| [b; 32]));
        let loaded = bmz_skin::load_lua_skin_with_runtime_state(
            &path,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &state,
        )
        .unwrap();
        assert_eq!(
            loaded.document.text[0].constant_text,
            byte.map(|b| format!("{b:02x}").repeat(16)).unwrap_or_default()
        );
        assert_eq!(
            loaded.document.text[1].constant_text,
            byte.map(|b| format!("{b:02x}").repeat(32)).unwrap_or_default()
        );
        assert_eq!(loaded.dependencies.text_values.get(&1030), state.text_values.get(&1030));
        assert_eq!(loaded.dependencies.text_values.get(&1031), state.text_values.get(&1031));
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn play_chart_length_is_available_during_lua_load_and_changes_for_the_next_chart() {
    let root = std::env::temp_dir().join(format!(
        "bmz-play-chart-length-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("play.luaskin");
    std::fs::write(
        &path,
        r#"
        local s = require('main_state')
        return {type=0, text={{id='length', constantText=
            s.number('chartlength_minute') .. ':' .. s.number('chartlength_second')}}}
    "#,
    )
    .unwrap();
    let mut state = bmz_skin::LuaLoadRuntimeState::default();
    for (length_ms, expected) in [
        (Some(59_999), "0:59"),
        (Some(183_456), "3:3"),
        (Some(60_000), "1:0"),
        (Some(3_600_000), "0:0"),
        (Some(0), "0:0"),
        (Some(-1), "0:0"),
        (None, "-2147483648:-2147483648"),
    ] {
        apply_chart_length_lua_load_state(&mut state, length_ms);
        let loaded = bmz_skin::load_lua_skin_with_runtime_state(
            &path,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &state,
        )
        .unwrap();
        assert_eq!(loaded.document.text[0].constant_text, expected);
        assert_eq!(loaded.dependencies.number_values.get(&1163), state.number_values.get(&1163));
        assert_eq!(loaded.dependencies.number_values.get(&1164), state.number_values.get(&1164));
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn play_lua_skin_load_reads_the_adopted_target_name_and_setting() {
    use crate::select_options::{ResolvedTarget, TargetOption};

    let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir()
        .join(format!("bmz-player-play-lua-target-{}-{unique}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("play.luaskin");
    std::fs::write(
        &path,
        r#"
            local main_state = require("main_state")
            return {
                type = 0,
                text = {
                    { id = "rival", constantText = main_state.text(1) },
                    { id = "target", constantText = main_state.text(3) }
                }
            }
        "#,
    )
    .unwrap();

    let cases = [
        (TargetOption::RivalIndex(1), Some("Rival One"), "Rival One"),
        (TargetOption::RivalIndex(1), Some("ライバル_1"), "ライバル_1"),
        (TargetOption::RivalIndex(1), Some("AAA"), "AAA"),
        (TargetOption::RivalIndex(1), Some("NONE"), "NONE"),
        (TargetOption::RivalIndex(1), Some("IR_TOP"), "IR_TOP"),
        (TargetOption::RankAaa, Some(""), "TARGET"),
        (TargetOption::RankAaa, None, "RANK AAA"),
        (TargetOption::RankNext, None, "NEXT RANK"),
        (TargetOption::IrTop, None, "NO DATA"),
        (TargetOption::RivalTop, None, "NO RIVAL"),
        (TargetOption::None, None, ""),
    ];
    for runtime_mode in [bmz_skin::LuaSkinRuntimeMode::Auto, bmz_skin::LuaSkinRuntimeMode::Compat] {
        for (target, name, expected) in cases {
            let options = PlayStartOptions {
                target,
                resolved_target: name.map(|name| ResolvedTarget::new(name, 100)),
                ..PlayStartOptions::default()
            };
            let mut runtime_state = lua_runtime_state_for_play(
                &options,
                None,
                "Player",
                SourceKeyMode::K7,
                bmz_render::snapshot::SkinAttemptState::resolved(
                    bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
                ),
            );
            runtime_state.runtime_mode = runtime_mode;
            let loaded = bmz_skin::load_lua_skin_with_runtime_state(
                &path,
                &BTreeMap::new(),
                &BTreeMap::new(),
                &runtime_state,
            )
            .unwrap();
            for (index, ref_id) in [(0, 1), (1, 3)] {
                let setting = bmz_render::skin::target_setting_name(&target.as_string());
                let expected = if ref_id == 3 { setting.as_str() } else { expected };
                assert_eq!(
                    loaded.document.text[index].constant_text, expected,
                    "mode={runtime_mode:?}, target={target:?}, name={name:?}, ref={ref_id}"
                );
                assert_eq!(
                    loaded.dependencies.text_values.get(&ref_id).map(String::as_str),
                    Some(expected),
                    "load dependency: mode={runtime_mode:?}, ref={ref_id}"
                );
            }
        }
    }

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn decide_lua_load_can_name_next_rank_before_the_score_is_calculated() {
    let snapshot = RenderSnapshot {
        effective_target_name: ResolvedTarget::prepared_chart_name(None, TargetOption::RankNext),
        ..Default::default()
    };
    assert_eq!(snapshot.target_ex_score, None);
    let mut state = bmz_skin::LuaLoadRuntimeState::default();
    apply_decide_chart_lua_load_state(&mut state, &snapshot);
    assert_eq!(state.text_values[&1], "NEXT RANK");
}

#[test]
fn lr2_play_best_clear_load_options_select_one_lamp_class() {
    for (clear, expected) in [
        (None, 100),
        (Some(ClearType::Failed), 101),
        (Some(ClearType::AssistEasy), 102),
        (Some(ClearType::Normal), 103),
        (Some(ClearType::ExHard), 104),
        (Some(ClearType::FullCombo), 105),
        (Some(ClearType::Max), 105),
    ] {
        let mut state = bmz_skin::LuaLoadRuntimeState::default();
        apply_lr2_best_clear_load_options(&mut state, clear);
        for option in 100..=105 {
            assert_eq!(state.option_values[&option], option == expected);
        }
    }
}

#[test]
fn play_lua_runtime_state_exposes_play_mode_and_score_save_options() {
    let normal = lua_runtime_state_for_play(
        &PlayStartOptions::default(),
        None,
        "Player",
        SourceKeyMode::K7,
        bmz_render::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        ),
    );
    assert_eq!(normal.text_values.get(&2).map(String::as_str), Some("Player"));
    assert_eq!(normal.option_values.get(&61), Some(&true));
    assert_eq!(normal.option_values.get(&82), Some(&true));
    assert_eq!(normal.option_values.get(&84), Some(&false));
    assert_eq!(normal.number_values.get(&SKIN_REF_BMZ_KEY_MODE), Some(&7));
    assert_eq!(normal.number_values.get(&SKIN_REF_BMZ_ACTIVE_LANE_COUNT), Some(&8));
    assert_eq!(normal.option_values.get(&(SKIN_OPTION_BMZ_KEY_MODE_BASE + 3)), Some(&true));
    assert_eq!(normal.option_values.get(&SKIN_OPTION_BMZ_SINGLE_PLAY), Some(&true));
    assert_eq!(normal.number_values.get(&150), Some(&0));
    assert_eq!(normal.number_values.get(&170), Some(&0));
    assert_eq!(
        normal.option_values.get(&bmz_render::skin::SKIN_OPTION_BMZ_FIRST_PLAY),
        Some(&true)
    );

    let source_ln_bits = bmz_render::snapshot::SKIN_SOURCE_LN_UNDEFINED_BIT
        | bmz_render::snapshot::SKIN_SOURCE_LN_DEFINED_HCN_BIT;
    let attempt = bmz_render::snapshot::SkinAttemptState {
        best_score_options: Some(bmz_render::snapshot::SkinBestScoreOptions {
            arrange_1p: 2,
            arrange_2p: 11,
            double_option: 1,
        }),
        keys: bmz_render::snapshot::SkinKeyState::Resolved(bmz_render::snapshot::SkinPlayKeys {
            seven_to_nine_type: 2,
            ..bmz_render::snapshot::SkinPlayKeys::new(
                bmz_core::key_mode::PlayKeyModes::try_new(
                    bmz_core::key_mode::SourceKeyMode::new(KeyMode::K7),
                    bmz_core::key_mode::KeyTransformation::SevenToSix,
                )
                .unwrap(),
            )
        }),
        source_ln_profile_bits: Some(source_ln_bits),
        session_mode_index: Some(3),
        ln_mode_index: Some(2),
        has_bga: Some(false),
        has_random_sequence: Some(true),
        ..Default::default()
    };
    let extended = lua_runtime_state_for_play(
        &PlayStartOptions::default(),
        None,
        "Player",
        SourceKeyMode::K7,
        attempt,
    );
    assert_eq!(
        extended.number_values.get(&bmz_render::skin::SKIN_REF_BMZ_SOURCE_KEY_MODE),
        Some(&7)
    );
    assert_eq!(
        extended.number_values.get(&bmz_render::skin::SKIN_REF_BMZ_SOURCE_LN_PROFILE),
        Some(&9)
    );
    assert_eq!(
        extended.event_index_values.get(&bmz_render::skin::SKIN_REF_BMZ_SELECT_SESSION_MODE),
        Some(&3)
    );
    assert_eq!(
        extended.option_values.get(&bmz_render::skin::SKIN_OPTION_BMZ_SEVEN_TO_SIX),
        Some(&true)
    );
    assert_eq!(
        extended.option_values.get(&bmz_render::skin::SKIN_OPTION_BMZ_SEVEN_TO_EIGHT),
        Some(&false)
    );
    assert_eq!(extended.event_index_values.get(&360), Some(&0));
    let nine = lua_runtime_state_for_play(
        &PlayStartOptions::default(),
        None,
        "Player",
        SourceKeyMode::K7,
        bmz_render::snapshot::SkinAttemptState {
            keys: bmz_render::snapshot::SkinKeyState::Resolved(
                bmz_render::snapshot::SkinPlayKeys {
                    seven_to_nine_pattern: 5,
                    seven_to_nine_type: 2,
                    ..bmz_render::snapshot::SkinPlayKeys::new(
                        bmz_core::key_mode::PlayKeyModes::try_new(
                            bmz_core::key_mode::SourceKeyMode::new(KeyMode::K7),
                            bmz_core::key_mode::KeyTransformation::SevenToNine {
                                keep_seven_key_rules: true,
                            },
                        )
                        .unwrap(),
                    )
                },
            ),
            ..attempt
        },
    );
    assert_eq!(nine.event_index_values.get(&360), Some(&5));
    assert_eq!(nine.number_values[&bmz_render::skin::SKIN_REF_BMZ_KEY_MODE], 7);
    assert_eq!(extended.option_values.get(&19200), Some(&true));
    assert_eq!(extended.number_values.get(&19201), Some(&2));
    assert_eq!(extended.event_index_values.get(&19202), Some(&11));
    assert_eq!(extended.text_values.get(&19203).map(String::as_str), Some("FLIP"));
    assert_eq!(normal.option_values.get(&19200), Some(&false));
    assert_eq!(normal.number_values.get(&19201), Some(&-1));
    assert_eq!(extended.event_index_values.get(&361), Some(&2));
    assert_eq!(extended.option_values.get(&170), Some(&true));
    assert_eq!(extended.option_values.get(&179), Some(&true));

    let played_zero = lua_runtime_state_for_play(
        &PlayStartOptions::default(),
        Some(0),
        "Player",
        SourceKeyMode::K7,
        bmz_render::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        ),
    );
    assert_eq!(played_zero.number_values.get(&150), Some(&0));
    assert_eq!(
        played_zero.option_values.get(&bmz_render::skin::SKIN_OPTION_BMZ_FIRST_PLAY),
        Some(&false)
    );

    let played = lua_runtime_state_for_play(
        &PlayStartOptions::default(),
        Some(1234),
        "Player",
        SourceKeyMode::K7,
        bmz_render::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        ),
    );
    assert_eq!(played.number_values.get(&150), Some(&1234));
    assert_eq!(played.number_values.get(&170), Some(&1234));
    assert_eq!(
        played.option_values.get(&bmz_render::skin::SKIN_OPTION_BMZ_FIRST_PLAY),
        Some(&false)
    );

    let autoplay = lua_runtime_state_for_play(
        &PlayStartOptions { autoplay: true, ..PlayStartOptions::default() },
        None,
        "Player",
        SourceKeyMode::K7,
        bmz_render::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        ),
    );
    assert_eq!(autoplay.option_values.get(&33), Some(&true));
    assert_eq!(autoplay.option_values.get(&60), Some(&true));
    assert_eq!(autoplay.option_values.get(&82), Some(&false));

    let replay = lua_runtime_state_for_play(
        &PlayStartOptions {
            replay_player: Some(bmz_gameplay::replay::ReplayPlayer::default()),
            ..PlayStartOptions::default()
        },
        None,
        "Player",
        SourceKeyMode::K7,
        bmz_render::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        ),
    );
    assert_eq!(replay.option_values.get(&33), Some(&false));
    assert_eq!(replay.option_values.get(&84), Some(&true));

    let practice = lua_runtime_state_for_play(
        &PlayStartOptions { session_mode: SessionMode::Practice, ..PlayStartOptions::default() },
        Some(1234),
        "Player",
        SourceKeyMode::K7,
        bmz_render::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        ),
    );
    assert_eq!(practice.option_values.get(&60), Some(&true));
    assert_eq!(practice.option_values.get(&32), Some(&true));
    assert_eq!(practice.option_values.get(&33), Some(&false));
    assert_eq!(practice.option_values.get(&82), Some(&true));
    assert_eq!(practice.option_values.get(&1080), Some(&true));
    assert_eq!(practice.number_values.get(&150), Some(&0));
    assert_eq!(
        practice.option_values.get(&bmz_render::skin::SKIN_OPTION_BMZ_FIRST_PLAY),
        Some(&false)
    );
}

#[test]
fn settings_headers_load_without_renderer_and_keep_play_offsets_scoped() {
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root =
        std::env::temp_dir().join(format!("bmz-settings-header-{}-{unique}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(root.join("skins")).unwrap();
    let path = root.join("skins/select.json");
    std::fs::write(&path, r#"{"type":5,"property":[{"name":"Layout","def":"On","item":[{"name":"On","op":1},{"name":"Off","op":2}]}]}"#).unwrap();
    let paths =
        crate::paths::AppPaths::from_dirs(root.clone(), root.clone(), root.clone(), root.clone());
    // No renderer installation is required. Play and common slots can share a
    // path without sharing the play-only offset definitions.
    let common =
        skin_defs_from_path(&paths, &SkinConfig::default(), &path.to_string_lossy(), false, None);
    let play =
        skin_defs_from_path(&paths, &SkinConfig::default(), &path.to_string_lossy(), true, None);
    assert_eq!(common.property[0].name, "Layout");
    assert_eq!(common.property[0].item.len(), 2);
    assert!(common.offset.is_empty());
    assert!(play.offset.iter().any(|offset| offset.id == 10));
    assert_eq!(
        skin_defs_from_path(&paths, &SkinConfig::default(), &path.to_string_lossy(), false, None)
            .property[0]
            .name,
        "Layout"
    );
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn play_skin_defs_load_from_configured_path_without_renderer_install() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path = repo.join("data/skins/ECFN/play/play7.luaskin");
    if !path.is_file() {
        return;
    }

    let app_paths = crate::paths::AppPaths::from_dirs(
        repo.join("data"),
        repo.join("data"),
        repo.join("data/cache"),
        repo.join("data/logs"),
    );
    let defs = skin_defs_from_path(
        &app_paths,
        &SkinConfig::default(),
        &path.to_string_lossy(),
        true,
        None,
    );

    assert!(!defs.property.is_empty());
    assert!(!defs.filepath.is_empty());
    assert!(defs.offset.iter().any(|offset| offset.id == 10));
}

#[test]
fn skin_session_statistics_count_only_local_saved_plays() {
    let mut stats = PlayerStatsSnapshot { play_count: 100, ..Default::default() };
    let mut result = bmz_gameplay::result::PlayResult {
        chart_sha256: [0; 32],
        clear_type: bmz_core::clear::ClearType::Failed,
        gauge_type: bmz_core::clear::GaugeType::Normal,
        gauge_value: 0.0,
        total_notes: 1000,
        score: bmz_gameplay::score::ScoreState { past_notes: 150, ..Default::default() },
        autoplay: false,
    };
    record_skin_session_play(&mut stats, &result, true, false);
    record_skin_session_play(&mut stats, &result, false, false); // practice / unsaved
    record_skin_session_play(&mut stats, &result, true, true); // replay
    result.autoplay = true;
    record_skin_session_play(&mut stats, &result, true, false);
    assert_eq!((stats.session_play_count, stats.session_play_notes), (1, 150));
    assert_eq!(stats.play_count, 100);
    result.autoplay = false;
    result.score.past_notes = 1000;
    record_skin_session_play(&mut stats, &result, true, false);
    assert_eq!((stats.session_play_count, stats.session_play_notes), (2, 1150));
}

#[test]
fn skin_video_visibility_uses_prepared_plan_without_repeating_lua() {
    use bmz_render::skin::{SkinContext, SkinDocumentTexture, SkinLuaDrawRuntime};
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[derive(Debug, Default)]
    struct ToggleDraw(AtomicUsize);
    impl SkinLuaDrawRuntime for ToggleDraw {
        fn evaluate_draw(
            &self,
            _: usize,
            _: &bmz_render::skin::SkinDrawState,
            _: &[i32],
            _: &BTreeMap<i32, String>,
        ) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst).is_multiple_of(2)
        }
    }
    let document: SkinDocument = serde_json::from_str(r#"{
        "type":5, "w":100, "h":100,
        "image":[{"id":"unused","src":"unused","w":10,"h":10}, {"id":"frame","src":"movie","w":10,"h":10}],
        "imageset":[{"id":"set","images":["frame"]}],
        "destination":[{"id":"set","draw":"bmz:lua_draw_callback:0","dst":[{"x":0,"y":0,"w":10,"h":10}]}]
    }"#).unwrap();
    let sources = [("movie", 800), ("unused", 801)].map(|(id, texture)| SkinDocumentTexture {
        source_id: id.into(),
        texture: SkinTextureId(texture),
        source_size: SkinImageSize { width: 100.0, height: 100.0 },
    });
    let mut context =
        SkinContext::from_manifest_and_document(default_skin_manifest(), document, sources);
    let draw = Arc::new(ToggleDraw::default());
    context.set_lua_draw_runtime(Some(draw.clone()));
    let mut renderer = Renderer::default();
    renderer.set_select_skin_context(context);
    for (frame, expected) in [true, false, true].into_iter().enumerate() {
        renderer.prepare_scene(AppSceneSnapshot::Select(Default::default()));
        let plan = renderer.last_plan().unwrap();
        assert_eq!(skin_video_texture_visible_in_plan(plan, SkinTextureId(800)), expected);
        assert!(!skin_video_texture_visible_in_plan(plan, SkinTextureId(801)));
        renderer.render_last_plan().unwrap();
        assert_eq!(draw.0.load(Ordering::SeqCst), frame + 1);
    }
}

#[test]
fn ambient_only_video_is_visible_to_the_decoder() {
    use bmz_render::plan::{Color, DrawCommand, DrawPlan, Rect, TextureId, UvRect};
    let rect = Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 };
    let image = |alpha| DrawCommand::Image {
        rect,
        texture: TextureId(800),
        source_size: None,
        uv: UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
        tint: Color::rgba(1.0, 1.0, 1.0, alpha),
        blend: bmz_render::skin::BlendMode::Normal,
        sampling: bmz_render::plan::ImageSampling::Linear,
    };
    for (alpha, visible) in [(1.0, true), (0.0, false)] {
        let plan = DrawPlan {
            clear: Color::rgb(0.0, 0.0, 0.0),
            commands: vec![DrawCommand::Ambient {
                rect,
                blur: 50.0,
                fade_edges: false,
                layers: vec![image(alpha)],
            }],
        };
        assert_eq!(skin_video_texture_visible_in_plan(&plan, SkinTextureId(800)), visible);
        assert!(!skin_video_texture_visible_in_plan(&plan, SkinTextureId(801)));
    }
}

#[test]
fn skin_video_source_respects_static_property_ops() {
    let mut document: SkinDocument = serde_json::from_str(
            r#"
            {
                "type": 5,
                "property": [
                    {
                        "name": "動画を使用する",
                        "def": "ON",
                        "item": [
                            { "name": "ON", "op": 920 },
                            { "name": "OFF", "op": 921 }
                        ]
                    }
                ],
                "source": [{ "id": "mv", "path": "mv/default.mp4" }],
                "image": [{ "id": "mv", "src": "mv", "x": 0, "y": 0, "w": 10, "h": 10 }],
                "destination": [{ "id": "mv", "op": [920], "dst": [{ "x": 0, "y": 0, "w": 10, "h": 10 }] }]
            }
            "#,
        )
        .unwrap();

    assert!(skin_video_source_gating(&document, "mv").active);

    document.user_selected_options = Some(vec![921]);
    assert!(!skin_video_source_gating(&document, "mv").active);
    assert!(skin_video_source_gating(&document, "unknown-source").active);
}

#[test]
fn json_skin_option_reload_detection_allows_op_only_skins() {
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir()
        .join(format!("bmz-player-json-skin-reload-{}-{unique}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let op_only = root.join("op-only.json");
    std::fs::write(
        &op_only,
        r#"
            {
                "type": 5,
                "property": [
                    {
                        "name": "Option",
                        "def": "ON",
                        "item": [
                            { "name": "ON", "op": 920 },
                            { "name": "OFF", "op": 921 }
                        ]
                    }
                ],
                "destination": [
                    { "id": "panel", "op": [920], "dst": [{ "x": 0, "y": 0, "w": 1, "h": 1 }] }
                ]
            }
            "#,
    )
    .unwrap();
    let load_time = root.join("load-time.json");
    std::fs::write(
        &load_time,
        r#"
            {
                "type": 5,
                "destination": [
                    { "if": 920, "values": [
                        { "id": "panel", "dst": [{ "x": 0, "y": 0, "w": 1, "h": 1 }] }
                    ] }
                ]
            }
            "#,
    )
    .unwrap();
    let include = root.join("include.json");
    std::fs::write(
            &include,
            r#"
            [
                { "if": 920, "value": { "id": "included", "src": "1", "x": 0, "y": 0, "w": 1, "h": 1 } }
            ]
            "#,
        )
        .unwrap();
    let includes_load_time = root.join("includes-load-time.json");
    std::fs::write(
        &includes_load_time,
        r#"
            {
                "type": 5,
                "image": [{ "include": "include.json" }]
            }
            "#,
    )
    .unwrap();
    let lua_skin = root.join("load-time.luaskin");
    std::fs::write(&lua_skin, "return { type = 5 }").unwrap();
    let lr2_skin = root.join("load-time.lr2skin");
    std::fs::write(&lr2_skin, "#LR2SKIN").unwrap();

    assert!(!skin_path_options_need_full_reload(&op_only).unwrap());
    assert!(skin_path_options_need_full_reload(&load_time).unwrap());
    assert!(skin_path_options_need_full_reload(&includes_load_time).unwrap());
    assert!(skin_path_options_need_full_reload(&lua_skin).unwrap());
    assert!(skin_path_options_need_full_reload(&lr2_skin).unwrap());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn skin_video_sources_need_runtime_state_only_for_active_gated_sources() {
    let make_source =
        |active: bool, failed: bool, gating_op_sets: Vec<Vec<i32>>| ActiveSkinVideoSource {
            texture: SkinTextureId(0),
            path: PathBuf::new(),
            decoder: None,
            last_pts: None,
            loop_start_us: 0,
            options: Default::default(),
            poster: None,
            active,
            gating_op_sets,
            enabled_options: Vec::new(),
            result_ranktime_ms: 0,
            failed,
        };

    assert!(!skin_video_sources_need_runtime_state(&[
        make_source(true, false, Vec::new()),
        make_source(false, false, vec![vec![90]]),
        make_source(true, true, vec![vec![90]]),
    ]));
    let gated_source = make_source(true, false, vec![vec![90]]);
    assert!(skin_video_sources_need_runtime_state(&[gated_source]));
}

/// Dropped decoders close their file on the retirement worker, so Windows can
/// refuse the delete for a moment after the source is gone.
struct TempVideo(PathBuf);

impl Drop for TempVideo {
    fn drop(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::remove_file(&self.0) {
                Ok(()) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => {
                    if Instant::now() >= deadline {
                        // Never panic again while a failed assertion unwinds.
                        assert!(std::thread::panicking(), "{}: {error}", self.0.display());
                        break;
                    }
                    thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }
}

#[test]
fn skin_video_stops_reopening_after_async_failure() {
    let dir = tempfile::tempdir().unwrap();
    for missing in [true, false] {
        let file = TempVideo(dir.path().join(if missing { "gone.y4m" } else { "empty.y4m" }));
        let header = b"YUV4MPEG2 W2 H2 F10:1 Ip A1:1 C420jpeg\n";
        let mut movie = header.to_vec();
        movie.extend_from_slice(b"FRAME\n");
        movie.extend_from_slice(&[16, 16, 16, 16, 128, 128]);
        std::fs::write(&file.0, movie).unwrap();
        bmz_video::decode_first_frame(&file.0).unwrap();
        // The file changed between preparing the skin texture and showing the video.
        if missing {
            std::fs::remove_file(&file.0).unwrap();
        } else {
            std::fs::write(&file.0, header).unwrap();
        }
        let mut source = ActiveSkinVideoSource {
            texture: SkinTextureId(800),
            path: file.0.clone(),
            decoder: None,
            last_pts: None,
            loop_start_us: 0,
            options: Default::default(),
            poster: None,
            active: true,
            gating_op_sets: Vec::new(),
            enabled_options: Vec::new(),
            result_ranktime_ms: 0,
            failed: false,
        };
        let mut profile = SkinVideoFrameProfile::default();
        let mut update = |source: &mut ActiveSkinVideoSource, elapsed, visible| {
            update_skin_video_source(
                source,
                SkinKind::Select,
                elapsed,
                visible,
                false,
                &mut profile,
                |_| panic!("a missing or empty movie has no frame to upload"),
            );
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            update(&mut source, 0, true);
            if source.decoder.is_none() {
                break;
            }
            assert!(Instant::now() < deadline, "decoder did not terminate");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(source.failed, "missing={missing}");
        update(&mut source, 0, false);
        for frame in 1..=24 {
            update(&mut source, frame * 16_000, true);
        }
        assert!(source.decoder.is_none());
        assert_eq!(profile.opened, 1);
    }
}

fn two_second_skin_video() -> (TempVideo, ActiveSkinVideoSource) {
    // A small, self-contained 2-second video; no external skin or ffmpeg CLI required.
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    // Declared before the source, so it is removed after the decoder is dropped.
    let file = TempVideo(
        std::env::temp_dir().join(format!("bmz-skin-video-{}-{unique}.y4m", std::process::id())),
    );
    let mut video = b"YUV4MPEG2 W2 H2 F10:1 Ip A1:1 C420jpeg\n".to_vec();
    for luma in 16..36 {
        video.extend_from_slice(b"FRAME\n");
        video.extend_from_slice(&[luma, luma, luma, luma, 128, 128]);
    }
    std::fs::write(&file.0, video).unwrap();
    let source = ActiveSkinVideoSource {
        texture: SkinTextureId(800),
        path: file.0.clone(),
        decoder: None,
        last_pts: None,
        loop_start_us: 0,
        options: Default::default(),
        poster: None,
        active: true,
        gating_op_sets: Vec::new(),
        enabled_options: Vec::new(),
        result_ranktime_ms: 0,
        failed: false,
    };
    (file, source)
}

#[test]
fn kaleid_one_shot_finishes_while_hidden_and_only_reopens_on_scene_reentry() {
    let (_file, mut source) = two_second_skin_video();
    source.options = bmz_video::ClockedVideoOptions { play_once: true, bottom_alpha: true };
    source.poster =
        Some(bmz_render::assets::RgbaImageAsset { width: 2, height: 2, pixels: vec![0; 16] });
    let mut profile = SkinVideoFrameProfile::default();
    let tick = |source: &mut ActiveSkinVideoSource,
                profile: &mut SkinVideoFrameProfile,
                now,
                visible| {
        update_skin_video_source(source, SkinKind::Select, now, visible, false, profile, |frame| {
            assert!(visible);
            assert_eq!(frame.pixels[3], frame.pixels[8]);
            Ok(())
        });
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while source.last_pts.is_none() {
        tick(&mut source, &mut profile, 0, true);
        assert!(Instant::now() < deadline, "first frame timed out");
        thread::sleep(Duration::from_millis(2));
    }
    while !source.decoder.as_ref().is_some_and(bmz_video::VideoBgaDecoder::is_finished) {
        tick(&mut source, &mut profile, 4_000_000, false);
        assert!(Instant::now() < deadline, "hidden movie did not finish");
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(source.last_pts, Some(0));
    tick(&mut source, &mut profile, 4_100_000, true);
    assert_eq!(source.last_pts, Some(1_900_000));
    assert!(source.decoder.is_none());
    tick(&mut source, &mut profile, 6_000_000, true);
    assert_eq!(profile.opened, 1);
    assert!(source.rearm().is_some());
    assert_eq!(source.last_pts, None);
    tick(&mut source, &mut profile, 0, false);
    assert_eq!(profile.opened, 1);
    tick(&mut source, &mut profile, 100_000, true);
    assert_eq!(profile.opened, 2);
    assert_eq!(source.loop_start_us, 100_000);
}

#[test]
fn skin_video_hidden_frames_keep_playback_time_without_uploading_or_reopening() {
    let (_file, mut source) = two_second_skin_video();
    let start_us = 5_000_000;
    let mut profile = SkinVideoFrameProfile::default();
    update_skin_video_source(
        &mut source,
        SkinKind::Select,
        start_us - 1_000_000,
        false,
        false,
        &mut profile,
        |_| panic!("never-visible video must not upload"),
    );
    assert!(source.decoder.is_none());
    assert_eq!(profile.opened, 0);
    assert!(!source.failed);

    let deadline = Instant::now() + Duration::from_secs(5);
    while source.last_pts.is_none() {
        update_skin_video_source(
            &mut source,
            SkinKind::Select,
            start_us,
            true,
            false,
            &mut profile,
            |_| Ok(()),
        );
        assert!(Instant::now() < deadline, "first video frame timed out");
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(source.last_pts, Some(0));
    let first_upload_count = profile.uploaded_frames;
    for offset_us in [100_000, 300_000, 500_000] {
        let mut hidden_profile = SkinVideoFrameProfile::default();
        update_skin_video_source(
            &mut source,
            SkinKind::Select,
            start_us + offset_us,
            false,
            false,
            &mut hidden_profile,
            |_| panic!("hidden video must not upload"),
        );
        assert!(source.decoder.is_some());
        assert_eq!(source.loop_start_us, start_us);
        assert_eq!(source.last_pts, Some(0));
        assert_eq!(hidden_profile.active_sources, 1);
        assert_eq!(hidden_profile.visible_sources, 0);
        assert_eq!(hidden_profile.opened, 0);
        assert_eq!(hidden_profile.uploaded_frames, 0);
    }

    // Resume at the current scene time, retaining the original playback origin.
    let deadline = Instant::now() + Duration::from_secs(5);
    while source.last_pts.is_none_or(|pts| pts < 700_000) {
        update_skin_video_source(
            &mut source,
            SkinKind::Select,
            start_us + 700_000,
            true,
            false,
            &mut profile,
            |_| Ok(()),
        );
        assert!(Instant::now() < deadline, "resumed video frame timed out");
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(source.loop_start_us, start_us);
    assert_eq!(profile.opened, 1);
    assert!(profile.uploaded_frames > first_upload_count);
}

#[test]
fn play_skin_video_source_runtime_visibility_follows_bga_ops() {
    // ECFN の generic BGA 相当。beatoraja では BGA ON かつ曲BGAなしの時だけ
    // destination が有効になり、動画フレーム取得も走る。
    let document: SkinDocument = serde_json::from_str(
            r#"
            {
                "type": 5,
                "property": [
                    {
                        "name": "Generic BGA",
                        "def": "P1",
                        "item": [
                            { "name": "P1", "op": 924 },
                            { "name": "P2", "op": 925 }
                        ]
                    }
                ],
                "source": [{ "id": "mv", "path": "generic.mp4" }],
                "image": [{ "id": "generic-BGA", "src": "mv", "x": 0, "y": 0, "w": 10, "h": 10 }],
                "destination": [
                    { "id": "generic-BGA", "op": [41, 170, 924], "dst": [{ "x": 0, "y": 0, "w": 10, "h": 10 }] }
                ]
            }
            "#,
        )
        .unwrap();

    let gating = skin_video_source_gating(&document, "mv");
    assert!(gating.active);
    assert_eq!(gating.op_sets, vec![vec![41, 170, 924]]);
    let source = ActiveSkinVideoSource {
        texture: SkinTextureId(0),
        path: PathBuf::new(),
        decoder: None,
        last_pts: None,
        loop_start_us: 0,
        options: Default::default(),
        poster: None,
        active: gating.active,
        gating_op_sets: gating.op_sets,
        enabled_options: document.enabled_options(),
        result_ranktime_ms: document.ranktime,
        failed: false,
    };

    let visible_state = play_skin_video_draw_state(
        &RenderSnapshot {
            has_bga: false,
            bga_enabled: true,
            resources_loaded: true,
            ..RenderSnapshot::default()
        },
        None,
        None,
        0,
    );
    assert!(skin_video_source_runtime_visible(&source, &visible_state));

    let song_bga_state = play_skin_video_draw_state(
        &RenderSnapshot {
            has_bga: true,
            bga_enabled: true,
            resources_loaded: true,
            ..RenderSnapshot::default()
        },
        None,
        None,
        0,
    );
    assert!(!skin_video_source_runtime_visible(&source, &song_bga_state));

    let bga_off_state = play_skin_video_draw_state(
        &RenderSnapshot {
            has_bga: false,
            bga_enabled: false,
            resources_loaded: true,
            ..RenderSnapshot::default()
        },
        None,
        None,
        0,
    );
    assert!(!skin_video_source_runtime_visible(&source, &bga_off_state));

    let song_bga_off_state = play_skin_video_draw_state(
        &RenderSnapshot {
            has_bga: true,
            bga_enabled: false,
            resources_loaded: true,
            ..RenderSnapshot::default()
        },
        None,
        None,
        0,
    );
    assert!(!skin_video_source_runtime_visible(&source, &song_bga_off_state));
}

#[test]
fn play_skin_draw_state_maps_lane_cover_and_lift_offsets_to_skin_pixels() {
    let state = play_skin_video_draw_state(
        &RenderSnapshot {
            lane_cover: 0.5,
            lift: 0.25,
            hidden_cover: 0.1,
            ..RenderSnapshot::default()
        },
        Some(1080),
        Some(720),
        0,
    );

    assert_eq!(state.offset_lift_px, 180);
    assert_eq!(state.offset_lanecover_px, -360);
    assert_eq!(state.offset_hidden_cover_px, 54);
}

#[test]
fn play_skin_video_loaded_state_starts_with_ready_timer() {
    let preload_state = play_skin_video_draw_state(
        &RenderSnapshot {
            resources_loaded: true,
            ready_elapsed_time: None,
            ..RenderSnapshot::default()
        },
        None,
        None,
        0,
    );
    assert!(!preload_state.skin_loaded);

    let ready_state = play_skin_video_draw_state(
        &RenderSnapshot {
            resources_loaded: true,
            ready_elapsed_time: Some(TimeUs(0)),
            ..RenderSnapshot::default()
        },
        None,
        None,
        0,
    );
    assert!(ready_state.skin_loaded);

    let seamless_state = play_skin_video_draw_state(
        &RenderSnapshot {
            resources_loaded: false,
            play_elapsed_time: TimeUs(2_500_000),
            seamless_play_entry: true,
            ..RenderSnapshot::default()
        },
        None,
        None,
        1_000,
    );
    assert!(seamless_state.skin_loaded);
    assert_eq!(seamless_state.ready_timer_ms, None);
    assert_eq!(seamless_state.start_input_ms, Some(1_500));
}

#[test]
fn play_skin_video_best_score_options_match_render_snapshot() {
    let mut snapshot = RenderSnapshot::default();
    snapshot.skin_attempt.best_score_options = Some(bmz_render::snapshot::SkinBestScoreOptions {
        arrange_1p: 2,
        arrange_2p: 1,
        double_option: 1,
    });
    let state = play_skin_video_draw_state(&snapshot, None, None, 0);
    assert!(bmz_render::skin::lua_main_state_option(19200, &[], &state));
    assert_eq!(bmz_render::skin::lua_main_state_number(19203, &state), 1);
}

#[test]
fn skin_video_source_gating_respects_conditional_destination_if_ops() {
    use bmz_render::skin::SkinDrawState;

    let mut document: SkinDocument = serde_json::from_str(
            r#"
            {
                "type": 7,
                "property": [
                    {
                        "name": "動画を使用する",
                        "def": "ON",
                        "item": [
                            { "name": "ON", "op": 920 },
                            { "name": "OFF", "op": 921 }
                        ]
                    }
                ],
                "source": [{ "id": "BG_AAA", "path": "BG/AAA/aaa.mp4" }],
                "image": [{ "id": "BG_AAA", "src": "BG_AAA", "x": 0, "y": 0, "w": 10, "h": 10 }],
                "destination": [
                    {
                        "if": [920],
                        "values": [
                            { "id": "BG_AAA", "op": [90, 300], "dst": [{ "x": 0, "y": 0, "w": 10, "h": 10 }] }
                        ]
                    }
                ]
            }
            "#,
        )
        .unwrap();

    let gating = skin_video_source_gating(&document, "BG_AAA");
    assert!(gating.active);
    assert_eq!(gating.op_sets, vec![vec![920, 90, 300]]);
    let aaa_state = SkinDrawState {
        result_failed: Some(false),
        ex_score: 18,
        total_notes: 9,
        ..SkinDrawState::default()
    };
    let source = ActiveSkinVideoSource {
        texture: SkinTextureId(0),
        path: PathBuf::new(),
        decoder: None,
        last_pts: None,
        loop_start_us: 0,
        options: Default::default(),
        poster: None,
        active: gating.active,
        gating_op_sets: gating.op_sets,
        enabled_options: document.enabled_options(),
        result_ranktime_ms: document.ranktime,
        failed: false,
    };
    assert!(skin_video_source_runtime_visible(&source, &aaa_state));

    document.user_selected_options = Some(vec![921]);
    let gating = skin_video_source_gating(&document, "BG_AAA");
    assert!(!gating.active);
    let disabled_source = ActiveSkinVideoSource {
        texture: SkinTextureId(0),
        path: PathBuf::new(),
        decoder: None,
        last_pts: None,
        loop_start_us: 0,
        options: Default::default(),
        poster: None,
        active: gating.active,
        gating_op_sets: gating.op_sets,
        enabled_options: document.enabled_options(),
        result_ranktime_ms: document.ranktime,
        failed: false,
    };
    assert!(!skin_video_source_runtime_visible(&disabled_source, &aaa_state));
}

/// 押下中の入力名を、キーボードは keyboard、それ以外は未割り当てのコントローラーとして解決する。
fn skin_snapshot(pressed: &HashSet<String>, keys: &SceneInputResolver) -> SkinLogicalInputSnapshot {
    let controls: Vec<_> = pressed
        .iter()
        .map(|name| {
            if name.starts_with("Button") {
                PhysicalControl::GamepadButton(name.clone())
            } else {
                PhysicalControl::KeyboardKey(name.clone())
            }
        })
        .collect();
    let keyboard: Vec<String> = controls
        .iter()
        .filter_map(|control| match control {
            PhysicalControl::KeyboardKey(name) => Some(name.clone()),
            _ => None,
        })
        .collect();
    skin_logical_input_snapshot_from_resolved(
        controls.iter().map(|control| {
            let device = match control {
                PhysicalControl::KeyboardKey(_) => W_KEYBOARD_DEVICE_ID,
                _ => DeviceId(16),
            };
            let resolved = keys.resolve_control(device, control, Default::default());
            (resolved, resolved)
        }),
        bmz_skin::lua_keyboard_state(keyboard.iter().map(String::as_str)),
    )
}

#[test]
fn skin_logical_inputs_include_all_e_actions_and_ui_directions() {
    let keys = default_select_keys();
    let pressed = HashSet::from([
        "Q".to_string(),
        "W".to_string(),
        "E".to_string(),
        "R".to_string(),
        "ArrowLeft".to_string(),
        "ArrowRight".to_string(),
        "ArrowUp".to_string(),
        "ArrowDown".to_string(),
    ]);

    let snapshot = skin_snapshot(&pressed, &keys);
    assert_eq!(snapshot.held, [true; bmz_render::skin::SKIN_BMZ_INPUT_COUNT]);
    assert_eq!(snapshot.lua_input.e_buttons, [true; 4]);
}

#[test]
fn skin_input_exposes_held_keyboard_keys_for_lua_key_pressed() {
    let keys = default_select_keys();
    let pressed = HashSet::from(["Q".to_string(), "Escape".to_string(), "Button3".to_string()]);
    let keyboard = skin_snapshot(&pressed, &keys).keyboard;
    for (code, held) in [(45, true), (111, true), (131, false), (29, false)] {
        assert_eq!(bmz_skin::lua_keyboard_pressed(&keyboard, code), held, "{code}");
    }
    // Controller buttons are not keyboard keys.
    assert_eq!(keyboard, bmz_skin::lua_keyboard_state(["Q", "Escape"]));
}

#[test]
fn loaded_skin_reset_preserves_non_skin_profile_settings() {
    let mut current = ProfileConfig::new_default("default", "Current", 1);
    current.play.random = RandomOptionConfig::SRandom;
    current.input.gamepad1.analog_scratch_sensitivity = 2.5;
    current.ui.show_fps = true;
    current.skin.select = "current/select.json".to_string();

    let mut loaded = ProfileConfig::new_default("default", "Disk", 2);
    loaded.play.random = RandomOptionConfig::Mirror;
    loaded.input.gamepad1.analog_scratch_sensitivity = 0.5;
    loaded.ui.show_fps = false;
    loaded.skin.select = "disk/select.json".to_string();

    replace_skin_config_from_loaded_profile(&mut current, loaded);

    assert_eq!(current.display_name, "Current");
    assert_eq!(current.updated_at, 1);
    assert_eq!(current.play.random, RandomOptionConfig::SRandom);
    assert_eq!(current.input.gamepad1.analog_scratch_sensitivity, 2.5);
    assert!(current.ui.show_fps);
    assert_eq!(current.skin.select, "disk/select.json");
}

#[test]
fn play_skin_key_mode_uses_battle_double_mode() {
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};
    let play_skin_key_mode_for_options = |source, double, session, conversion, target| {
        crate::play_key_modes::PlayKeyOptions::for_profile(session, target, double, conversion)
            .resolve(source)
            .modes()
            .input()
    };
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K7,
            DoubleOption::Battle,
            SessionMode::Normal,
            KeyModeConversionConfig::Off,
            false,
        ),
        InputKeyMode::K14
    );
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K7,
            DoubleOption::Battle,
            SessionMode::Normal,
            KeyModeConversionConfig::SevenToNine,
            false,
        ),
        InputKeyMode::K14
    );
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K7,
            DoubleOption::BattleAutoScratch,
            SessionMode::Normal,
            KeyModeConversionConfig::Off,
            false,
        ),
        InputKeyMode::K14
    );
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K5,
            DoubleOption::Battle,
            SessionMode::Normal,
            KeyModeConversionConfig::Off,
            false,
        ),
        InputKeyMode::K10
    );
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K7,
            DoubleOption::Flip,
            SessionMode::Normal,
            KeyModeConversionConfig::Off,
            false,
        ),
        InputKeyMode::K7
    );
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K14,
            DoubleOption::Battle,
            SessionMode::Normal,
            KeyModeConversionConfig::Off,
            false,
        ),
        InputKeyMode::K14
    );
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K7,
            DoubleOption::Off,
            SessionMode::AutoplayBattle,
            KeyModeConversionConfig::Off,
            false,
        ),
        InputKeyMode::K7
    );
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K7,
            DoubleOption::Battle,
            SessionMode::AutoplayBattle,
            KeyModeConversionConfig::SevenToSix,
            false,
        ),
        InputKeyMode::K7
    );
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K7,
            DoubleOption::Battle,
            SessionMode::Normal,
            KeyModeConversionConfig::Off,
            true,
        ),
        InputKeyMode::K7
    );
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K7,
            DoubleOption::Off,
            SessionMode::Normal,
            KeyModeConversionConfig::SevenToNine,
            false,
        ),
        InputKeyMode::K9
    );
    assert_eq!(
        play_skin_key_mode_for_options(
            SourceKeyMode::K5,
            DoubleOption::Off,
            SessionMode::Normal,
            KeyModeConversionConfig::SpToDp,
            false,
        ),
        InputKeyMode::K10
    );
}
#[test]
fn matching_result_video_keeps_playback_state() {
    let mut sources = vec![ActiveSkinVideoSource {
        texture: SkinTextureId(800),
        path: PathBuf::from("background.mp4"),
        decoder: None,
        last_pts: Some(12345),
        loop_start_us: 67890,
        options: Default::default(),
        poster: None,
        active: true,
        gating_op_sets: Vec::new(),
        enabled_options: Vec::new(),
        result_ranktime_ms: 0,
        failed: false,
    }];
    assert!(
        ActiveSkinVideoSource::take_matching(
            &mut sources,
            std::path::Path::new("other.mp4"),
            Default::default()
        )
        .is_none()
    );
    let reused = ActiveSkinVideoSource::take_matching(
        &mut sources,
        std::path::Path::new("background.mp4"),
        Default::default(),
    )
    .unwrap();
    assert_eq!(reused.texture, SkinTextureId(800));
    assert_eq!(reused.last_pts, Some(12345));
    assert_eq!(reused.loop_start_us, 67890);
    assert!(sources.is_empty());
}
