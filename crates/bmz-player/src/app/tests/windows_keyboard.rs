use super::*;
use crate::config::key_config::{ScratchDirection, format_play_binding};
use crate::config::profile_config::LaneConfig;
use crate::input::keyboard::KeyboardDelivery;
use bmz_gameplay::input::backend::DeviceTimestamp;

const TARGET: KeyBindingTarget = KeyBindingTarget::Scratch {
    lane: LaneConfig::Scratch,
    direction: ScratchDirection::Up,
    slot: KeyBindingSlot::KeyboardPrimary,
};

fn stroke(code: KeyCode, native: bool) -> Stroke {
    Stroke {
        physical_key: PhysicalKey::Code(code),
        native,
        repeat: false,
        state: ElementState::Pressed,
        timestamp: DeviceTimestamp::MonotonicNs(123),
        text: None,
    }
}

#[test]
fn differing_ids_resolve_one_scratch_for_select_play_and_modifiers() {
    for backend in [KeyboardInputBackend::Window, KeyboardInputBackend::RawInput] {
        let raw = backend == KeyboardInputBackend::RawInput;
        for native_first in [true, false] {
            let mut profile = ProfileConfig::new_default("default", "Player", 0);
            let events = [native_first, !native_first].map(|native| {
                stroke(if native { KeyCode::CapsLock } else { KeyCode::ControlRight }, native)
            });
            let accepted = events.iter().filter(|e| backend.accepts(e.native)).collect::<Vec<_>>();
            assert_eq!(accepted.len(), 1);
            let key = accepted[0];
            let name = physical_key_name(key.physical_key).unwrap();
            assert_eq!(name, if raw { "CapsLock" } else { "RControl" });
            apply_play_binding(&mut profile.input, KeyMode::K7, TARGET, &name).unwrap();
            let saved = toml::to_string(&profile).unwrap();
            let profile: ProfileConfig = toml::from_str(&saved).unwrap();
            assert_eq!(format_play_binding(&profile, KeyMode::K7, TARGET), name);
            let keys = SceneInputResolver::from_profile(&profile.input);
            let play = play_option_input_for(&profile.input, KeyMode::K7);
            let control = ControlInputEvent::keyboard(key);
            assert_eq!(control.timestamp, key.timestamp);
            let input = input_resolve::resolve_input(&keys, Some(&play), test_slots(), control);
            assert_eq!(input.scene().select_lane().unwrap().lane, Lane::Scratch);
            assert_eq!(input.play().unwrap().lane().unwrap().lane, Lane::Scratch);
            assert!(matches!(
                play_option_control_for_input(&input, true, false, Some(&play), &profile.input),
                Some(PlayOptionControl::LaneCover(LaneCoverChange::Up))
            ));
            assert!(matches!(
                play_option_control_for_input(&input, false, true, Some(&play), &profile.input),
                Some(PlayOptionControl::GreenNumber(GreenNumberChange::Up))
            ));
        }
    }
}

#[test]
fn initialization_failure_and_disabled_gameplay_share_the_ui_path() {
    let mut config = AppConfig::default();
    for kind in [InputBackendKind::Auto, InputBackendKind::RawInput, InputBackendKind::Winit] {
        config.input.backend = kind;
        let path = configured_keyboard(&config);
        assert_eq!(path.accepts(true), config.input.backend != InputBackendKind::Winit);
        assert!(path.effective(true).accepts(false));
        config.input.keyboard_enabled = false;
        assert_eq!(configured_keyboard(&config), path);
        assert_eq!(keyboard_input_backend_for_config(&config), None);
    }
}

#[test]
fn window_text_and_ime_remain_separate_from_game_strokes() {
    let mut search = SelectSearchRuntime::new(Instant::now());
    search.set_active(true);
    let mut event = stroke(KeyCode::KeyA, false);
    event.text = Some("a".into());
    search.handle_key(&event, false, false);
    search.apply_ime(&winit::event::Ime::Preedit("あ".into(), None));
    assert_eq!(
        search.handle_key(&stroke(KeyCode::Enter, false), false, false),
        SearchInputAction::Consumed
    );
    search.apply_ime(&winit::event::Ime::Commit("亜".into()));
    assert_eq!(search.trimmed_query(), "a亜");
}

#[test]
fn first_native_modifier_bypasses_gui_in_both_orders() {
    let profile = crate::config::play_input::default_profile_input();
    let play = play_option_input_for(&profile, KeyMode::K7);
    for code in [KeyCode::KeyQ, KeyCode::KeyW] {
        for first in [true, false] {
            let mut handled = 0;
            for native in [first, !first] {
                let key = stroke(if native { code } else { KeyCode::Enter }, native);
                if !native {
                    assert!(!keyboard::window_text_allowed(false, false, handled != 0, false));
                }
                if KeyboardInputBackend::RawInput.accepts(key.native) {
                    assert!(keyboard_input_bypasses_egui(
                        true,
                        false,
                        false,
                        false,
                        physical_key_to_control(key.physical_key).as_ref(),
                        Some(&play)
                    ));
                    handled += 1;
                }
            }
            assert_eq!(handled, 1);
        }
    }
}

fn registered_keyboard_target() -> usize {
    registered_target(6)
}

fn registered_target(usage: u16) -> usize {
    use windows_sys::Win32::UI::Input::{GetRegisteredRawInputDevices, RAWINPUTDEVICE};
    let mut count = 0;
    let size = std::mem::size_of::<RAWINPUTDEVICE>() as u32;
    // SAFETY: first query the required count, then pass a buffer of that size.
    unsafe {
        assert_eq!(GetRegisteredRawInputDevices(std::ptr::null_mut(), &mut count, size), 0);
        let mut devices = vec![RAWINPUTDEVICE::default(); count as usize];
        assert_ne!(GetRegisteredRawInputDevices(devices.as_mut_ptr(), &mut count, size), u32::MAX);
        devices
            .iter()
            .find(|d| d.usUsagePage == 1 && d.usUsage == usage)
            .expect("keyboard must remain registered")
            .hwndTarget as usize
    }
}

fn verify_registration(app: &mut WinitApp, event_loop: &EventLoop<AppUserEvent>) {
    let window = app.window.clone().unwrap();
    event_loop.listen_device_events(DeviceEvents::Never);
    let capture = app.gamepad.as_mut().unwrap();
    capture.attach_window(&window).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !capture.native_keyboard_enabled() {
        assert!(Instant::now() < deadline && !capture.keyboard_failed());
        std::thread::sleep(Duration::from_millis(1));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while !capture.gamepad_ready(deadline) {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(capture.name(), crate::input::capture::InputCapture::KEYBOARD_ONLY);
    let target = registered_keyboard_target();
    assert_ne!(target, 0);
    for backend in [InputBackendKind::RawInput, InputBackendKind::Winit, InputBackendKind::Auto] {
        let before = app.boot.app_config.input.clone();
        app.boot.app_config.input.backend = backend;
        app.apply_egui_input_config(&window, &before);
        assert_eq!(registered_keyboard_target(), target);
    }
    for enabled in [true, false] {
        let before = app.boot.app_config.input.clone();
        app.boot.app_config.input.keyboard_enabled = enabled;
        app.apply_egui_input_config(&window, &before);
        assert_eq!(registered_keyboard_target(), target);
    }
    // Exercise the owner-thread replacement even without a connected pad.
    let capture = app.gamepad.as_mut().unwrap();
    capture.replace_gamepad(None, gamepad_scratch_configs(&app.boot.profile_config.input)).unwrap();
    assert_eq!(registered_keyboard_target(), target);
}

fn verify_search_and_reserved_keys(app: &mut WinitApp) {
    let queue = app.gamepad.as_ref().unwrap().keyboard_ui.clone();
    let mut delivery = KeyboardDelivery::default();
    for raw_first in [true, false] {
        app.sync_keyboard_boundary();
        delivery.drained(queue.requests().0);
        let mut slash = stroke(KeyCode::Slash, false);
        slash.text = Some("/".into());
        delivery.receive(&queue, slash.physical_key, true, slash.timestamp, true);
        if raw_first {
            app.poll_keyboard();
        }
        assert_eq!(app.select.search.is_active(), raw_first);
        app.window_search_input(&slash, None);
        let mut letter = stroke(KeyCode::KeyA, false);
        letter.text = Some("a".into());
        app.window_search_input(&letter, None);
        delivery.receive(&queue, slash.physical_key, false, slash.timestamp, true);
        delivery.drained(queue.requests().0);
        for code in [KeyCode::KeyA, KeyCode::F1, KeyCode::F12] {
            let key = stroke(code, true);
            if code != KeyCode::KeyA {
                app.window_search_input(&stroke(code, false), None);
            }
            delivery.receive(&queue, key.physical_key, true, key.timestamp, true);
            delivery.receive(&queue, key.physical_key, false, key.timestamp, true);
        }
        app.poll_keyboard();
        assert_eq!(app.select.search.trimmed_query(), "a");
        assert!(app.screenshots.pending.take().is_some());
        let escape = stroke(KeyCode::Escape, false);
        app.window_search_input(&escape, None);
        for pressed in [true, false] {
            delivery.receive(&queue, escape.physical_key, pressed, escape.timestamp, true);
        }
        app.poll_keyboard();
        assert!(app.select.search.is_active());
        assert_eq!(app.select.search.trimmed_query(), "a");
        app.window_search_input(&escape, None);
        for pressed in [true, false] {
            delivery.receive(&queue, escape.physical_key, pressed, escape.timestamp, true);
        }
        app.poll_keyboard();
        assert!(!app.select.search.is_active());
    }
    for native in [true, false] {
        app.begin_key_config_edit(KeyMode::K7, TARGET);
        let before = format_play_binding(&app.boot.profile_config, KeyMode::K7, TARGET);
        assert!(!app.prepare_keyboard(&stroke(KeyCode::F1, native), false));
        assert!(app.select.key_config_edit.is_none());
        assert_eq!(format_play_binding(&app.boot.profile_config, KeyMode::K7, TARGET), before);
    }
}

fn verify_search_ownership(app: &mut WinitApp) {
    let queue = app.gamepad.as_ref().unwrap().keyboard_ui.clone();
    let mut delivery = KeyboardDelivery::default();
    let mut slash = stroke(KeyCode::Slash, false);
    slash.text = Some("/".into());
    let mut letter = stroke(KeyCode::KeyA, false);
    letter.text = Some("a".into());
    let original = app.boot.profile_config.input.clone();
    let bind = |app: &mut WinitApp, action, control| {
        apply_play_binding(
            &mut app.boot.profile_config.input,
            KeyMode::K7,
            KeyBindingTarget::Action { action, slot: KeyBindingSlot::KeyboardPrimary },
            control,
        )
        .unwrap();
        app.select.select_keys = SceneInputResolver::from_profile(&app.boot.profile_config.input);
    };
    for assigned in [false, true] {
        if assigned {
            bind(app, InputActionConfig::E1, "Slash");
        }
        for raw_first in [false, true] {
            app.sync_keyboard_boundary();
            delivery.drained(queue.requests().0);
            let e1 = if assigned { slash.clone() } else { stroke(KeyCode::KeyQ, true) };
            delivery.receive(&queue, e1.physical_key, true, e1.timestamp, true);
            if !assigned {
                delivery.receive(&queue, slash.physical_key, true, slash.timestamp, true);
            }
            if raw_first {
                app.poll_keyboard();
            }
            app.window_search_input(&slash, None);
            queue.editor_drained(queue.requests().1);
            app.poll_keyboard();
            assert!(!app.select.search.is_active());
            assert!(app.select_e_action_held());
            for key in [&e1, &slash] {
                delivery.receive(&queue, key.physical_key, false, key.timestamp, true);
            }
            app.poll_keyboard();
        }
    }
    bind(app, InputActionConfig::Screenshot, "A");
    app.set_search_mode(true);
    app.sync_keyboard_boundary();
    delivery.drained(queue.requests().0);
    app.window_search_input(&letter, None);
    for pressed in [true, false] {
        delivery.receive(&queue, letter.physical_key, pressed, letter.timestamp, true);
    }
    app.poll_keyboard();
    assert!(app.screenshots.pending.is_none());
    assert_eq!(app.select.search.trimmed_query(), "a");
    app.set_search_mode(false);
    // Search opens and closes in one redraw. The raw Escape and A must
    // not run again against the underlying song list.
    app.boot.profile_config.input = original.clone();
    bind(app, InputActionConfig::Screenshot, "A");
    app.sync_keyboard_boundary();
    delivery.drained(queue.requests().0);
    for key in [&slash, &letter, &stroke(KeyCode::Escape, false)] {
        app.window_search_input(key, None);
        for pressed in [true, false] {
            delivery.receive(&queue, key.physical_key, pressed, key.timestamp, true);
        }
    }
    app.poll_keyboard();
    assert!(!app.select.search.is_active());
    assert!(app.screenshots.pending.is_none());
    assert!(app.select.select_exit_hold_started_at.is_none());
    app.boot.profile_config.input = original;
    app.select.select_keys = SceneInputResolver::from_profile(&app.boot.profile_config.input);
    app.sync_keyboard_boundary();
    delivery.drained(queue.requests().0);
    let shift = stroke(KeyCode::ShiftLeft, false);
    for key in [&shift, &slash] {
        for pressed in [true, false] {
            delivery.receive(&queue, key.physical_key, pressed, key.timestamp, true);
        }
    }
    app.poll_keyboard();
    app.window_search_input(&shift, None);
    app.window_search_input(&slash, None);
    queue.editor_drained(queue.requests().1);
    app.poll_keyboard();
    assert!(app.select.search.is_active());
    assert_eq!(app.select.search.trimmed_query(), "");
    app.set_search_mode(false);
    app.sync_keyboard_boundary();
    for raw_first in [false, true] {
        for code in [KeyCode::Slash, KeyCode::F12] {
            app.sync_keyboard_boundary();
            delivery.drained(queue.requests().0);
            let command = stroke(code, true);
            let mut repeat = letter.clone();
            repeat.repeat = true;
            if !raw_first {
                app.window_search_input(&letter, None);
                app.window_search_input(&repeat, None);
            }
            for pressed in [true, true, false] {
                delivery.receive(&queue, command.physical_key, pressed, command.timestamp, true);
            }
            app.poll_keyboard();
            if raw_first {
                app.window_search_input(&letter, None);
                app.window_search_input(&repeat, None);
            }
            assert!(app.select.search.is_active());
            assert_eq!(app.select.search.trimmed_query(), "");
        }
        assert!(app.screenshots.pending.take().is_some());
        app.set_search_mode(false);
    }
}

fn verify_editor_priority(app: &mut WinitApp) {
    app.play.play_option_input =
        Some(play_option_input_for(&app.boot.profile_config.input, KeyMode::K7));
    app.viewer_waiting = true;
    app.sync_keyboard_boundary();
    let queue = app.gamepad.as_ref().unwrap().keyboard_ui.clone();
    let mut delivery = KeyboardDelivery::default();
    delivery.drained(queue.requests().0);
    for code in [KeyCode::KeyQ, KeyCode::KeyW] {
        for raw_first in [true, false] {
            let key = stroke(code, true);
            assert!(app.play_owns_stroke(&key));
            if raw_first {
                delivery.receive(&queue, key.physical_key, true, key.timestamp, true);
            }
            app.ui.egui.as_mut().unwrap().stage_editor_text_for_test(&queue);
            if !raw_first {
                delivery.receive(&queue, key.physical_key, true, key.timestamp, true);
            }
            delivery.receive(&queue, key.physical_key, false, key.timestamp, true);
            queue.editor_drained(queue.requests().1);
            app.poll_keyboard();
            assert!(!app.ui.egui.as_ref().unwrap().has_editor_text_for_test());
        }
    }
    // Raw make and break both reached the previous redraw, with no
    // companion WindowEvent until after the redraw returned.
    assert!(!app.input.keyboard.editor_owned);
    let key = stroke(KeyCode::KeyQ, true);
    for pressed in [true, false] {
        delivery.receive(&queue, key.physical_key, pressed, key.timestamp, true);
    }
    app.poll_keyboard();
    app.ui.egui.as_mut().unwrap().stage_editor_text_for_test(&queue);
    queue.editor_drained(queue.requests().1);
    app.poll_keyboard();
    assert!(!app.ui.egui.as_ref().unwrap().has_editor_text_for_test());
    app.ui.egui.as_mut().unwrap().stage_editor_text_for_test(&queue);
    queue.editor_drained(queue.requests().1);
    app.poll_keyboard();
    assert!(app.ui.egui.as_ref().unwrap().has_editor_text_for_test());
}

#[test]
#[ignore = "requires an isolated Windows event loop and hidden window"]
fn both_listeners_use_capture_even_when_gameplay_keyboard_is_disabled() {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = true;
    boot.app_config.input.gamepad_backend = GamepadBackendKind::RawInput;
    let mut bridge = crate::input::rawinput::RawInputBridge::new();
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (entered, blocked) = std::sync::mpsc::channel();
    let (resume, paused) = std::sync::mpsc::channel();
    let paused = std::sync::Mutex::new(paused);
    bridge.registration_probe = Some(Arc::new(move || {
        match attempts.fetch_add(1, Ordering::SeqCst) {
            0 => anyhow::bail!("simulated startup HID failure"),
            1 | 2 => {
                entered.send(())?;
                paused.lock().unwrap().recv_timeout(Duration::from_secs(5))?;
            }
            _ => {}
        }
        Ok(())
    }));
    boot.app_config.input.keyboard_enabled = false;
    boot.app_config.input.backend = InputBackendKind::Auto;
    let (tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        tx,
        Some(bridge),
    )
    .unwrap();
    app.viewer_mode = false;
    app.viewer_waiting = false;
    app.ui.focused = true;
    #[allow(deprecated)]
    let window =
        event_loop.create_window(Window::default_attributes().with_visible(false)).unwrap();
    app.ui.egui = Some(EguiLayer::new(&window, false, vec![], app.jobs.ir_manual.clone()));
    app.window = Some(Arc::new(window));
    verify_registration(&mut app, &event_loop);
    let configs = gamepad_scratch_configs(&app.boot.profile_config.input);
    let capture = app.gamepad.as_mut().unwrap();
    assert!(!capture.has_gamepad_backend());
    let hwnd = registered_keyboard_target();
    capture.replace_gamepad(Some(GamepadBackendKind::RawInput), configs).unwrap();
    // Registration cannot finish before this call returns and we signal it.
    blocked.recv_timeout(Duration::from_secs(5)).unwrap();
    capture.keyboard_ui.defer_editor();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !capture.keyboard_ui.take().2 {
        assert!(Instant::now() < deadline, "keyboard pump stalled with HID");
        std::thread::sleep(Duration::from_millis(1));
    }
    resume.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !capture.gamepad_ready(deadline) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while !capture.has_gamepad_backend() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(capture.native_keyboard_enabled() && !capture.keyboard_failed());
    assert_eq!(registered_keyboard_target(), hwnd);
    assert_eq!(registered_target(5), hwnd);
    capture.replace_gamepad(Some(GamepadBackendKind::RawInput), configs).unwrap();
    blocked.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(!capture.gamepad_ready(Instant::now() + Duration::from_secs(5)));
    assert!(capture.gamepad_ready(Instant::now()));
    assert!(capture.pad_request_pending());
    resume.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while capture.pad_request_pending() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(capture.name(), crate::input::capture::InputCapture::KEYBOARD_ONLY);
    assert_eq!(registered_keyboard_target(), hwnd);
    verify_search_and_reserved_keys(&mut app);
    verify_search_ownership(&mut app);
    let queue = app.gamepad.as_ref().unwrap().keyboard_ui.clone();
    let mut delivery = KeyboardDelivery::default();
    assert!(app.uses_raw_keyboard());
    assert_eq!(app.keyboard_input_backend(), None);
    for egui in [true, false] {
        apply_play_binding(&mut app.boot.profile_config.input, KeyMode::K7, TARGET, "RControl")
            .unwrap();
        if egui {
            app.ui.egui.as_mut().unwrap().listen_for_test(KeyMode::K7, TARGET);
        } else {
            app.begin_key_config_edit(KeyMode::K7, TARGET);
        }
        app.sync_keyboard_boundary();
        delivery.drained(queue.requests().0);
        let key = stroke(KeyCode::CapsLock, true);
        delivery.receive(&queue, key.physical_key, true, key.timestamp, true);
        delivery.receive(&queue, key.physical_key, true, key.timestamp, true);
        delivery.receive(&queue, key.physical_key, false, key.timestamp, true);
        app.poll_keyboard();
        assert_eq!(format_play_binding(&app.boot.profile_config, KeyMode::K7, TARGET), "CapsLock");
        assert!(!app.ui.egui.as_ref().unwrap().key_config_listening());
        assert!(app.select.key_config_edit.is_none());
        assert!(!app.input.keyboard_key_held("CapsLock"));
        app.window_search_input(&stroke(KeyCode::Slash, false), None);
        queue.editor_drained(queue.requests().1);
        app.poll_keyboard();
        assert!(!app.select.search.is_active() && !app.search_text_active());
    }
    delivery.drained(queue.requests().0);
    app.set_search_mode(true);
    app.ui.egui.as_mut().unwrap().listen_for_test(KeyMode::K7, TARGET);
    app.sync_keyboard_boundary();
    delivery.drained(queue.requests().0);
    let bind = stroke(KeyCode::CapsLock, true);
    for pressed in [true, false] {
        delivery.receive(&queue, bind.physical_key, pressed, bind.timestamp, true);
    }
    app.poll_keyboard();
    let mut text = stroke(KeyCode::KeyA, false);
    text.text = Some("a".into());
    app.window_search_input(&text, None);
    queue.editor_drained(queue.requests().1);
    app.poll_keyboard();
    assert_eq!(app.select.search.trimmed_query(), "");
    app.set_search_mode(false);
    app.sync_keyboard_boundary();
    delivery.drained(queue.requests().0);
    let shift = stroke(KeyCode::ShiftLeft, true);
    app.input.clear_skin_press_edges();
    delivery.receive(&queue, shift.physical_key, true, shift.timestamp, true);
    app.poll_keyboard();
    app.reconcile_keyboard_modifier_releases();
    assert!(app.input.keyboard_key_held("LShift"));
    assert!(bmz_skin::lua_keyboard_pressed(&app.input.skin_keyboard_presses, 59));
    delivery.receive(&queue, shift.physical_key, false, shift.timestamp, true);
    app.poll_keyboard();
    assert!(!app.input.keyboard_key_held("LShift"));

    for native in [false, true] {
        let mut key = stroke(KeyCode::ShiftLeft, native);
        app.input.clear_skin_press_edges();
        app.dispatch_keyboard(&key, false, false, true, None);
        assert_eq!(app.input.skin_keyboard_presses, [0; 4]);
        assert!(!app.input.keyboard_key_held("LShift"));
        app.dispatch_keyboard(&key, false, false, false, None);
        assert!(app.input.keyboard_key_held("LShift"));
        assert!(bmz_skin::lua_keyboard_pressed(&app.input.skin_keyboard_presses, 59));
        for legacy in [true, false] {
            app.boot.profile_config.skin.legacy_lua_keycodes = legacy;
            let AppSceneSnapshot::Select(frame) = app.scene_snapshot() else {
                panic!("expected Select");
            };
            assert_eq!(frame.skin_input.lua_input.legacy_keycodes, legacy);
            assert!(bmz_skin::lua_keyboard_pressed(&frame.skin_input.keyboard, 59));
            assert!(bmz_skin::lua_keyboard_pressed(
                &frame.skin_input.lua_input.keyboard_presses,
                59
            ));
        }
        app.input.clear_skin_press_edges();
        key.repeat = true;
        app.dispatch_keyboard(&key, false, false, false, None);
        assert_eq!(app.input.skin_keyboard_presses, [0; 4]);
        key.repeat = false;
        key.state = ElementState::Released;
        assert!(!app.prepare_keyboard(&key, false));
        app.dispatch_keyboard(&key, false, false, true, None);
        assert!(!app.input.keyboard_key_held("LShift"));
        assert!(!bmz_skin::lua_keyboard_pressed(&app.input.skin_keyboard(), 59));
    }

    // F1 still toggles BMZ's menu. Its make and break never become game holds.
    for _ in 0..2 {
        let mut menu = stroke(KeyCode::F1, true);
        app.input.clear_skin_press_edges();
        assert!(!app.prepare_keyboard(&menu, false));
        app.dispatch_keyboard(&menu, false, false, false, None);
        assert!(bmz_skin::lua_keyboard_pressed(&app.input.skin_keyboard_presses, 131));
        assert!(bmz_skin::lua_keyboard_pressed(&app.input.skin_keyboard(), 131));
        assert!(!app.input.keyboard_key_held("F1"));
        menu.state = ElementState::Released;
        assert!(!app.prepare_keyboard(&menu, false));
        assert!(!bmz_skin::lua_keyboard_pressed(&app.input.skin_keyboard(), 131));
    }

    // Cancel owns the break, even once the next target is armed.
    app.begin_key_config_edit(KeyMode::K7, TARGET);
    app.sync_keyboard_boundary();
    delivery.drained(queue.requests().0);
    let cancel = stroke(KeyCode::Escape, true);
    delivery.receive(&queue, cancel.physical_key, true, cancel.timestamp, true);
    app.poll_keyboard();
    assert!(app.select.key_config_edit.is_none());
    app.begin_key_config_edit(KeyMode::K7, TARGET);
    app.sync_keyboard_boundary();
    delivery.drained(queue.requests().0);
    delivery.receive(&queue, cancel.physical_key, true, cancel.timestamp, true);
    delivery.receive(&queue, cancel.physical_key, false, cancel.timestamp, true);
    app.poll_keyboard();
    assert!(app.select.key_config_edit.is_some());
    assert!(app.select.select_exit_hold_started_at.is_none());

    let before = app.boot.app_config.input.clone();
    app.boot.app_config.input.backend = InputBackendKind::Winit;
    app.apply_egui_input_config(&app.window.clone().unwrap(), &before);
    assert!(app.select.key_config_edit.is_none());
    assert!(!app.uses_raw_keyboard());
    app.begin_key_config_edit(KeyMode::K7, TARGET);
    assert!(app.prepare_keyboard(&stroke(KeyCode::ControlRight, false), false));
    assert_eq!(format_play_binding(&app.boot.profile_config, KeyMode::K7, TARGET), "RControl");
    let before = app.boot.app_config.input.clone();
    app.boot.app_config.input.backend = InputBackendKind::RawInput;
    app.apply_egui_input_config(&app.window.clone().unwrap(), &before);
    verify_editor_priority(&mut app);
}
