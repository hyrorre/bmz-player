use super::*;
use crate::screens::play_finish::FinishResultMode;
use bmz_gameplay::input::backend::DeviceTimestamp;
use winit::platform::windows::EventLoopBuilderExtWindows;

fn enter_result(app: &mut WinitApp, chart_id: i64) {
    app.clear_pending_play_start();
    app.result.finished_play = Some(debug_boot_finished_play_session());
    app.result.finished_play.as_mut().unwrap().applied_arrange.seed = Some(42);
    app.result.finished_play.as_mut().unwrap().applied_arrange.arrange = ArrangeOption::Random;
    // A replay recorded before thresholds were stored: SAME must keep it.
    app.result.finished_play.as_mut().unwrap().applied_arrange.h_random_threshold_ms = None;
    app.play.last_started_chart_id = Some(chart_id);
    app.result.result_exit = None;
    app.result.result_key5_held = false;
    app.result.result_key7_held = false;
    app.result.result_scene_started_at = Instant::now() - Duration::from_secs(2);
    crate::skin_loader::set_decoded_skin_context(
        &mut app.renderer,
        SkinKind::Result,
        default_skin_manifest(),
        serde_json::from_value(serde_json::json!({
            "type": 7, "input": 0, "scene": 0, "fadeout": 3000,
            "destination": [{"id": "fade", "timer": 2,
                "dst": [{"time": 0}, {"time": 1000}]}]
        }))
        .unwrap(),
        None,
        vec![],
        false,
    );
}

fn control_event(app: &mut WinitApp, control: PhysicalControl, pressed: bool) {
    let event = match &control {
        PhysicalControl::KeyboardKey(name) => ControlInputEvent::keyboard_parts(
            PhysicalKey::Code(match name.as_str() {
                "C" => KeyCode::KeyC,
                "V" => KeyCode::KeyV,
                _ => unreachable!(),
            }),
            if pressed { ElementState::Pressed } else { ElementState::Released },
            false,
        ),
        PhysicalControl::GamepadButton(name) => {
            ControlInputEvent::gamepad_button(&crate::input::gamepad::GamepadButtonEvent {
                name: name.clone(),
                device_id: DeviceId(16),
                pressed,
                timestamp: DeviceTimestamp::MonotonicNs(0),
                synthesized_analog_axis: false,
            })
        }
        _ => unreachable!(),
    };
    app.input.track_control(&event);
    app.sync_result_lane_holds_from_pressed_controls();
}

fn with_result_app(test: impl FnOnce(Box<WinitApp>, i64, &std::path::Path)) {
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut boot, path, _) = super::super::boot_chart::registered_charts(&data);
    boot.app_config.input.gamepad_enabled = false;
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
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
    app.renderer
        .attach_offscreen(bmz_render::renderer::SurfaceSize { width: 32, height: 32 })
        .unwrap();
    app.viewer_mode = false;
    app.viewer_waiting = false;
    test(app, chart_id, &path);
}

fn finish_replay_fixture(
    app: &mut WinitApp,
    path: &std::path::Path,
    played_at: i64,
    finish_mode: FinishResultMode,
) -> FinishedPlaySession {
    use crate::screens::play_finish::{
        FinishSessionResultRequest, finish_session_result, fixture_finished_session,
    };
    use bmz_core::input::{InputDeviceKind, InputEvent, InputKind, InputSource};

    let mut session = fixture_finished_session();
    session.chart = Arc::new(bmz_chart::import::import_chart(path, Some(1), false).unwrap().chart);
    session.replay_recorder.record(InputEvent {
        lane: Lane::Key1,
        kind: InputKind::Press,
        time: bmz_core::time::TimeUs(10),
        source: InputSource::Human,
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    });
    let key = crate::storage::score_db::ScoreKey::new(
        session.chart.identity.file_sha256,
        crate::ln_policy::LnScorePolicy::ForceLn,
    );
    app.boot.profile_config.replay.auto_save = false;
    finish_session_result(
        &mut app.boot.score_db,
        &mut app.boot.network_db,
        FinishSessionResultRequest {
            profile_paths: &app.boot.profile_paths,
            replay_config: &app.boot.profile_config.replay,
            ir_config: &Default::default(),
            session: &session,
            played_at,
            applied_arrange: &Default::default(),
            source_ln_profile: crate::ln_policy::ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            target_ex_score: None,
            score_key: key,
            practice_mode: false,
            finish_mode,
        },
    )
    .unwrap()
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn result_replay_digits_and_skin_save_with_auto_save_off() {
    with_result_app(|mut app, chart_id, path| {
        enter_result(&mut app, chart_id);
        let finished = finish_replay_fixture(&mut app, path, 1234, FinishResultMode::Normal);
        let key = crate::storage::score_db::ScoreKey::new(
            finished.result.chart_sha256,
            finished.ln_policy,
        );
        let id = finished.stored.score_history_id;
        app.result.finished_play = Some(finished);
        let press = |app: &mut WinitApp, code: KeyCode, repeat| {
            let control = physical_key_to_control(PhysicalKey::Code(code)).unwrap();
            app.route_finished_play_keyboard(&app.test_input(&control, true, repeat), false);
        };
        assert!(app.result_input_ready());
        press(&mut app, KeyCode::Digit1, true);
        assert!(app.boot.score_db.replay_path_for_history(id).unwrap().is_none());
        app.boot
            .score_db
            .conn()
            .execute_batch(
                "CREATE TRIGGER block_slot BEFORE INSERT ON replay_slots
             BEGIN SELECT RAISE(ABORT, 'test save failure'); END;",
            )
            .unwrap();
        press(&mut app, KeyCode::Digit1, false);
        let text = Localizer::new(app.boot.profile_config.ui.locale());
        assert_eq!(
            app.build_overlay_snapshot(None).system_message,
            text.text("toast-result-replay-slot-save-failed")
        );
        let AppSceneSnapshot::Result(snapshot) = app.scene_snapshot() else { panic!() };
        assert!(!snapshot.replay_saved);
        assert_eq!(snapshot.saved_replay_slots, [false; 4]);
        app.boot.score_db.conn().execute_batch("DROP TRIGGER block_slot").unwrap();
        for code in [KeyCode::Digit1, KeyCode::Numpad2, KeyCode::Digit3] {
            press(&mut app, code, false);
        }
        app.execute_result_skin_event(318);
        let mut args = FluentArgs::new();
        args.set("slot", 4);
        assert_eq!(
            app.build_overlay_snapshot(None).system_message,
            text.format("toast-result-replay-slot-saved", &args)
        );
        let AppSceneSnapshot::Result(snapshot) = app.scene_snapshot() else { panic!() };
        assert!(snapshot.replay_saved);
        assert_eq!(snapshot.saved_replay_slots, [true; 4]);
        assert_eq!(snapshot.replay_slots, [true; 4]);
        let path = app.boot.score_db.replay_path_for_history(id).unwrap().unwrap();
        for slot in app.boot.score_db.replay_slots_for_chart(key).unwrap() {
            assert_eq!(slot.unwrap().replay_path, path);
        }
        let file = crate::storage::replay::load_replay_for_chart(
            &app.boot.profile_paths.root_dir.join(path),
            key.chart_sha256,
        )
        .unwrap();
        assert_eq!(file.events.len(), 1);
        assert_eq!(file.events[0].time, bmz_core::time::TimeUs(10));
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn course_replay_manual_save_after_the_last_stage_uses_the_same_history_file() {
    use crate::app::tests::{course_sources::course_definition, course_transitions::active_course};

    with_result_app(|mut app, chart_id, path| {
        enter_result(&mut app, chart_id);
        let first = finish_replay_fixture(&mut app, path, 100, FinishResultMode::CourseStage);
        let last = finish_replay_fixture(&mut app, path, 200, FinishResultMode::CourseStage);
        let first_id = first.stored.score_history_id;
        let last_id = last.stored.score_history_id;
        let definition = course_definition(chart_id, first.result.chart_sha256);
        let course_id = app.boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
        let mut course = active_course(course_id, &definition, 1);
        course.entry_results[0].finished = first;
        app.play.active_course = Some(course);
        app.prepare_terminal_course_finish(chart_id, &last);
        assert!(app.result.prepared_course_finish.is_some());
        app.advance_course_after_finish(last);
        assert!(app.is_course_intermediate_result());
        assert!(app.boot.score_db.replay_path_for_history(last_id).unwrap().is_none());
        app.execute_result_skin_event(19);
        let last_path = app.boot.score_db.replay_path_for_history(last_id).unwrap().unwrap();
        app.finish_course_after_intermediate_result();
        let course = app.result.finished_course.as_ref().unwrap();
        let id = course.course_score_id.unwrap();
        assert_eq!(course.saved_replay_slots, [false; 4]);
        assert!(app.boot.score_db.replay_path_for_history(first_id).unwrap().is_none());
        let AppSceneSnapshot::Result(snapshot) = app.scene_snapshot() else { panic!() };
        assert!(!snapshot.replay_saved);
        app.execute_result_skin_event(316);
        let AppSceneSnapshot::Result(snapshot) = app.scene_snapshot() else { panic!() };
        assert!(snapshot.replay_saved);
        assert_eq!(snapshot.saved_replay_slots, [false, true, false, false]);
        let files = app.boot.score_db.list_course_replays(id).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[1].replay_path, last_path);
        assert_ne!(files[0].replay_path, last_path);
        assert_eq!(app.boot.score_db.recent_history(10, 0).unwrap().len(), 2);
        assert_eq!(std::fs::read_dir(&app.boot.profile_paths.replay_dir).unwrap().count(), 2);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn result_rule_controls_cycle_only_comparisons_and_preserve_replay_digits() {
    use crate::screens::play_finish::ComparisonResult;
    use crate::screens::result_model::ResultLaneDetails;
    use bmz_gameplay::rule::RuleMode;
    with_result_app(|mut app, chart_id, path| {
        enter_result(&mut app, chart_id);
        let key4 = PhysicalControl::KeyboardKey("D".into());
        assert!(app.handle_result_control(&app.test_input(&key4, true, false)));
        assert!(app.result.result_exit.is_some());

        enter_result(&mut app, chart_id);
        let play = app.result.finished_play.as_mut().unwrap();
        play.rule_mode = RuleMode::Beatoraja;
        let chart = bmz_chart::import::import_chart(path, Some(1), false).unwrap().chart;
        let lanes = ResultLaneDetails::new(
            &chart,
            &play.result,
            &play.applied_arrange,
            play.summary.key_mode,
            &[false; bmz_core::lane::LANE_COUNT],
        );
        let mut summary = play.summary.clone();
        summary.ex_score = 17;
        summary.skin_attempt.display_rule_index =
            Some(crate::skin_extension::rule_mode_index(RuleMode::Dx));
        play.comparisons.push(ComparisonResult {
            rule: RuleMode::Dx,
            summary,
            lanes,
            interrupted: false,
        });
        assert!(app.build_overlay_snapshot(None).system_message.is_empty());
        let primary_lua = app.result_lua_runtime_state(ResultSkinSlot::Normal, false, None);
        assert_eq!(primary_lua.text_values[&1987], "beatoraja");
        app.show_left_overlay_toast("REPLAY 4");
        let f7 = PhysicalControl::KeyboardKey("F7".into());
        assert!(app.handle_result_control(&app.test_input(&f7, true, false)));
        assert_eq!(app.current_result_summary().unwrap().ex_score, 17);
        let message = app.build_overlay_snapshot(None).system_message;
        assert!(message.starts_with("DX · "));
        assert!(message.ends_with(" | REPLAY 4"));
        app.smoke.left_overlay_toast = None;
        assert!(app.build_overlay_snapshot(None).system_message.starts_with("DX · "));
        let lua = app.result_lua_runtime_state(ResultSkinSlot::Normal, false, None);
        assert_eq!(lua.number_values[&1987], 2);
        assert_eq!(lua.event_index_values[&1987], 2);
        assert_eq!(lua.text_values[&1987], "DX");
        for option in 1988..=1990 {
            assert_eq!(lua.option_values[&option], option == 1990);
            assert_eq!(lua.option_values[&-option], option != 1990);
        }
        assert_eq!(lua.text_values[&bmz_render::skin::STRING_PRIMARY_SCORING_RULE], "beatoraja");
        assert_eq!(lua.text_values[&bmz_render::skin::STRING_DISPLAY_SCORING_RULE], "DX");
        assert_eq!(
            lua.text_values[&bmz_render::skin::STRING_CONFIGURED_PRIMARY_SCORING_RULE],
            "beatoraja"
        );
        assert!(
            lua.text_values[&bmz_render::skin::STRING_SCORING_RULE].starts_with("Secondary: DX / ")
        );
        assert_eq!(
            lua.text_values[&bmz_render::skin::STRING_PRIMARY_SCORING_DETAILS],
            "beatoraja → beatoraja"
        );
        assert!(!app.current_result_score_save_enabled());
        for digit in [KeyCode::Digit4, KeyCode::Numpad4] {
            let control = physical_key_to_control(PhysicalKey::Code(digit)).unwrap();
            let input = app.test_input(&control, true, false);
            assert!(!app.handle_result_control(&input));
            assert_eq!(digit_to_replay_slot(input.scene()), Some(3));
        }
        for (pressed, repeat) in [(true, true), (false, false)] {
            assert!(app.handle_result_control(&app.test_input(&key4, pressed, repeat)));
            assert_eq!(app.result.finished_play.as_ref().unwrap().display_index, 1);
        }
        // Expire the notice while this Result is still active.
        app.result.result_scene_started_at = Instant::now() - Duration::from_secs(10);
        app.result.result_rule_switched_at = Some(Instant::now() - LEFT_OVERLAY_TOAST_DURATION);
        assert!(app.build_overlay_snapshot(None).system_message.is_empty());
        assert_eq!(app.current_result_summary().unwrap().ex_score, 17);
        let pad4 = PhysicalControl::GamepadButton("Button4".into());
        assert!(app.handle_result_control(&app.test_input(&pad4, true, false)));
        assert_eq!(app.result.finished_play.as_ref().unwrap().display_index, 0);
        assert!(app.build_overlay_snapshot(None).system_message.starts_with("beatoraja · "));
        assert!(app.handle_result_control(&app.test_input(&key4, true, false)));
        let graph_type = app.result.result_gauge_graph_type;
        let pad6 = PhysicalControl::GamepadButton("Button6".into());
        assert!(app.handle_result_control(&app.test_input(&pad6, true, false)));
        assert_ne!(app.result.result_gauge_graph_type, graph_type);
        let changed = app.result_lua_runtime_state(ResultSkinSlot::Normal, false, None);
        assert_ne!(
            changed.text_values[&bmz_render::skin::STRING_SCORING_RULE],
            lua.text_values[&bmz_render::skin::STRING_SCORING_RULE]
        );
        assert_eq!(app.result.finished_play.as_ref().unwrap().display_index, 1);
        assert!(app.result.result_exit.is_none());
        use crate::config::key_config::{KeyBindingSlot, KeyBindingTarget, apply_play_binding};
        use crate::config::profile_config::LaneConfig;
        for (lane, key) in [(LaneConfig::Key4, "4"), (LaneConfig::Key6, "2")] {
            apply_play_binding(
                &mut app.boot.profile_config.input,
                KeyMode::K7,
                KeyBindingTarget::Key { lane, slot: KeyBindingSlot::KeyboardPrimary },
                key,
            )
            .unwrap();
        }
        app.test_apply_input_config();
        let four = app.test_input(&PhysicalControl::KeyboardKey("4".into()), true, false);
        assert_eq!(four.scene().ui_lane(), Some(Lane::Key4));
        assert!(!app.handle_result_control(&four));
        assert_eq!(digit_to_replay_slot(four.scene()), Some(3));
        let two = app.test_input(&PhysicalControl::KeyboardKey("2".into()), true, false);
        assert_eq!(two.scene().ui_lane(), Some(Lane::Key6));
        let graph = app.result.result_gauge_graph_type;
        assert!(app.handle_result_control(&two));
        assert_ne!(app.result.result_gauge_graph_type, graph);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn local_battle_result_retries_discard_incompatible_arrangements_and_persistence() {
    with_result_app(|mut app, chart_id, path| {
        enter_result(&mut app, chart_id);
        app.select.arrange_option = ArrangeOption::Normal;
        app.set_session_mode(SessionMode::Normal);
        for next in [SessionMode::LocalBattle, SessionMode::Normal] {
            let was_local = app.select.session_mode == SessionMode::LocalBattle;
            app.result.last_play_session_mode = app.select.session_mode;
            let old = &mut app.result.finished_play.as_mut().unwrap().applied_arrange;
            old.arrange = ArrangeOption::Random;
            old.double_option = if was_local { DoubleOption::Off } else { DoubleOption::Battle };
            old.key_mode_conversion = if was_local {
                KeyModeConversionConfig::Off
            } else {
                KeyModeConversionConfig::SpToDp
            };
            app.play.play_media_cache = Some(PlayMediaCache {
                chart_id,
                prepared_chart: None,
                chart_normalization_gain: 0.75,
                bga_frames: Default::default(),
                bga_animations: Default::default(),
                bga_assets: Vec::new(),
                video_bga_decoders: Default::default(),
            });
            let before = ProfileSettingsSnapshot::capture(&app.boot.profile_config);
            app.boot.profile_config.play.session_mode = Some(next);
            app.apply_profile_settings_changes(&before, None);
            assert!(app.play.play_media_cache.is_none());
            for options in [
                app.result_retry_same_arrange_options(),
                app.result_retry_different_arrange_options(),
            ] {
                assert_eq!(options.arrange, ArrangeOption::Normal);
                assert_eq!(options.double_option, DoubleOption::Off);
                assert_eq!(options.key_mode_conversion, KeyModeConversionConfig::Off);
                assert_eq!(options.score_save_disabled, !was_local);
                assert_eq!(options.local_battle.is_some(), !was_local);
            }
            if !was_local {
                let err = app.try_start_course_with_arrange(-1, Vec::new(), false).unwrap_err();
                assert_eq!(
                    err.to_string(),
                    Localizer::new(app.boot.profile_config.ui.locale())
                        .text("toast-local-battle-unavailable")
                );
            }
        }

        // A same-layout retry must restore the scratch after an F1 change.
        let battle = path.with_file_name("scratch.bms");
        std::fs::write(
            &battle,
            "#TITLE Battle\n#BPM 120\n#WAV01 sample.wav\n#00116:01\n#00219:01\n",
        )
        .unwrap();
        crate::storage::scan::scan_song_roots(
            &mut app.boot.library_db,
            &app.boot.app_config.songs.roots,
            &app.boot.app_config.scan,
            2,
            false,
        )
        .unwrap();
        let id = app.boot.library_db.chart_id_by_chart_file_path(&battle).unwrap().unwrap();
        enter_result(&mut app, id);
        app.set_session_mode(SessionMode::LocalBattle);
        app.result.last_play_session_mode = SessionMode::LocalBattle;
        app.boot.profile_config.play.assist.auto_scratch = true;
        app.local_battle.player.auto_scratch = false;
        let prepare = |app: &WinitApp, start| {
            let options = crate::screens::play_start::play_session_options_from_start(
                &app.play_session_app_config(),
                start,
            );
            crate::screens::play_session::prepare_play_chart(
                &app.boot.library_db,
                id,
                &options,
                false,
            )
            .unwrap()
        };
        let prepared = prepare(&app, app.play_start_options());
        assert_eq!(prepared.chart.total_notes, 1);
        assert_eq!(prepared.opponent_chart.as_ref().unwrap().total_notes, 2);
        let seed = prepared.applied_arrange.seed;
        app.result.finished_play.as_mut().unwrap().applied_arrange =
            prepared.applied_arrange.clone();
        app.play.play_media_cache = Some(PlayMediaCache {
            chart_id: id,
            prepared_chart: Some(prepared),
            chart_normalization_gain: 0.75,
            bga_frames: Default::default(),
            bga_animations: Default::default(),
            bga_assets: Vec::new(),
            video_bga_decoders: Default::default(),
        });
        let before = ProfileSettingsSnapshot::capture(&app.boot.profile_config);
        app.boot.profile_config.play.assist.auto_scratch = false;
        app.apply_profile_settings_changes(&before, None);
        assert!(app.play.play_media_cache.as_ref().unwrap().prepared_chart.is_none());
        let again = prepare(&app, app.result_retry_same_arrange_options());
        assert_eq!(again.applied_arrange.seed, seed);
        assert_eq!(again.chart.total_notes, 2);
        assert_eq!(again.opponent_chart.unwrap().total_notes, 2);
        assert!(again.chart.bgm_events.is_empty());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn result_rule_settings_keep_same_song_retry_media() {
    with_result_app(|mut app, chart_id, _| {
        app.play.play_media_cache = Some(PlayMediaCache {
            chart_id,
            prepared_chart: None,
            chart_normalization_gain: 0.75,
            bga_frames: Default::default(),
            bga_animations: Default::default(),
            bga_assets: Vec::new(),
            video_bga_decoders: Default::default(),
        });
        for primary_change in [false, true] {
            let before = ProfileSettingsSnapshot::capture(&app.boot.profile_config);
            let generation = app.play.play_preload_generation;
            if primary_change {
                app.boot.profile_config.play.set_primary_rule(RuleMode::Dx);
            } else {
                app.boot.profile_config.play.additional_rules.push(RuleMode::Dx);
            }
            app.apply_profile_settings_changes(&before, None);
            assert_ne!(app.play.play_preload_generation, generation);
            assert_eq!(app.play.play_media_cache.as_ref().unwrap().chart_normalization_gain, 0.75);
        }
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn result_retry_uses_holds_at_exit_after_taps_skips_and_physical_resets() {
    with_result_app(|app, chart_id, _| check_retry_holds(app, chart_id));
}

fn check_retry_holds(mut app: Box<WinitApp>, chart_id: i64) {
    for control in [
        PhysicalControl::KeyboardKey("C".into()),
        PhysicalControl::KeyboardKey("V".into()),
        PhysicalControl::GamepadButton("Button5".into()),
        PhysicalControl::GamepadButton("Button7".into()),
    ] {
        enter_result(&mut app, chart_id);
        control_event(&mut app, control.clone(), true);
        assert!({
            let input = app.test_input(&control, true, false);
            app.handle_result_control(&input)
        });
        assert_eq!(app.result.result_exit.as_ref().unwrap().action, ResultExitAction::HeldLanes);
        app.advance_result_exit();
        assert!(app.result.finished_play.is_some(), "press must wait for the fadeout");
        assert!(app.play.pending_play_start.is_none());
        control_event(&mut app, control.clone(), false);
        app.result.result_exit.as_mut().unwrap().started_at =
            Instant::now() - Duration::from_secs(60);
        app.advance_result_exit();
        assert!(app.result.finished_play.is_none(), "tap leaves without retry");
        assert!(app.play.pending_play_start.is_none());

        enter_result(&mut app, chart_id);
        app.apply_result_action(ResultAction::Leave, false);
        control_event(&mut app, control.clone(), true);
        assert!({
            let input = app.test_input(&control, true, false);
            app.request_result_exit_skip_for_control(&input)
        });
        let exit = app.result.result_exit.as_mut().unwrap();
        assert!(exit.skip_requested, "Key5/7 must skip like Key1/3");
        exit.started_at = Instant::now() - Duration::from_secs(60);
        app.advance_result_exit();
        assert!(app.result.result_exit.as_ref().unwrap().skip_final_frame_held);
        control_event(&mut app, control.clone(), false);
        app.advance_result_exit();
        assert!(app.result.finished_play.is_none(), "release on the final frame cancels retry");
        assert!(app.play.pending_play_start.is_none());
    }

    for held in [vec!["C"], vec!["V"], vec!["C", "V"]] {
        enter_result(&mut app, chart_id);
        app.apply_result_action(ResultAction::Leave, false);
        for name in &held {
            control_event(&mut app, PhysicalControl::KeyboardKey((*name).into()), true);
        }
        app.sync_result_lane_holds_from_pressed_controls();
        let mode =
            result_action_for_held_lanes(app.result.result_key5_held, app.result.result_key7_held)
                .unwrap();
        assert_eq!(
            mode,
            if held.contains(&"V") {
                ResultRetryMode::SameArrange
            } else {
                ResultRetryMode::DifferentArrange
            },
        );
        let retry_options = match mode {
            ResultRetryMode::SameArrange => app.result_retry_same_arrange_options(),
            ResultRetryMode::DifferentArrange => app.result_retry_different_arrange_options(),
        };
        if mode == ResultRetryMode::SameArrange {
            assert_eq!(retry_options.arrange_seed, Some(42));
            assert_eq!(retry_options.h_random_threshold_ms, None);
        } else {
            assert_eq!(
                retry_options.h_random_threshold_ms,
                Some(crate::screens::play_session::DEFAULT_H_RANDOM_THRESHOLD_MS)
            );
        }
        let preload_generation = app.play.play_preload_generation;
        app.result.result_exit.as_mut().unwrap().started_at =
            Instant::now() - Duration::from_secs(60);
        app.advance_result_exit();
        assert!(app.result.finished_play.is_none());
        // The isolated app has no audio output. Verify that retry launches a
        // new preload even if an immediately completed worker then fails to open audio.
        assert!(
            app.play.play_preload_generation > preload_generation,
            "{held:?} must retry rather than return directly to Select",
        );
        for name in held {
            control_event(&mut app, PhysicalControl::KeyboardKey(name.into()), false);
        }
    }

    enter_result(&mut app, chart_id);
    control_event(&mut app, PhysicalControl::KeyboardKey("C".into()), true);
    control_event(&mut app, PhysicalControl::GamepadButton("Button5".into()), true);
    control_event(&mut app, PhysicalControl::KeyboardKey("C".into()), false);
    app.sync_result_lane_holds_from_pressed_controls();
    assert!(app.result.result_key5_held, "another physical binding still holds Key5");
    // A backend resync/focus loss does not dispatch ordinary result release events.
    app.input.handle_focus_lost();
    app.begin_result_exit(ResultExitAction::Leave);
    app.result.result_exit.as_mut().unwrap().started_at = Instant::now() - Duration::from_secs(60);
    app.advance_result_exit();
    assert!(app.result.finished_play.is_none(), "stale hold must not retry after focus loss");
    assert!(app.play.pending_play_start.is_none());
}
