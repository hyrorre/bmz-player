//! 設定フォルダの操作と、プレー中の 1P / 2P 割り当て (WinitApp を作るテスト)。

use super::*;
use bmz_core::key_mode::InputKeyMode;

fn two_controller_app(
    event_loop: &EventLoop<AppUserEvent>,
    data: &crate::bootstrap::profile_tests::ProfileTestDir,
) -> (Box<WinitApp>, DeviceId, DeviceId) {
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    boot.app_config.input.gamepad_slot_device_ids =
        [Some("test:left".into()), Some("test:right".into())];
    let left = crate::input::gamepad::gamepad_device_id_from_stable_id("test:left");
    let right = crate::input::gamepad::gamepad_device_id_from_stable_id("test:right");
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
    (app, left, right)
}

#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn skin_conversion_video_and_panel_events_update_live_select_state() {
    use crate::config::app_config::VsyncModeConfig;
    use bmz_render::skin::LR2_BUTTON_BASE;
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut app, _, _) = two_controller_app(&event_loop, &data);
    app.ui.focused = true;
    app.select.select_items = vec![SelectItem::Chart(select_chart_row(1))];
    app.select.selected_index = 0;
    app.select.double_option = DoubleOption::Off;
    app.boot.profile_config.play.key_mode_conversion = KeyModeConversionConfig::Off;
    app.boot.profile_config.play.assist.auto_scratch = false;
    app.execute_select_skin_event(356, -1);
    assert_eq!(app.select.double_option, DoubleOption::Off);
    assert!(app.select_snapshot().skin_attempt.keys.buttons().auto_scratch);
    let saved = toml::to_string(&app.boot.profile_config).unwrap();
    let loaded: ProfileConfig = toml::from_str(&saved).unwrap();
    assert!(loaded.play.double_mirror_auto_scratch);
    let pattern = app.boot.profile_config.play.seven_to_nine_pattern;
    for (arg, index, double) in [
        (0, 1, DoubleOption::Off),
        (1, 2, DoubleOption::BattleAutoScratch),
        (1, 3, DoubleOption::Off),
        (1, 0, DoubleOption::Off),
        (-1, 3, DoubleOption::Off),
        (-1, 2, DoubleOption::BattleAutoScratch),
    ] {
        app.execute_select_skin_event(355, arg);
        let attempt = app.select_snapshot().skin_attempt;
        assert_eq!(attempt.keys.buttons().index, index);
        assert_eq!(app.select.session_mode == SessionMode::LocalBattle, index == 3);
        assert_eq!(app.select.double_option, double);
        assert_eq!(app.boot.profile_config.play.double_option, double_config_from_option(double));
        assert_eq!(app.boot.profile_config.play.seven_to_nine_pattern, pattern);
        assert_eq!(
            app.boot.profile_config.play.key_mode_conversion
                == KeyModeConversionConfig::SevenToNine,
            index == 1
        );
        assert!(!app.boot.profile_config.play.assist.auto_scratch);
    }
    app.execute_select_skin_event(LR2_BUTTON_BASE + 356, 1);
    assert_eq!(app.select.double_option, DoubleOption::Battle);
    assert!(!app.select_snapshot().skin_attempt.keys.buttons().auto_scratch);
    app.execute_select_skin_event(360, 1);
    assert_eq!(app.select.double_option, DoubleOption::Off);
    assert_eq!(app.select_snapshot().skin_attempt.keys.buttons().index, 1);
    app.execute_select_skin_event(355, -1);
    assert_eq!(app.select_snapshot().skin_attempt.keys.buttons().index, 0);

    // Ordinary AUTO SCRATCH also makes a manually selected DOUBLE MIRROR play as BATTLE AS.
    app.boot.profile_config.play.assist.auto_scratch = true;
    app.execute_select_skin_event(355, -1);
    assert!(app.local_battle_selected());
    app.execute_select_skin_event(355, -1);
    assert_eq!(app.select.double_option, DoubleOption::Battle);
    assert!(!app.select_snapshot().skin_attempt.keys.buttons().auto_scratch);
    for replay in [false, true] {
        let options = PlayStartOptions {
            replay_player: replay.then(Default::default),
            ..app.play_start_options()
        };
        let attempt = app.skin_attempt_from_options(&app.skin_attempt_chart(1).unwrap(), &options);
        let load = lua_runtime_state_for_play(
            &options,
            false,
            None,
            "Player",
            app.boot.profile_config.active_source_mode,
            attempt,
        );
        assert_eq!(load.event_index_values[&355], 2);
        assert_eq!(load.event_index_values[&356], i32::from(!replay));
        assert_eq!(attempt.keys.double_option_index(), Some(if replay { 2 } else { 3 }));
    }

    app.boot.app_config.video.mode = WindowMode::BorderlessFullscreen;
    app.boot.app_config.video.vsync_mode = VsyncModeConfig::AdaptiveVsync;
    for id in [80, 82] {
        app.execute_select_skin_event(LR2_BUTTON_BASE + id, 1);
    }
    let display = app.select_snapshot().skin_input.display;
    assert!(display.exclusive_fullscreen && display.vsync_off);
    app.execute_result_skin_event(80, 1);
    app.execute_result_skin_event(LR2_BUTTON_BASE + 82, 1);
    assert_eq!(app.boot.app_config.video.mode, WindowMode::BorderlessFullscreen);
    assert_eq!(app.boot.app_config.video.vsync_mode, VsyncModeConfig::AdaptiveVsync);

    app.execute_select_skin_event(LR2_BUTTON_BASE + 7, 1);
    assert_eq!(app.select.select_option_panel, 7);
    assert!(app.select.option_session.opened_by_click);
    app.route_keyboard_input(&Stroke {
        physical_key: PhysicalKey::Code(KeyCode::Escape),
        state: ElementState::Pressed,
        repeat: false,
        timestamp: DeviceTimestamp::MonotonicNs(0),
        text: None,
        native: false,
    });
    assert_eq!(app.select.select_option_panel, 0);
    assert!(app.select.option_panel_off_started_at[6].is_some());
    assert!(!app.select.select_exit_requested);
    assert!(app.select.select_exit_hold_started_at.is_none());
}

#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn kaleid_owned_select_routes_buttons_and_sibling_jumps_through_the_app() {
    use bmz_render::skin::{SkinClickHit, SkinClickTarget, SkinContext};
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut app, left, _) = two_controller_app(&event_loop, &data);
    app.ui.focused = true;
    app.select.select_items = (1..=5)
        .map(|difficulty| {
            let mut row = select_chart_row(difficulty);
            let chart = row.chart.as_mut().unwrap();
            chart.folder_path = r"C:\music\same".into();
            chart.difficulty_name = difficulty.to_string();
            SelectItem::Chart(row)
        })
        .collect();
    app.select.selected_index = 0;
    app.select.select_mode_filter = SelectModeFilter::All;
    let set_skin = |app: &mut WinitApp, filter: &str| {
        let shared = if filter == "owned" { vec![2340] } else { Vec::new() };
        app.renderer.set_select_skin_context(SkinContext::from_manifest_and_document(
            default_skin_manifest(),
            serde_json::from_value(serde_json::json!({
                "type": 5, "keysfilter": filter, "sharedop": shared
            }))
            .unwrap(),
            [],
        ));
    };
    let click = |app: &mut WinitApp, event_id, x| {
        app.handle_select_skin_click(
            SkinClickHit {
                target: SkinClickTarget::Event { event_id, click: 2 },
                rect: bmz_render::plan::Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            },
            MouseButton::Left,
            x,
            0.5,
        );
    };
    set_skin(&mut app, "owned");
    assert!(app.select_snapshot().first_select);
    app.update_window_title_for_scene(AppSceneKind::Select);
    app.update_window_title_for_scene(AppSceneKind::Decide);
    app.update_window_title_for_scene(AppSceneKind::Select);
    assert!(!app.select_snapshot().first_select);
    for slot in [ResultSkinSlot::Normal, ResultSkinSlot::Course] {
        assert!(app.result_lua_runtime_state(slot, false, None).option_values[&2340]);
    }
    let key = |app: &WinitApp, index| {
        ["Z", "S", "X", "D", "C", "F", "V", "G", "B"]
            .into_iter()
            .map(|name| {
                *app.test_input(&PhysicalControl::KeyboardKey(name.into()), true, false).scene()
            })
            .find(|control| control.is_ui_key(index))
            .expect("default select key")
    };
    let initial_gauge = app.select.gauge_option;
    app.select.double_option = DoubleOption::Off;
    app.apply_play_option_input(&key(&app, 4));
    assert_eq!(app.select.double_option, DoubleOption::Flip);
    assert_eq!(app.select.gauge_option, initial_gauge);
    app.select.double_option = DoubleOption::Off;
    let arrange = app.select.arrange_option_2p;
    app.apply_play_option_input(&key(&app, 6));
    assert_ne!(app.select.arrange_option_2p, arrange);
    app.apply_play_option_input(&key(&app, 7));
    assert_eq!(app.select.arrange_option_2p, arrange);
    let shift = app.select_snapshot().gauge_auto_shift;
    app.apply_detail_option_control(&key(&app, 2));
    assert_ne!(app.select_snapshot().gauge_auto_shift, shift);
    // A pinned panel must keep its options live and must not let the same
    // stroke select a song. Panel 7 accepts mouse interactions only.
    let tap_key = |app: &mut WinitApp| {
        for state in [ElementState::Pressed, ElementState::Released] {
            app.route_keyboard_input(&Stroke {
                physical_key: PhysicalKey::Code(KeyCode::KeyZ),
                state,
                repeat: false,
                timestamp: DeviceTimestamp::MonotonicNs(0),
                text: None,
                native: false,
            });
        }
    };
    click(&mut app, 1, 0.8);
    let initial = app.select.arrange_option;
    tap_key(&mut app);
    assert_ne!(app.select.arrange_option, initial);
    let after_keyboard = app.select.arrange_option;
    for pressed in [true, false] {
        app.route_gamepad_button_event(&crate::input::gamepad::GamepadButtonEvent {
            name: "Button1".into(),
            device_id: left,
            pressed,
            timestamp: DeviceTimestamp::MonotonicNs(0),
            synthesized_analog_axis: false,
        });
    }
    assert_ne!(app.select.arrange_option, after_keyboard);
    assert_eq!(app.select.select_option_panel, 1);
    click(&mut app, 7, 0.8);
    let unchanged = app.select.arrange_option;
    tap_key(&mut app);
    assert_eq!(app.select.arrange_option, unchanged);
    assert_eq!(app.select.select_option_panel, 7);
    assert_eq!(app.select.selected_index, 0);
    for panel in [1, 2, 3] {
        click(&mut app, panel, 0.8);
        app.update_select_option_panel();
        assert_eq!(i32::from(app.select.select_option_panel), panel);
    }
    app.boot.profile_config.play.ghost_display = 0;
    click(&mut app, 71, 0.2);
    assert_eq!(app.boot.profile_config.play.ghost_display, 3);
    click(&mut app, 71, 0.8);
    assert_eq!(app.select_snapshot().skin_attempt.ghost_display, 0);
    for (arg, expected) in [(1, 0), (-1, 2)] {
        app.boot.profile_config.play.ghost_display = u8::MAX;
        app.execute_select_skin_event(71, arg);
        assert_eq!(app.boot.profile_config.play.ghost_display, expected);
    }
    app.boot.profile_config.play.ghost_display = 0;
    app.execute_select_skin_event(71, 0);
    assert_eq!(app.boot.profile_config.play.ghost_display, 1);
    app.execute_select_skin_event(71, -1);
    assert_eq!(app.boot.profile_config.play.ghost_display, 0);
    app.boot.profile_config.play.bga_expand = BgaExpandConfig::KeepAspect;
    click(&mut app, 73, 0.8);
    assert!(app.select_snapshot().bga_expanded);
    click(&mut app, 3, 0.8);
    assert_eq!(app.select.select_option_panel, 0);
    for difficulty in [5, 2, 4, 1, 3] {
        click(&mut app, 91 + difficulty, 0.8);
        assert_eq!(app.select.selected_index, difficulty as usize - 1);
    }
    click(&mut app, 56, 0.8);
    assert_eq!(app.select.session_mode, SessionMode::AutoplayBattle);
    click(&mut app, 56, 0.2);
    assert_eq!(app.select.session_mode, SessionMode::Normal);
    set_skin(&mut app, "");
    for slot in [ResultSkinSlot::Normal, ResultSkinSlot::Course] {
        assert!(!app.result_lua_runtime_state(slot, false, None).option_values[&2340]);
    }
    // EventFactory's panel buttons are available without an owned key filter.
    // The filter remains mandatory for the other Kaleid actions.
    for panel in 1..=7 {
        click(&mut app, panel, 0.8);
        app.update_select_option_panel();
        assert_eq!(i32::from(app.select.select_option_panel), panel);
        click(&mut app, panel, 0.8);
        assert_eq!(app.select.select_option_panel, 0);
    }
    for event in [56, 71, 96] {
        click(&mut app, event, 0.8);
    }
    assert_eq!(app.select.select_option_panel, 0);
    assert_eq!(app.select.session_mode, SessionMode::Normal);
    assert_eq!(app.boot.profile_config.play.ghost_display, 0);
    assert_eq!(app.select.selected_index, 2);
}

#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn settings_folder_ignores_e2_while_browsing_editing_and_listening() {
    use crate::config::key_config::{
        KeyBindingSlot, KeyBindingTarget, apply_play_binding, format_play_binding,
    };
    use crate::screens::settings_model::{CONFIG_ROOT_PATH, load_settings_items};
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut app, left, right) = two_controller_app(&event_loop, &data);
    // 1P の E2 を 7K KEY1 と同じ Button1 にする。2P は共通の E2 (Button10)。
    apply_play_binding(
        &mut app.boot.profile_config.input,
        KeyMode::K7,
        KeyBindingTarget::Action {
            action: InputActionConfig::E2,
            slot: KeyBindingSlot::Controller1P,
        },
        "Button1",
    )
    .unwrap();
    app.test_apply_input_config();
    let path = format!("{CONFIG_ROOT_PATH}volume");
    app.select.folder_stack = vec![path.clone()];
    app.select.select_items = load_settings_items(&path);
    app.select.selected_index = 1;
    assert!(matches!(app.select.select_items[1], SelectItem::Config(_)));
    let press = |app: &mut WinitApp, device: DeviceId, button: &str| {
        let input = app.test_device_input(
            device,
            &PhysicalControl::GamepadButton(button.into()),
            true,
            false,
        );
        app.route_settings_control(&input);
    };
    let unchanged = |app: &WinitApp| {
        assert!(!app.select.list_loader.loading(), "フォルダを閉じない");
        assert_eq!(app.select.folder_stack, vec![path.clone()]);
    };

    // 閲覧: E2 では戻らない。E2 と同じボタンの KEY1 でも確定しない。
    press(&mut app, right, "Button10");
    unchanged(&app);
    press(&mut app, left, "Button1");
    unchanged(&app);
    assert!(app.select.settings_edit.is_none(), "E2 を KEY1 として確定しない");
    assert_eq!(app.select.selected_index, 1);

    // 値編集: 2P の KEY1 で編集を始め、E2 ではキャンセル・確定しない。
    press(&mut app, right, "Button1");
    assert!(app.select.settings_edit.is_some());
    press(&mut app, right, "Button10");
    press(&mut app, left, "Button1");
    assert!(app.select.settings_edit.is_some(), "E2 では編集を終えない");
    // 偶数鍵でキャンセル。
    press(&mut app, right, "Button2");
    assert!(app.select.settings_edit.is_none());
    unchanged(&app);

    // キーコンフィグの入力待ち: E2 は戻る操作ではなく、押したボタンとして割り当てる。
    let target = KeyBindingTarget::Key { lane: LaneConfig::Key3, slot: KeyBindingSlot::Controller };
    app.begin_key_config_edit(KeyMode::K7, target);
    app.route_gamepad_button_event(&crate::input::gamepad::GamepadButtonEvent {
        name: "Button10".into(),
        device_id: right,
        pressed: true,
        timestamp: bmz_gameplay::input::backend::DeviceTimestamp::MonotonicNs(0),
        synthesized_analog_axis: false,
    });
    assert!(app.select.key_config_edit.is_none());
    assert_eq!(format_play_binding(&app.boot.profile_config, KeyMode::K7, target), "Button10");
    unchanged(&app);

    // 入力待ちでない状態の E2 もキャンセルしない。偶数鍵でキャンセルする。
    app.begin_key_config_edit(KeyMode::K7, target);
    if let Some(session) = app.select.key_config_edit.as_mut() {
        session.listening = false;
    }
    press(&mut app, right, "Button10");
    assert!(app.select.key_config_edit.is_some());
    press(&mut app, right, "Button2");
    assert!(app.select.key_config_edit.is_none());

    // 偶数鍵でフォルダを閉じる。
    press(&mut app, left, "Button2");
    assert!(app.select.list_loader.loading() || app.select.folder_stack.is_empty());
}

#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn play_in_progress_resolves_input_with_the_play_start_slots() {
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut app, left, right) = two_controller_app(&event_loop, &data);
    app.test_apply_input_config();
    let start_slots = app.input.gamepad_slots;
    assert_eq!(start_slots.slot_device_ids, [Some(left), Some(right)]);
    // 読み込み中のプレー。
    app.play.pending_play_start = Some(PendingPlayStart::from_snapshot(
        1,
        Default::default(),
        &RenderSnapshot::default(),
        &app.boot.profile_config,
        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14),
        start_slots,
    ));
    app.play.play_option_input = Some(PlayOptionInput::new(
        InputKeyMode::K14,
        crate::config::play::lane_binding_for_chart_with_slots(
            &app.boot.profile_config.input,
            InputKeyMode::K14,
            start_slots,
        ),
        &app.boot.profile_config.input,
        start_slots,
    ));

    // 読み込み中に左右が入れ替わった。
    let swapped = crate::input::gamepad::GamepadSlotMap::from_device_ids([Some(right), Some(left)]);
    app.update_gamepad_slot_assignment(swapped);
    assert_eq!(app.input_slots(), start_slots);
    let button1 = PhysicalControl::GamepadButton("Button1".into());
    let input = app.test_device_input(right, &button1, true, false);
    assert_eq!(input.scene().slot, Some(input_resolve::PlayerSide::P2));
    assert_eq!(input.play().and_then(|play| play.slot), Some(input_resolve::PlayerSide::P2));
    // 次のラウンド (Practice・リトライ) のセッションも開始時の割り当てを引き継ぐ。
    assert_eq!(
        app.play_session_app_config().input.gamepad_slot_runtime_device_ids,
        start_slots.slot_device_ids.map(|id| id.map(|id| id.0))
    );

    // 選曲へ戻ると、更新後の割り当てを使う。
    app.play.pending_play_start = None;
    assert_eq!(app.input_slots(), swapped);
    let input = app.test_device_input(right, &button1, true, false);
    assert_eq!(input.scene().slot, Some(input_resolve::PlayerSide::P1));
    assert_eq!(app.play_session_gamepad_slots(), None);
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn lr2_ignores_judge_algorithm_skin_event_and_settings_confirm() {
    use crate::config::profile_config::JudgeAlgorithmConfig;
    use bmz_gameplay::rule::RuleMode;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut app, _, _) = two_controller_app(&event_loop, &data);
    app.boot.profile_config.judge.judge_algorithm = JudgeAlgorithmConfig::Duration;
    app.boot.profile_config.play.rule_mode = RuleMode::Lr2;
    app.boot.profile_config.updated_at = 1;

    app.cycle_select_judge_algorithm(1);
    assert_eq!(app.boot.profile_config.judge.judge_algorithm, JudgeAlgorithmConfig::Duration);
    assert_eq!(app.boot.profile_config.updated_at, 1);
    app.begin_settings_edit(SettingsEntryId::JudgeAlgorithm);
    assert!(app.select.settings_edit.is_none());

    app.boot.profile_config.play.rule_mode = RuleMode::Beatoraja;
    app.cycle_select_judge_algorithm(1);
    assert_eq!(app.boot.profile_config.judge.judge_algorithm, JudgeAlgorithmConfig::Lowest);
    app.begin_settings_edit(SettingsEntryId::JudgeAlgorithm);
    assert!(app.select.settings_edit.is_some());
}
