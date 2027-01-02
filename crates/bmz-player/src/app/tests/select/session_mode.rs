use super::*;

#[cfg(target_os = "linux")]
pub(super) fn assert_battle_session_mode_snapshots(app: &mut WinitApp) {
    for mode in SessionMode::VALUES {
        app.set_session_mode(mode);
        let expected = Some(crate::skin_extension::session_mode_index(mode));
        for open in [false, true, false] {
            if open {
                app.open_select_ir_battle();
            } else {
                app.close_select_ir_battle();
            }
            let snapshot = app.select_snapshot();
            assert_eq!(snapshot.skin_attempt.session_mode_index, expected, "{mode:?} open={open}");
            assert_eq!(snapshot.battle.is_some(), open);
            assert_eq!(app.select.session_mode, mode);
            if open {
                assert_eq!(app.select.ir_battle.cursor, 0);
                assert_eq!(snapshot.battle.as_ref().unwrap().name, "BATTLE OFF");
                assert_eq!(snapshot.assist, "G-BATTLE", "preserve legacy assist display");
            }
        }
    }
    app.set_session_mode(SessionMode::Normal);
    app.select.double_option = DoubleOption::Battle;
    assert_eq!(app.select_snapshot().skin_attempt.keys.effective_key_mode(), Some(KeyMode::K14));
    assert_eq!(app.selected_arrange_option_lane(Lane::Key8), Lane::Key8);
    app.open_select_ir_battle();
    let snapshot = app.select_snapshot();
    assert_eq!(snapshot.skin_attempt.session_mode_index, Some(0));
    assert_eq!(snapshot.skin_attempt.keys.effective_key_mode(), Some(KeyMode::K7));
    assert_eq!(snapshot.assist, "G-BATTLE");
    assert_eq!(app.selected_arrange_option_lane(Lane::Key8), Lane::Key1);
    app.execute_select_skin_event(SKIN_EVENT_SELECT_SESSION_MODE, -1);
    assert_eq!(app.select.session_mode, SessionMode::GBattle);
    assert_eq!(app.select_snapshot().skin_attempt.session_mode_index, Some(4));
    app.close_select_ir_battle();
    assert_eq!(app.select_snapshot().skin_attempt.session_mode_index, Some(4));

    // An opponent does not rewrite the setting. Decide freezes the mode in its
    // real entry path, even if the select setting subsequently changes.
    app.select.double_option = DoubleOption::Off;
    for (mode, index) in [(SessionMode::Normal, 0), (SessionMode::GBattle, 4)] {
        app.set_session_mode(mode);
        app.open_select_ir_battle();
        let mut options = app.play_start_options();
        options.battle_target = Some(crate::screens::play_start::BattleTarget {
            provider: "test".into(),
            score_id: "test".into(),
            player_id: "test".into(),
            player_name: "Opponent".into(),
            rank: 1,
            ex_score: 0,
            gauge: None,
            playback: crate::screens::play_start::BattleTargetPlayback::Seed {
                arrange: ArrangeOption::Normal,
                arrange_2p: ArrangeOption::Normal,
                double_option: DoubleOption::Off,
                packed_seed: None,
                seed_scheme: crate::screens::play_start::SeedScheme::Beatoraja24,
            },
        });
        let chart = app.selected_chart_row().unwrap().chart.clone().unwrap();
        app.begin_decide_for_chart_with_snapshot(
            chart.chart_id,
            options,
            RenderSnapshot::default(),
            None,
            Some(chart),
            DecideLaunch::Play,
        );
        app.advance_select_ir_battle_hold();
        assert!(!app.select.ir_battle.active, "screen transition closes a pinned list");
        assert_eq!(app.select.session_mode, mode);
        app.set_session_mode(mode.cycle());
        let decide = app.play.pending_decide.as_deref().unwrap();
        assert_eq!(app.decide_snapshot(decide).skin_attempt.session_mode_index, Some(index));
        app.play.pending_decide = None;
        app.invalidate_play_preload();
    }
}

#[test]
fn session_mode_click_directions_keep_beatoraja_button_and_region_rules() {
    let rect = Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 };
    for button in [MouseButton::Left, MouseButton::Right] {
        let direction = if button == MouseButton::Left { 1 } else { -1 };
        assert_eq!(select_click_event_arg(0, button, rect, 0.25, 0.25), Some(direction));
        assert_eq!(select_click_event_arg(1, button, rect, 0.25, 0.25), Some(-direction));
        for (x, y, horizontal, vertical) in
            [(0.25, 0.25, -1, 1), (0.75, 0.25, 1, 1), (0.25, 0.75, -1, -1), (0.75, 0.75, 1, -1)]
        {
            assert_eq!(select_click_event_arg(2, button, rect, x, y), Some(horizontal));
            assert_eq!(select_click_event_arg(3, button, rect, x, y), Some(vertical));
            assert_eq!(select_click_event_arg(4, button, rect, x, y), None);
        }
        assert!(select_skin_click_allowed(SKIN_EVENT_SELECT_SESSION_MODE, button));
    }
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn session_mode_skin_clicks_update_profile_like_keyboard_without_starting_play() {
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        maintenance_tx,
        None,
    )
    .unwrap();
    app.viewer_mode = false;
    app.select.select_items = vec![chart_row_with_mode(1, "7K")];
    app.select.selected_index = 0;
    let profile_state = |app: &WinitApp| {
        (
            app.select.session_mode,
            app.boot.profile_config.play.session_mode,
            app.boot.profile_config.play.auto_play,
            app.select_snapshot().skin_attempt.session_mode_index,
        )
    };
    for initial in SessionMode::VALUES {
        app.set_session_mode(initial);
        assert!(app.test_apply_keyboard_option("V"));
        let keyboard_state = profile_state(&app);
        app.set_session_mode(initial);
        app.execute_select_skin_event(-10020, 1);
        assert_eq!(profile_state(&app), keyboard_state);
        for arg in [0, i32::MIN, i32::MAX] {
            app.set_session_mode(initial);
            app.execute_select_skin_event(-10020, arg);
            let expected = if arg > 0 {
                initial.cycle()
            } else if arg < 0 {
                initial.cycle_prev()
            } else {
                initial
            };
            assert_eq!(app.select.session_mode, expected);
        }
        for imageset in [false, true] {
            for click in 0..=4 {
                let document: SkinDocument = serde_json::from_value(serde_json::json!({
                    "type": 5, "w": 100, "h": 100,
                    "image": if imageset { serde_json::json!([]) } else {
                        serde_json::json!([{"id": "mode", "ref": 1970,
                            "act": -10006, "click": click}]) },
                    "imageset": if imageset { serde_json::json!([{"id": "mode",
                        "ref": 1970, "act": -10006, "click": click}]) }
                        else { serde_json::json!([]) },
                    "destination": [{"id": "mode", "dst": [{"x": 10, "y": 20, "w": 40, "h": 40}]}]
                }))
                .unwrap();
                for button in [MouseButton::Left, MouseButton::Right] {
                    for (x, y) in [(0.2, 0.5), (0.4, 0.7)] {
                        app.set_session_mode(initial);
                        let snapshot = app.select_snapshot();
                        let hit = document
                            .select_click_hit(
                                &Default::default(),
                                &snapshot,
                                &Default::default(),
                                x,
                                y,
                            )
                            .unwrap();
                        assert_eq!(
                            hit.target,
                            SkinClickTarget::Event {
                                event_id: SKIN_EVENT_SELECT_SESSION_MODE,
                                click,
                            }
                        );
                        let arg = select_click_event_arg(click, button, hit.rect, x, y);
                        let expected = match arg {
                            Some(value) if value > 0 => match initial {
                                SessionMode::GBattle | SessionMode::LocalBattle => {
                                    SessionMode::Normal
                                }
                                _ => initial.cycle(),
                            },
                            Some(value) if value < 0 => match initial {
                                SessionMode::Normal | SessionMode::LocalBattle => {
                                    SessionMode::GBattle
                                }
                                _ => initial.cycle_prev(),
                            },
                            _ => initial,
                        };
                        let timestamp = app.boot.profile_config.updated_at;
                        app.handle_select_skin_click(hit, button, x, y);
                        assert_eq!(
                            profile_state(&app),
                            (
                                expected,
                                Some(expected),
                                expected.primary_autoplay(),
                                Some(crate::skin_extension::session_mode_index(expected)),
                            )
                        );
                        assert_eq!(app.boot.profile_config.updated_at, timestamp);
                        assert!(app.play.pending_play_start.is_none());
                        assert!(app.play.active_play.is_none());
                        assert!(app.play.pending_decide.is_none());
                    }
                }
            }
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn local_battle_select_controls_and_guest_profile_lifecycle() {
    use bmz_core::key_mode::InputKeyMode;
    #[cfg(target_os = "windows")]
    use winit::platform::windows::EventLoopBuilderExtWindows;
    #[cfg(target_os = "linux")]
    use winit::platform::x11::EventLoopBuilderExtX11;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        maintenance_tx,
        None,
    )
    .unwrap();
    app.viewer_mode = false;
    // Switching to LOCAL while a DP song is highlighted must not seed
    // GUEST's 7K slot with the unrelated 14K gauge settings.
    {
        use crate::config::profile_config::{BottomShiftableGaugeConfig, GaugeAutoShiftConfig};
        use bmz_core::key_mode::SourceKeyMode;
        app.select.select_items = vec![chart_row_with_mode(1, "14K")];
        app.select.selected_index = 0;
        app.sync_selected_play_mode();
        let expected =
            crate::local_battle::Player2Options::from_profile(&app.boot.profile_config, true)
                .shift(SourceKeyMode::K7);
        app.select.gauge_auto_shift_option = GaugeAutoShiftConfig::Continue;
        app.select.bottom_shiftable_gauge_option = BottomShiftableGaugeConfig::Normal;
        app.set_session_mode(SessionMode::LocalBattle);
        assert_eq!(app.local_battle.player.shift(SourceKeyMode::K7), expected);
        app.set_session_mode(SessionMode::Normal);
    }
    app.select.select_items = vec![chart_row_with_mode(1, "7K")];
    app.select.selected_index = 0;
    app.sync_selected_play_mode();
    app.execute_select_skin_event(355, -1);
    assert!(app.local_battle_selected());
    assert_eq!(app.select_snapshot().skin_attempt.keys.buttons().index, 3);
    app.select.target_option = TargetOption::RankAaa;
    for action in [77, bmz_render::skin::LR2_BUTTON_BASE + 77] {
        app.execute_select_skin_event(action, 1);
        assert_eq!(app.select.target_option, TargetOption::RankAaa);
        assert_eq!(app.select_snapshot().target, TargetOption::None.as_string());
    }
    for enabled in [true, false] {
        app.execute_select_skin_event(356, 1);
        assert_eq!(app.local_battle.player.auto_scratch, enabled);
        assert_eq!(app.boot.profile_config.play.assist.auto_scratch, enabled);
        assert_eq!(app.select_snapshot().skin_attempt.keys.buttons().auto_scratch, enabled);
    }
    app.execute_select_skin_event(355, 1);
    assert_eq!(app.select.session_mode, SessionMode::Normal);
    app.select.double_option = DoubleOption::Off;
    app.execute_lr2_select_button(56, 1);
    assert_eq!(app.select.session_mode, SessionMode::LocalBattle);
    assert!(app.select_snapshot().local_battle.unwrap().guest);
    // A custom JSON/Lua button can stay visible over the Tab-pinned list.
    app.ui.focused = true;
    app.viewer_waiting = false;
    app.select.select_option_panel = 0;
    app.execute_select_skin_event(-10030, 1);
    let edited = app.local_battle.player.clone();
    assert!(app.toggle_select_ir_battle());
    assert!(app.select.ir_battle.pinned);
    assert!(app.select_snapshot().local_battle.is_none());
    app.execute_select_skin_event(-10023, 1);
    assert!(!app.select.ir_battle.active);
    assert!(!app.select.ir_battle.pinned);
    assert_eq!(app.select.session_mode, SessionMode::LocalBattle);
    let view = app.select_snapshot();
    assert_eq!(
        view.local_battle.as_deref(),
        Some(&edited.snapshot(InputKeyMode::K7, view.auto_scratch))
    );
    app.execute_select_skin_event(-10030, -1);
    let first = (
        app.select.arrange_option,
        app.select.arrange_option_2p,
        app.select.gauge_option,
        app.boot.profile_config.play.assist.auto_scratch,
        app.boot.profile_config.play_mode_config(InputKeyMode::K7),
    );
    let guest = app.local_battle.player.clone();
    for action in [-10022, 43, 41, 51, 58] {
        app.execute_select_skin_event(action, 0);
        assert_eq!(app.local_battle.player, guest, "zero argument for {action}");
    }
    for action in [
        -10022,
        -10030,
        -10031,
        -10032,
        -10033,
        -10034,
        -10035,
        -10036,
        -10037,
        -10038,
        -10039,
        -10040,
        -10041,
        -10042,
        -10043,
        -10044,
        -10045,
        -10046,
        41,
        43,
        51,
        58,
        bmz_render::skin::LR2_BUTTON_BASE + 41,
        bmz_render::skin::LR2_BUTTON_BASE + 43,
        bmz_render::skin::LR2_BUTTON_BASE + 45,
        bmz_render::skin::LR2_BUTTON_BASE + 51,
        bmz_render::skin::LR2_BUTTON_BASE + 58,
    ] {
        app.local_battle.player = guest.clone();
        app.execute_select_skin_event(action, 1);
        assert_ne!(app.local_battle.player, guest, "action {action}");
        let view = app.select_snapshot();
        let player = &app.local_battle.player;
        assert_eq!(view.target, TargetOption::None.as_string());
        assert_eq!(view.arrange_2p, arrange_option_from_profile(player.random).as_str());
        assert_eq!(
            view.local_battle.as_deref(),
            Some(&player.snapshot(InputKeyMode::K7, view.auto_scratch))
        );
        assert_ne!(
            (view.arrange_2p.as_str(), view.local_battle.as_deref()),
            (
                arrange_option_from_profile(guest.random).as_str(),
                Some(&guest.snapshot(InputKeyMode::K7, view.auto_scratch))
            ),
            "view {action}"
        );
        assert_eq!(app.local_battle.player.mode5, guest.mode5);
        assert_eq!(
            first,
            (
                app.select.arrange_option,
                app.select.arrange_option_2p,
                app.select.gauge_option,
                app.boot.profile_config.play.assist.auto_scratch,
                app.boot.profile_config.play_mode_config(InputKeyMode::K7),
            )
        );
    }
    for policy in [FloatingPolicyConfig::Toggle, FloatingPolicyConfig::Locked] {
        let p2 = &mut app.local_battle.player.mode7;
        p2.floating_policy = policy;
        p2.hs_fix = HsFixConfig::MainBpm;
        p2.hispeed = 2.0;
        p2.target_green_number = 300;
        assert!(app.change_player2_option(-10036, 1));
        assert_eq!(app.local_battle.player.mode7.target_green_number, 299);
        assert!(app.change_player2_option(58, -1));
        assert_eq!(app.local_battle.player.mode7.target_green_number, 300);
        assert_eq!(app.local_battle.player.mode7.hispeed, 2.0);
    }
    let mut other = app.boot.profile_config.clone();
    other.id = "opponent".into();
    other.display_name = "Player Two".into();
    other.play.gauge = GaugeTypeConfig::ExHard;
    other.play.random = RandomOptionConfig::Mirror;
    let target = crate::paths::resolve_profile_paths(&data.paths, &other.id).unwrap();
    assert!(crate::config::save::create_profile_config(&target.profile_toml, &other).unwrap());
    app.boot.profile_config.local_battle.player2_profile_id = Some(other.id.clone());
    app.sync_realtime_profile_settings();
    let selected = app.select_snapshot().local_battle.unwrap();
    assert!(!selected.guest);
    assert_eq!(selected.name, "Player Two");
    assert_eq!(selected.skin_text(20710).as_deref(), Some("EX-HARD"));
    let saved_gauge =
        || crate::config::load::load_profile_config(&target.profile_toml).unwrap().play.gauge;
    app.execute_select_skin_event(-10030, 1);
    assert_eq!(app.local_battle.player.gauge, GaugeTypeConfig::Hazard);
    app.save_local_battle_player();
    app.jobs.config_saver.flush();
    assert_eq!(saved_gauge(), GaugeTypeConfig::ExHard);
    app.boot.profile_config.local_battle.save_player2_options = true;
    app.sync_realtime_profile_settings();
    app.save_local_battle_player();
    app.jobs.config_saver.flush();
    assert_eq!(saved_gauge(), GaugeTypeConfig::Hazard);
    app.boot.profile_config.local_battle.save_player2_options = false;
    app.sync_realtime_profile_settings();
    app.select.double_option = DoubleOption::Battle;
    app.boot.profile_config.play.key_mode_conversion = KeyModeConversionConfig::SpToDp;
    let mut start = app.play_start_options();
    assert_eq!(start.arrange_2p, ArrangeOption::Mirror);
    assert!(start.score_save_disabled);
    assert_eq!(start.double_option, DoubleOption::Off);
    assert_eq!(start.key_mode_conversion, KeyModeConversionConfig::Off);
    assert_eq!(app.selected_play_config_key_mode(), Some(InputKeyMode::K7));
    assert!(app.prepare_session_mode_or_show_error(1, &mut start));
    app.select.select_items = vec![chart_row_with_mode(2, "14K")];
    assert!(!app.prepare_session_mode_or_show_error(2, &mut start));
    app.select.arrange_option = ArrangeOption::HRandom;
    app.select.gauge_option = GaugeTypeConfig::Hazard;
    // A guest joining from Result must not inherit temporary CLI settings.
    let baseline =
        crate::local_battle::Player2Options::from_profile(&app.boot.profile_config, true);
    let mut cli = crate::cli::PlayOverrides::default();
    cli.values.insert("arrange".into(), serde_json::json!(RandomOptionConfig::HRandom));
    cli.values.insert("gauge".into(), serde_json::json!(GaugeTypeConfig::Hazard));
    cli.values.insert("arrange-2p".into(), serde_json::json!(RandomOptionConfig::Random));
    app.boot.profile_config.set_cli_play(cli);
    assert_eq!(app.play_start_options().arrange_2p, ArrangeOption::Random);
    app.boot.profile_config.local_battle.player2_profile_id = None;
    app.sync_realtime_profile_settings();
    assert_eq!(app.local_battle.player.random, baseline.random);
    assert_eq!(app.local_battle.player.gauge, baseline.gauge);
    assert_eq!(app.play_start_options().arrange_2p, ArrangeOption::Random);
    // A rejected direct boot stays on Select and must also drop the CLI override.
    let current = app.current_select_play_options();
    app.deferred_boot = Some(DeferredBoot::Chart {
        chart_id: 2,
        replay_slot: None,
        skip_decide: true,
        score_save_disabled: false,
        start_time_us: None,
        bms_random_seed: None,
    });
    app.start_deferred_boot();
    assert!(app.boot.profile_config.cli_play.is_none());
    assert_eq!(app.play_start_options().arrange_2p, arrange_option_from_profile(baseline.random));
    app.set_select_play_options(current);
    app.boot.profile_config.local_battle.player2_profile_id = Some(other.id.clone());
    app.sync_realtime_profile_settings();
    assert_eq!(app.play_start_options().arrange_2p, ArrangeOption::Mirror);
    app.boot.profile_config.local_battle.player2_profile_id = None;
    app.sync_realtime_profile_settings();
    assert!(app.local_battle.player.profile_id.is_none());
    assert_eq!(app.local_battle.player.random, RandomOptionConfig::HRandom);
    assert_eq!(app.local_battle.player.gauge, GaugeTypeConfig::Hazard);
    app.execute_select_skin_event(-10023, 1);
    assert!(app.select_snapshot().local_battle.is_none());
    assert_eq!(app.select.session_mode, SessionMode::Normal);
    let before = app.local_battle.player.clone();
    app.execute_select_skin_event(-10030, 1);
    assert_eq!(app.local_battle.player, before);
    assert_eq!(app.select.double_option, DoubleOption::Battle);
    assert_eq!(app.boot.profile_config.play.key_mode_conversion, KeyModeConversionConfig::SpToDp);
    assert!(!target.score_db.exists());
    assert!(!target.network_db.exists());
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn d_battle_select_preload_and_start_activate_the_dp_profile_slot() {
    use bmz_core::key_mode::InputKeyMode;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        maintenance_tx,
        None,
    )
    .unwrap();
    app.viewer_mode = false;
    // Distinct HS-FIX and duration values show which slot each step uses.
    let slots = [
        (InputKeyMode::K5, HsFixConfig::StartBpm, 450),
        (InputKeyMode::K7, HsFixConfig::MinBpm, 472),
        (InputKeyMode::K10, HsFixConfig::MaxBpm, 417),
        (InputKeyMode::K14, HsFixConfig::MainBpm, 400),
    ];
    for (mode, hs_fix, duration_ms) in slots {
        app.boot.profile_config.activate_play_mode(mode);
        app.boot.profile_config.play.hs_fix = hs_fix;
        app.boot.profile_config.lane.target_green_number =
            crate::config::play::green_number_from_duration_ms(duration_ms);
        if mode == InputKeyMode::K7 {
            app.boot.profile_config.play.lane_effect = LaneEffectConfig::HiddenSudden;
            let lane = &mut app.boot.profile_config.lane;
            lane.floating_policy = FloatingPolicyConfig::Locked;
            lane.sudden = 224;
            lane.lift = 136;
            lane.lift_enabled = true;
            lane.hidden = 150;
        }
        app.boot.profile_config.sync_active_play_mode();
    }
    let slot_settings =
        |mode: InputKeyMode| slots.iter().find(|(slot, _, _)| *slot == mode).unwrap();
    let assert_slot = |app: &WinitApp, mode: InputKeyMode, context: &str| {
        assert_eq!(app.boot.profile_config.active_play_mode, mode, "{context}");
        assert_eq!(app.boot.profile_config.play.hs_fix, slot_settings(mode).1, "{context}");
        assert_eq!(app.select.hs_fix_option, hs_fix_option_from_profile(slot_settings(mode).1));
    };
    app.select.select_items = vec![
        chart_row_with_mode(1, "7K"),
        chart_row_with_mode(2, "5K"),
        chart_row_with_mode(3, "14K"),
    ];
    for (index, expected) in [(0, 472), (2, 400), (0, 472)] {
        app.select.selected_index = index;
        assert_eq!(app.select_snapshot().note_display_duration_ms, Some(expected));
    }

    for (index, source, doubled) in
        [(0, InputKeyMode::K7, InputKeyMode::K14), (1, InputKeyMode::K5, InputKeyMode::K10)]
    {
        let chart_id = index as i64 + 1;
        app.select.selected_index = index;
        for (session, double, expected) in [
            (SessionMode::Normal, DoubleOption::Battle, doubled),
            (SessionMode::Normal, DoubleOption::BattleAutoScratch, doubled),
            (SessionMode::Normal, DoubleOption::Off, source),
            (SessionMode::GBattle, DoubleOption::Battle, source),
        ] {
            let context = format!("{source:?} {session:?} {double:?}");
            app.set_session_mode(session);
            app.select.double_option = double;

            // Select: the slot follows the selected double option.
            assert_eq!(app.selected_play_config_key_mode(), Some(expected), "{context}");
            app.sync_selected_play_mode();
            assert_eq!(app.boot.profile_config.active_play_mode, expected, "{context}");

            // Leave the other slot active, so Decide and Play must resolve their own mode.
            let other = if expected == source { doubled } else { source };
            app.boot.profile_config.activate_play_mode(other);
            let mut options = app.play_start_options();
            assert_eq!(options.double_option, double, "{context}");
            app.normalize_key_mode_conversion_options(chart_id, &mut options);
            assert_eq!(app.play_skin_key_mode_for_chart(chart_id, &options), expected, "{context}");

            let chart = app.selected_chart_row().unwrap().chart.clone().unwrap();
            app.begin_decide_for_chart_with_snapshot(
                chart_id,
                options.clone(),
                RenderSnapshot::default(),
                None,
                Some(chart),
                DecideLaunch::Play,
            );
            let AppSceneSnapshot::Decide(snapshot) = app.scene_snapshot() else {
                panic!("expected Decide for {context}");
            };
            let request = app.skin.skin_pipeline.screen_request(SkinKind::Decide).unwrap();
            let attempt = snapshot.skin_attempt;
            for (button, value) in [
                (355, i32::from(attempt.keys.buttons().index)),
                (356, i32::from(attempt.keys.buttons().auto_scratch)),
                (360, i32::from(attempt.keys.buttons().pattern)),
                (361, i32::from(attempt.keys.buttons().scratch_type)),
            ] {
                assert_eq!(request.runtime_state.event_index_values[&button], value, "{context}");
            }
            assert_eq!(
                snapshot.note_display_duration_ms,
                slot_settings(expected).2 as i32,
                "{context}"
            );
            assert_eq!(app.boot.profile_config.active_play_mode, other, "{context}");
            app.play.pending_decide = None;
            app.invalidate_play_preload();

            let input_mode = app.planned_key_modes_for_chart(chart_id, &options).input();
            assert_eq!(input_mode, expected);
            app.activate_play_start_key_mode(input_mode, &mut options);
            assert_slot(&app, expected, &context);
            assert_eq!(options.hs_fix, app.select.hs_fix_option, "{context}");
        }
    }
    app.set_session_mode(SessionMode::Normal);
    app.select.double_option = DoubleOption::Battle;
    let mut mixed = select_course_row(2, 2);
    mixed.common_key_mode = None;
    let mut unresolved = select_chart_row(7);
    unresolved.chart = None;
    for item in [
        SelectItem::Course(mixed),
        SelectItem::Chart(unresolved),
        chart_row_with_mode(8, "unknown"),
        chart_row_with_mode(9, "14K"),
    ] {
        app.select.select_items = vec![item];
        app.select.selected_index = 0;
        let keys = app.select_snapshot().skin_attempt.keys;
        let source = app
            .selected_chart_row()
            .and_then(|row| row.chart.as_ref())
            .and_then(|chart| chart.source_key_mode());
        assert_eq!(keys.source_key_mode(), source);
        assert_eq!(keys.effective_key_mode(), source.map(|mode| mode.raw()));
        assert_eq!(keys.buttons().index, 2, "button 355 still shows the saved setting");
        let expected = match app.select.select_items.first() {
            Some(SelectItem::Course(_)) => None,
            _ if source.is_some() => Some(InputKeyMode::K14),
            _ => Some(InputKeyMode::K7),
        };
        assert_eq!(app.selected_play_config_key_mode(), expected);
        assert_eq!(app.detail_options_mode(), expected.unwrap_or(InputKeyMode::K7));
        for panel in [0, 2, 0] {
            app.select.select_option_panel = panel;
            app.sync_selected_play_mode();
            if let Some(mode) = expected {
                assert_slot(&app, mode, "opening the detail panel does not switch slots");
            }
        }
    }
}
