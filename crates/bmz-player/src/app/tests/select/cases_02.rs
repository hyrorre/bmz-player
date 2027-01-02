use super::*;
use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};

#[test]
fn video_export_snapshot_copies_select_options_without_changing_the_active_profile() {
    let mut profile = crate::config::profile_config::ProfileConfig::new_default("test", "Test", 0);
    profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K14);
    profile.lane.hispeed = 3.5;
    let mut options = select_play_options_from_profile(&profile.play);
    options.arrange = ArrangeOption::Mirror;
    options.arrange_2p = ArrangeOption::Random;
    options.gauge = GaugeTypeConfig::Hard;
    options.double_option = DoubleOption::Battle;
    options.hs_fix = HsFixOption::MainBpm;
    let snapshot = select_video_export_profile(
        &profile,
        Some(SourceKeyMode::K7),
        Some(InputKeyMode::K14),
        options,
    );
    let queued =
        crate::ui::chart_tools::VideoExportPanel::snapshot(snapshot, [0; 32], None).unwrap();
    let mut snapshot: crate::config::profile_config::ProfileConfig =
        toml::from_str(&queued.profile_toml).unwrap();
    assert_eq!(
        snapshot.play_mode_config(InputKeyMode::K7).hs_fix,
        profile.play_mode_config(InputKeyMode::K7).hs_fix
    );
    snapshot.activate_chart_modes(SourceKeyMode::K7, InputKeyMode::K14);
    assert_eq!(select_play_options_from_profile(&snapshot.play), options);
    assert_eq!(snapshot.play_mode_config(InputKeyMode::K14).hispeed, 3.5);
    assert_eq!(snapshot.play.hs_fix, crate::config::profile_config::HsFixConfig::MainBpm);
    assert_ne!(select_play_options_from_profile(&profile.play), options);
}

#[test]
fn queued_replay_keeps_native_hs_fix_when_the_selected_conversion_is_disabled() {
    use crate::config::profile_config::{
        HsFixConfig, KeyModeConversionConfig, ProfileConfig, SevenToNineRuleMode,
    };
    use crate::ui::chart_tools::VideoExportPanel;

    let mut profile = ProfileConfig::new_default("test", "Test", 0);
    profile.play.key_mode_conversion = KeyModeConversionConfig::SevenToNine;
    profile.play.seven_to_nine_rule_mode = SevenToNineRuleMode::Keys9;
    profile.play.hs_fix = HsFixConfig::StartBpm;
    profile.lane.hispeed = 3.0;
    profile.activate_chart_modes(SourceKeyMode::K7, InputKeyMode::K9);
    profile.play.hs_fix = HsFixConfig::MainBpm;
    let mut options = select_play_options_from_profile(&profile.play);
    options.hs_fix = HsFixOption::MaxBpm;
    let snapshot = select_video_export_profile(
        &profile,
        Some(SourceKeyMode::K7),
        Some(InputKeyMode::K9),
        options,
    );
    let queued = VideoExportPanel::snapshot(snapshot, [0; 32], None).unwrap();
    let restored: ProfileConfig = toml::from_str(&queued.profile_toml).unwrap();
    // A native replay disables the selected 9K-rule conversion. Both the
    // original slot and the 9K edit must reach the worker independently.
    assert_eq!(restored.play_mode_config(InputKeyMode::K7).hs_fix, HsFixConfig::StartBpm);
    assert_eq!(restored.play_mode_config(InputKeyMode::K7).hispeed, 3.0);
    assert_eq!(restored.play_mode_config(InputKeyMode::K9).hs_fix, HsFixConfig::MaxBpm);
    assert_eq!(profile.play.hs_fix, HsFixConfig::MainBpm);
}

#[test]
fn video_export_shortcut_is_opt_in_and_ignores_repeat() {
    let mut input = crate::config::play_input::default_profile_input();
    let key = PhysicalKey::Code(KeyCode::F7);
    let keys = SceneInputResolver::from_profile(&input);
    assert_ne!(
        select_action(key, ElementState::Pressed, false, &keys),
        Some(SelectAction::ExportVideo)
    );
    input.ui.bindings.push(crate::config::profile_config::BindingConfigEntry {
        device: "keyboard".into(),
        control: "F7".into(),
        action: Some(InputActionConfig::SelectExportVideo),
        lane: None,
        keyboard_slot: None,
        scratch: None,
    });
    let keys = SceneInputResolver::from_profile(&input);
    assert_eq!(
        select_action(key, ElementState::Pressed, false, &keys),
        Some(SelectAction::ExportVideo)
    );
    assert_eq!(select_action(key, ElementState::Pressed, true, &keys), None);
}

#[test]
fn select_control_action_does_not_hardcode_button2_as_back() {
    let mut input = crate::config::play_input::default_profile_input();
    let play7 = input.play.get_mut(KeyMode::K7.play_map_key()).expect("7K bindings");
    for entry in &mut play7.bindings {
        if entry.device == "gamepad" && entry.control == "Button2" {
            entry.lane = Some(LaneConfig::Key3);
        }
    }
    let keys = SceneInputResolver::from_profile(&input);

    assert!(resolve_named(&keys, "Button2").is_enter());
    assert_eq!(select_control_action("Button2", &keys), Some(SelectAction::EnterOrPlay));
    assert_eq!(select_control_action("Button1", &keys), Some(SelectAction::EnterOrPlay));
}

#[test]
fn key9_select_input_maps_configured_lane_keys() {
    let keys = select_keys_9k();

    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyF), ElementState::Pressed, false, &keys),
        Some(SelectAction::Move(SelectMove::Next))
    );
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyD), ElementState::Pressed, false, &keys),
        Some(SelectAction::Move(SelectMove::Previous))
    );
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyC), ElementState::Pressed, false, &keys),
        Some(SelectAction::EnterOrPlay)
    );
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyV), ElementState::Pressed, false, &keys),
        Some(SelectAction::EnterOrPlay)
    );
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyX), ElementState::Pressed, false, &keys),
        Some(SelectAction::ExitFolder)
    );
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyZ), ElementState::Pressed, false, &keys),
        Some(SelectAction::Move(SelectMove::JumpPrevious))
    );
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyB), ElementState::Pressed, false, &keys),
        Some(SelectAction::Move(SelectMove::JumpNext))
    );
    // KEY8 has no short-press action; its 120 ms hold opens the G-BATTLE list.
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyG), ElementState::Pressed, false, &keys),
        None
    );
    assert!(resolve_named(&keys, "G").is_ir_battle_hold());
    assert!(!resolve_named(&keys, "D").is_ir_battle_hold());
    // E1 hold: KEY8 / KEY9 cycle TARGET backward / forward like beatoraja POPN_9K.
    assert_eq!(target_cycle_from_input(&resolve_named(&keys, "G")), Some(TargetCycle::Previous));
    assert_eq!(target_cycle_from_input(&resolve_named(&keys, "B")), Some(TargetCycle::Next));
}

#[test]
fn key9_select_input_keeps_key8_and_key9_out_of_2p_option_keys() {
    let keys = select_keys_9k();

    // E1+E2: KEY8 / KEY9 must not alias the 14K 2P KEY1 / KEY2 (BGA / GAUGE AUTO SHIFT).
    assert!(resolve_named(&keys, "Z").is_ui_key(1));
    assert!(!resolve_named(&keys, "G").is_ui_key(1));
    assert!(resolve_named(&keys, "S").is_ui_key(2));
    assert!(!resolve_named(&keys, "B").is_ui_key(2));
    assert_eq!(resolve_named(&keys, "G").ui_lane(), None);
    assert_eq!(resolve_named(&keys, "B").ui_lane(), None);

    let keys_7k = default_select_keys();
    assert!(resolve_named(&keys_7k, "D").is_ir_battle_hold());
}

#[test]
fn key9_select_input_moves_with_controller_lane_buttons() {
    let mut input = crate::config::play_input::default_profile_input();
    input.select_input_mode = SelectInputModeConfig::Key9;
    let play9 = input.play.entry(KeyMode::K9.play_map_key().to_string()).or_default();
    play9.bindings = [
        ("Button21", LaneConfig::Key1),
        ("Button24", LaneConfig::Key4),
        ("Button26", LaneConfig::Key6),
        ("Button29", LaneConfig::Key9),
    ]
    .into_iter()
    .map(|(control, lane)| crate::config::profile_config::BindingConfigEntry {
        device: "gamepad".to_string(),
        control: control.to_string(),
        keyboard_slot: None,
        lane: Some(lane),
        action: None,
        scratch: None,
    })
    .collect();
    let keys = SceneInputResolver::from_profile(&input);

    assert_eq!(
        select_control_action("Button24", &keys),
        Some(SelectAction::Move(SelectMove::Previous))
    );
    assert_eq!(
        select_control_action("Button26", &keys),
        Some(SelectAction::Move(SelectMove::Next))
    );
    assert_eq!(
        select_control_action("Button21", &keys),
        Some(SelectAction::Move(SelectMove::JumpPrevious))
    );
    assert_eq!(
        select_control_action("Button29", &keys),
        Some(SelectAction::Move(SelectMove::JumpNext))
    );
}

#[test]
fn select_action_rejects_releases_repeats_and_other_keys() {
    let keys = default_select_keys();
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::ArrowDown), ElementState::Released, false, &keys),
        None
    );
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::ArrowDown), ElementState::Pressed, true, &keys),
        None
    );
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyA), ElementState::Pressed, false, &keys),
        None
    );
}

#[test]
fn select_wheel_move_maps_vertical_scroll_to_selection_movement() {
    assert_eq!(
        select_wheel_move(MouseScrollDelta::LineDelta(0.0, 1.0)),
        Some(SelectMove::Previous)
    );
    assert_eq!(select_wheel_move(MouseScrollDelta::LineDelta(0.0, -1.0)), Some(SelectMove::Next));
    assert_eq!(select_wheel_move(MouseScrollDelta::LineDelta(3.0, 0.0)), None);
}

#[test]
fn select_wheel_move_supports_pixel_delta() {
    assert_eq!(
        select_wheel_move(MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(
            0.0, 12.0
        ))),
        Some(SelectMove::Previous)
    );
    assert_eq!(
        select_wheel_move(MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(
            0.0, -12.0
        ))),
        Some(SelectMove::Next)
    );
}

#[test]
fn select_click_event_arg_matches_beatoraja_click_types() {
    let rect = Rect { x: 0.2, y: 0.3, width: 0.4, height: 0.2 };
    assert_eq!(select_click_event_arg(0, MouseButton::Left, rect, 0.3, 0.4), Some(1));
    assert_eq!(select_click_event_arg(0, MouseButton::Right, rect, 0.3, 0.4), Some(-1));
    assert_eq!(select_click_event_arg(1, MouseButton::Right, rect, 0.3, 0.4), Some(1));
    assert_eq!(select_click_event_arg(2, MouseButton::Left, rect, 0.39, 0.4), Some(-1));
    assert_eq!(select_click_event_arg(2, MouseButton::Left, rect, 0.41, 0.4), Some(1));
    assert_eq!(select_click_event_arg(3, MouseButton::Left, rect, 0.3, 0.39), Some(1));
    assert_eq!(select_click_event_arg(3, MouseButton::Left, rect, 0.3, 0.41), Some(-1));
    assert_eq!(select_click_event_arg(4, MouseButton::Left, rect, 0.3, 0.4), None);
}

#[test]
fn select_key_bindings_builds_correct_hints() {
    let keys = default_select_keys();
    assert!(keys.key_hint().contains("Z/X/C/V"), "enter keys in hint: {}", keys.key_hint());
    assert!(keys.key_hint().contains("/S/D/F:BACK"), "back keys in hint: {}", keys.key_hint());
    assert!(keys.key_hint().contains(" Q"), "start key in hint: {}", keys.key_hint());
    assert!(keys.option_hint().contains("F1 MENU"), "menu in hint: {}", keys.option_hint());
    assert!(keys.option_hint().contains("F5:RELOAD"), "reload in hint: {}", keys.option_hint());
    assert!(
        keys.option_hint().contains("Q+K1/K2:1P ARR"),
        "1P arrange in hint: {}",
        keys.option_hint()
    );
    assert!(
        keys.option_hint().contains("Q+2P K1/K2:2P ARR"),
        "2P arrange in hint: {}",
        keys.option_hint()
    );
    assert!(keys.option_hint().contains("Q+K5:HS-FIX"), "HS-FIX in hint: {}", keys.option_hint());
    assert!(
        keys.option_hint().contains("Q+K6:DP OPT"),
        "DP option in hint: {}",
        keys.option_hint()
    );
    assert!(
        keys.option_hint().contains("Q+UP/DOWN:TARGET"),
        "target in hint: {}",
        keys.option_hint()
    );
}

#[test]
fn select_option_panel_maps_start_and_select_holds() {
    assert_eq!(select_option_panel_for_holds(false, false), 0);
    assert_eq!(select_option_panel_for_holds(true, false), 1);
    assert_eq!(select_option_panel_for_holds(false, true), 2);
    assert_eq!(select_option_panel_for_holds(true, true), 3);
}

#[test]
fn select_option_panel_transition_plays_open_and_close_sounds() {
    use crate::system_sound::SoundType;

    assert_eq!(select_option_panel_sound_for_transition(0, 1), Some(SoundType::OptionOpen));
    assert_eq!(select_option_panel_sound_for_transition(3, 0), Some(SoundType::OptionClose));
    assert_eq!(select_option_panel_sound_for_transition(1, 2), None);
    assert_eq!(select_option_panel_sound_for_transition(2, 3), None);
    assert_eq!(select_option_panel_sound_for_transition(0, 0), None);

    assert_eq!(
        select_option_panel_sound_for_scene_transition(AppSceneKind::Select, 0, 1),
        Some(SoundType::OptionOpen)
    );
    for scene in [AppSceneKind::Decide, AppSceneKind::Play, AppSceneKind::Result] {
        assert_eq!(select_option_panel_sound_for_scene_transition(scene, 0, 1), None);
        assert_eq!(select_option_panel_sound_for_scene_transition(scene, 1, 0), None);
    }
}

#[test]
fn select_option_panel_open_sound_occurs_once_when_returning_with_e1_held() {
    use crate::system_sound::SoundType;

    let keys = default_select_keys();
    let mut input = AppInputRuntime::default();
    input.track_control(&ControlInputEvent::keyboard_parts(
        PhysicalKey::Code(KeyCode::KeyQ),
        ElementState::Pressed,
        false,
    ));

    // Result exit reconciles physical holds before Select's scene-entry reset.
    // The state-only reconciliation must not open the panel or play its sound.
    let mut panel = 0;
    let (start, select, actions) = hold_state(&input, &keys);
    input.start_held = start;
    input.select_held = select;
    input.select_e_action_holds = actions;
    assert!(input.start_held, "E1 should remain held across Result exit");
    assert!(input.select_e_action_holds.contains(&InputActionConfig::E1));
    assert_eq!(panel, 0, "hold reconciliation must not transition the panel");

    // Select's scene-entry reset leaves it closed; the first normal update opens it once.
    let next_panel = select_option_panel_for_holds(input.start_held, input.select_held);
    let base = Instant::now();
    let mut on_started_at = base;
    let mut off_started_at = [None; 7];
    let mut exit_hold = None;
    assert!(transition_select_option_panel(
        &mut panel,
        &mut on_started_at,
        &mut off_started_at,
        &mut exit_hold,
        next_panel,
        base,
    ));
    assert_eq!(select_option_panel_sound_for_transition(0, panel), Some(SoundType::OptionOpen));

    assert!(!transition_select_option_panel(
        &mut panel,
        &mut on_started_at,
        &mut off_started_at,
        &mut exit_hold,
        next_panel,
        base + Duration::from_millis(16),
    ));
    assert_eq!(select_option_panel_sound_for_transition(panel, next_panel), None);
}

#[test]
fn select_option_panel_transition_tracks_independent_off_timers() {
    let base = Instant::now();
    let mut current = 1;
    let mut on_started_at = base;
    let mut off_started_at = [None; 7];
    let mut exit_hold = Some(base);

    assert!(transition_select_option_panel(
        &mut current,
        &mut on_started_at,
        &mut off_started_at,
        &mut exit_hold,
        2,
        base + Duration::from_millis(100),
    ));
    assert_eq!(current, 2);
    assert_eq!(exit_hold, None);
    assert_eq!(off_started_at[0], Some(base + Duration::from_millis(100)));
    assert_eq!(off_started_at[1], None);

    assert!(transition_select_option_panel(
        &mut current,
        &mut on_started_at,
        &mut off_started_at,
        &mut exit_hold,
        0,
        base + Duration::from_millis(200),
    ));
    assert_eq!(off_started_at[0], Some(base + Duration::from_millis(100)));
    assert_eq!(off_started_at[1], Some(base + Duration::from_millis(200)));

    assert!(transition_select_option_panel(
        &mut current,
        &mut on_started_at,
        &mut off_started_at,
        &mut exit_hold,
        1,
        base + Duration::from_millis(300),
    ));
    assert_eq!(off_started_at[0], None);
    assert_eq!(off_started_at[1], Some(base + Duration::from_millis(200)));
    assert!(!transition_select_option_panel(
        &mut current,
        &mut on_started_at,
        &mut off_started_at,
        &mut exit_hold,
        1,
        base + Duration::from_millis(400),
    ));
}

#[test]
fn shift_detail_panel_survives_other_keys_and_closes_after_reconciliation() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    for entry in &mut profile.input.ui.bindings {
        if entry.device == "keyboard" {
            match entry.action {
                Some(InputActionConfig::E1) => entry.control = "LShift".into(),
                Some(InputActionConfig::E2) => entry.control = "RShift".into(),
                _ => {}
            }
        }
    }
    let keys = SceneInputResolver::from_profile(&profile.input);
    let mut runtime = AppInputRuntime::default();
    for (key, repeat) in
        [(KeyCode::ShiftLeft, false), (KeyCode::ShiftRight, true), (KeyCode::KeyD, false)]
    {
        runtime.track_control(&ControlInputEvent::keyboard_parts(
            PhysicalKey::Code(key),
            ElementState::Pressed,
            repeat,
        ));
    }
    let panel = |runtime: &AppInputRuntime| {
        let (start, select, _) = hold_state(runtime, &keys);
        select_option_panel_for_holds(start, select)
    };
    assert_eq!(panel(&runtime), 3);
    runtime.reconcile_keyboard_releases(&[PhysicalKey::Code(KeyCode::ShiftLeft)]);
    assert_eq!(panel(&runtime), 2);
    runtime.reconcile_keyboard_releases(&[PhysicalKey::Code(KeyCode::ShiftRight)]);
    assert_eq!(panel(&runtime), 0);
}

#[test]
fn select_option_panel_switch_starts_exit_and_entrance_together_for_e2_and_both_release_orders() {
    let base = Instant::now();
    let mut current = 2;
    let mut on = base;
    let mut off = [None; 7];
    let mut exit_hold = None;
    for (step, start, select, expected) in [
        (1, true, true, 3),
        (2, false, true, 2),
        (3, true, true, 3),
        (4, true, false, 1),
        (5, false, false, 0),
    ] {
        let previous = current;
        let now = base + Duration::from_millis(step * 50);
        let next = select_option_panel_for_holds(start, select);
        assert_eq!(next, expected);
        assert!(transition_select_option_panel(
            &mut current,
            &mut on,
            &mut off,
            &mut exit_hold,
            next,
            now
        ));
        assert_eq!(on, now);
        assert_eq!(off[usize::from(previous - 1)], Some(now));
        if next != 0 {
            assert_eq!(off[usize::from(next - 1)], None);
        }
        if step >= 4 {
            // Releasing E2 first, then E1, must not restart E2's previous exit.
            assert_eq!(off[1], Some(base + Duration::from_millis(150)));
        }
    }
}

#[test]
fn select_hold_state_rebuilds_from_pressed_controls() {
    let keys = default_select_keys();
    let pressed = HashSet::from(["Q".to_string(), "W".to_string()]);

    let (start_held, select_held, e_action_holds) = hold_state_named(&pressed, &keys);

    assert!(start_held);
    assert!(select_held);
    assert!(e_action_holds.contains(&InputActionConfig::E1));
    assert!(e_action_holds.contains(&InputActionConfig::E2));

    let pressed = HashSet::from(["W".to_string()]);
    let (start_held, select_held, e_action_holds) = hold_state_named(&pressed, &keys);

    assert!(!start_held);
    assert!(select_held);
    assert!(!e_action_holds.contains(&InputActionConfig::E1));
    assert!(e_action_holds.contains(&InputActionConfig::E2));
}

#[test]
fn select_hold_move_follows_the_physical_control_across_devices() {
    use crate::app::input_resolve::InputSource;
    let mut input = AppInputRuntime::default();
    assert!(!select_hold_control_released(None, &input));

    // 9KEYS コントローラーの KEY4 (前へ) を2台で押す。ホールドは押下した入力元に紐づき、
    // 同名ボタンを押している別機器があっても、その入力元が離れた時点で止まる。
    let first = InputSource {
        device: DeviceId(2),
        control: PhysicalControl::GamepadButton("Button24".into()),
    };
    input.track_control(&ControlInputEvent::gamepad(DeviceId(2), "Button24", true));
    input.track_control(&ControlInputEvent::gamepad(DeviceId(3), "Button24", true));
    assert!(!select_hold_control_released(Some(&first), &input));
    input.track_control(&ControlInputEvent::gamepad(DeviceId(3), "Button24", false));
    assert!(!select_hold_control_released(Some(&first), &input), "other device release");
    input.track_control(&ControlInputEvent::gamepad(DeviceId(3), "Button24", true));
    input.track_control(&ControlInputEvent::gamepad(DeviceId(2), "Button24", false));
    assert!(select_hold_control_released(Some(&first), &input), "own release");

    // キーボードも入力元で追跡する。
    let arrow = InputSource {
        device: W_KEYBOARD_DEVICE_ID,
        control: PhysicalControl::KeyboardKey("ArrowDown".into()),
    };
    input.track_control(&ControlInputEvent::keyboard_parts(
        PhysicalKey::Code(KeyCode::ArrowDown),
        ElementState::Pressed,
        false,
    ));
    assert!(!select_hold_control_released(Some(&arrow), &input));
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn key9_gamepad_release_stops_select_hold_move() {
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    boot.profile_config.input.select_input_mode = SelectInputModeConfig::Key9;
    let play9 =
        boot.profile_config.input.play.entry(KeyMode::K9.play_map_key().to_string()).or_default();
    play9.bindings = vec![crate::config::profile_config::BindingConfigEntry {
        device: "gamepad".to_string(),
        control: "Button24".to_string(),
        keyboard_slot: None,
        lane: Some(LaneConfig::Key4),
        action: None,
        scratch: None,
    }];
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
    app.select.select_keys = SceneInputResolver::from_profile(&app.boot.profile_config.input);
    let button = |pressed| crate::input::gamepad::GamepadButtonEvent {
        name: "Button24".into(),
        device_id: DeviceId(2),
        pressed,
        timestamp: bmz_gameplay::input::backend::DeviceTimestamp::MonotonicNs(0),
        synthesized_analog_axis: false,
    };

    // G-BATTLE 一覧も別経路で長押し移動を始める。
    for (ir_battle, bounce_ms) in [(false, 0), (false, 20), (true, 0)] {
        app.select.ir_battle.active = ir_battle;
        app.boot.profile_config.input.controller_release_bounce_ms = bounce_ms;
        app.route_gamepad_button_event(&button(true));
        assert_eq!(app.select.select_hold_move, Some(SelectHoldMove::List(SelectMove::Previous)));
        // bounce filter が同時刻の release を捨てても、物理状態で止める。
        app.route_gamepad_button_event(&button(false));
        assert_eq!(app.select.select_hold_move, None, "battle {ir_battle} bounce {bounce_ms}ms");
        app.advance_select_hold_move(Instant::now());
        assert_eq!(app.select.select_hold_move, None);
    }
}

#[test]
fn select_analog_scroll_delta_maps_scratch_bindings() {
    let gamepad_keys = SceneInputResolver::from_profile(
        &ProfileConfig::new_default("default", "Default", 1).input,
    );
    let delta = |axis: &str, ticks: i32| {
        input_resolve::resolve_axis_tick(
            &gamepad_keys,
            None,
            test_slots(),
            DeviceId(16),
            axis,
            ticks,
        )
        .scene_scroll
    };
    // Axis1+ = scratch up (Previous = 負), Axis1- = scratch down (Next = 正)
    assert_eq!(delta("Axis1", 4), Some(-4));
    assert_eq!(delta("Axis1", -4), Some(4));
    assert_eq!(delta("Axis2", -4), None);
    assert_eq!(delta("Axis1", 0), None);
    assert_eq!(delta("Axis3", 4), None);
}

#[test]
fn settings_edit_analog_scroll_uses_scratch_direction() {
    assert_eq!(settings_edit_direction_from_analog_scroll(3), 1);
    assert_eq!(settings_edit_direction_from_analog_scroll(-2), -1);
    assert_eq!(settings_edit_direction_from_analog_scroll(0), 0);
}

#[test]
fn settings_edit_mouse_wheel_uses_scroll_direction() {
    assert_eq!(settings_edit_direction_from_mouse_wheel(MouseScrollDelta::LineDelta(0.0, 1.0)), 1);
    assert_eq!(
        settings_edit_direction_from_mouse_wheel(MouseScrollDelta::PixelDelta(
            winit::dpi::PhysicalPosition::new(0.0, -12.0)
        )),
        -1
    );
}

#[test]
fn update_analog_scroll_buffer_suppresses_until_idle() {
    let mut buffer = 0;
    let mut suppress = true;
    // 回転継続中 (idle=false) は捨て続ける
    update_analog_scroll_buffer(&mut buffer, &mut suppress, false, 5);
    assert_eq!(buffer, 0);
    assert!(suppress);
    // 一度止まった後の tick から蓄積再開
    update_analog_scroll_buffer(&mut buffer, &mut suppress, true, 2);
    assert_eq!(buffer, 2);
    assert!(!suppress);
    update_analog_scroll_buffer(&mut buffer, &mut suppress, false, 3);
    assert_eq!(buffer, 5);
    // 通常時も idle で端数を破棄
    update_analog_scroll_buffer(&mut buffer, &mut suppress, true, 1);
    assert_eq!(buffer, 1);
}
