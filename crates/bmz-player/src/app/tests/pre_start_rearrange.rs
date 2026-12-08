//! App-level checks for the pre-READY quick retry: the E3 shortcut (opt-in setting) and the
//! quick-retry controls accepted during the exit fade of a pre-start abort.
//!
//! `route_keyboard_input` cannot be driven here because a winit `KeyEvent` cannot be built
//! on Windows without a window. `route_key` therefore repeats the play part of that router
//! in the same order: `track_control`, then `sync_play_control_holds_from_pressed_controls`
//! (which sets `play_e3_held` before the edge is read), then the quick-retry check while an
//! ending is running, then `update_play_hold_controls` (skipped during an ending).
use super::course_transitions::active_course;
use super::*;
use crate::app::input_runtime::ControlInputEvent;
use bmz_core::course::{CourseDefinition, CourseKind};
use bmz_render::renderer::SurfaceSize;
use winit::event::ElementState;
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::platform::windows::EventLoopBuilderExtWindows;

const E2_KEY: &str = "W";
const E3_KEY: &str = "E";
const E1_KEY: &str = "Q";

struct LoadingApp {
    app: Box<WinitApp>,
    path: std::path::PathBuf,
    copy: std::path::PathBuf,
    // Kept last so the profile directory outlives the app.
    _data: crate::bootstrap::profile_tests::ProfileTestDir,
}

impl LoadingApp {
    fn cleanup(self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(&self.copy);
    }
}

/// A K7 chart is registered and `pending_play_start` is set with no `active_play`, i.e. the
/// play is still loading.
fn new_loading_app(event_loop: &EventLoop<AppUserEvent>) -> LoadingApp {
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut boot, path, copy) = super::boot_chart::registered_charts(&data);
    boot.app_config.input.gamepad_enabled = false;
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions::default(),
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
    app.renderer.attach_offscreen(SurfaceSize { width: 32, height: 32 }).unwrap();
    app.viewer_mode = false;
    app.viewer_waiting = false;
    app.integrations.last_scene_kind = Some(AppSceneKind::Play);
    app.boot.profile_config.activate_play_mode(KeyMode::K7);
    app.boot.profile_config.sync_active_play_mode();
    let snapshot = RenderSnapshot::default();
    app.play.last_started_chart_id = Some(chart_id);
    app.play.pending_play_start = Some(PendingPlayStart::from_snapshot(
        chart_id,
        PlayStartOptions::default(),
        &snapshot,
        &app.boot.profile_config,
        KeyMode::K7,
        KeyMode::K7,
        Default::default(),
    ));
    app.play.play_option_input =
        Some(play_option_input_for(&app.boot.profile_config.input, KeyMode::K7));
    assert!(app.play.active_play.is_none());
    assert!(app.play.pending_play_start.is_some());
    let input = app.play.play_option_input.as_ref().unwrap();
    assert!(input.is_action(
        W_KEYBOARD_DEVICE_ID,
        &PhysicalControl::KeyboardKey(E2_KEY.into()),
        InputActionConfig::E2
    ));
    assert!(input.is_action(
        W_KEYBOARD_DEVICE_ID,
        &PhysicalControl::KeyboardKey(E3_KEY.into()),
        InputActionConfig::E3
    ));
    assert!(input.is_action(
        W_KEYBOARD_DEVICE_ID,
        &PhysicalControl::KeyboardKey(E1_KEY.into()),
        InputActionConfig::E1
    ));
    assert!(!app.boot.profile_config.play.pre_start_e3_quick_retry);
    LoadingApp { app, path, copy, _data: data }
}

/// Mirrors the play part of `route_keyboard_input` for one key. Returns whether the
/// play was stopped by the hold controls.
fn route_key(app: &mut WinitApp, key: KeyCode, pressed: bool, repeat: bool) -> bool {
    let physical_key = PhysicalKey::Code(key);
    let state = if pressed { ElementState::Pressed } else { ElementState::Released };
    let repeat = app.input.keyboard_repeat(physical_key, repeat);
    let event = ControlInputEvent::keyboard_parts(physical_key, state, repeat);
    app.input.track_control(&event);
    let input = app.resolve_control_event(event);
    app.sync_play_control_holds_from_pressed_controls();
    if should_route_quick_retry_input(
        input.pressed(),
        input.repeat(),
        app.play.play_ending.is_some(),
    ) && app.handle_quick_retry_control(&input)
    {
        return false;
    }
    if app.play.play_ending.is_some() {
        return false;
    }
    app.update_play_hold_controls(&input).stopped
}

fn enable_e3_shortcut(app: &mut WinitApp) {
    app.boot.profile_config.play.pre_start_e3_quick_retry = true;
}

/// A retry started: the ending is gone and the play is loading again.
fn assert_retry_started(app: &WinitApp) {
    assert!(app.play.play_ending.is_none());
    assert!(app.play.pending_play_start.is_some());
    assert!(!app.play.pre_start_rearrange_requested);
}

fn assert_pre_start_abort_ending(app: &WinitApp) {
    let ending = app.play.play_ending.as_ref().expect("pre-start abort ending");
    assert!(ending.pre_start_abort);
    assert!(!ending.failed);
    assert_eq!(ending.completion, PlayEndingCompletion::Select);
}

fn case_fresh_e3_press_while_loading_requests_retry(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    enable_e3_shortcut(&mut fixture.app);
    let app = &mut fixture.app;
    assert!(!app.play.pre_start_rearrange_requested);

    assert!(!route_key(app, KeyCode::KeyE, true, false));

    assert!(app.play.play_e3_held);
    assert!(app.play.pre_start_rearrange_requested);
    assert!(app.play.pending_play_start.is_some());
    assert!(app.play.active_play.is_none());
    fixture.cleanup();
}

fn case_e3_key_repeat_while_loading_does_not_request(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    enable_e3_shortcut(&mut fixture.app);
    let app = &mut fixture.app;

    // The first press is a real press. Clear its request so only the repeat is judged.
    assert!(!route_key(app, KeyCode::KeyE, true, false));
    assert!(app.play.pre_start_rearrange_requested);
    app.play.pre_start_rearrange_requested = false;

    // The key is still held, so the router reports this as a key repeat.
    assert!(!route_key(app, KeyCode::KeyE, true, true));

    assert!(app.play.play_e3_held);
    assert!(!app.play.pre_start_rearrange_requested);
    fixture.cleanup();
}

fn case_e2_then_e3_while_loading_aborts_without_request(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    enable_e3_shortcut(&mut fixture.app);
    let app = &mut fixture.app;

    assert!(!route_key(app, KeyCode::KeyW, true, false));
    assert!(app.play.play_e2_held);
    assert!(!app.play.pre_start_rearrange_requested);

    assert!(route_key(app, KeyCode::KeyE, true, false));

    assert!(app.play.play_ending.is_some());
    assert!(!app.play.pre_start_rearrange_requested);
    fixture.cleanup();
}

fn case_ignored_for_course_and_autoplay_while_loading(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    enable_e3_shortcut(&mut fixture.app);
    let course_id = 1;
    let definition = CourseDefinition {
        key: "pre-start-rearrange".into(),
        title: "Pre-start rearrange".into(),
        kind: CourseKind::Course,
        entries: Vec::new(),
        constraints: Default::default(),
        trophies: Vec::new(),
        release: false,
    };
    let app = &mut fixture.app;

    // Course play: a fresh E3 press must not request a retry.
    app.play.active_course = Some(active_course(course_id, &definition, 0));
    assert!(!route_key(app, KeyCode::KeyE, true, false));
    assert!(!app.play.pre_start_rearrange_requested);
    assert!(!route_key(app, KeyCode::KeyE, false, false));
    app.play.active_course = None;

    // Autoplay: same check.
    app.result.last_play_session_mode = SessionMode::Autoplay;
    assert!(!route_key(app, KeyCode::KeyE, true, false));
    assert!(!app.play.pre_start_rearrange_requested);
    assert!(app.play.play_e3_held);
    fixture.cleanup();
}

fn case_ignored_after_ready_started(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    enable_e3_shortcut(&mut fixture.app);
    let app = &mut fixture.app;
    app.play.play_ready_sound_started_at = Some(Instant::now());

    assert!(!route_key(app, KeyCode::KeyE, true, false));

    assert!(app.play.play_e3_held);
    assert!(!app.play.pre_start_rearrange_requested);
    fixture.cleanup();
}

fn case_e3_does_nothing_while_the_setting_is_off(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;

    assert!(!route_key(app, KeyCode::KeyE, true, false));
    assert!(app.play.play_e3_held);
    assert!(!app.play.pre_start_rearrange_requested);
    assert!(app.play.play_ending.is_none());
    assert!(app.play.pending_play_start.is_some());
    assert!(!route_key(app, KeyCode::KeyE, false, false));

    // E2+E3 still aborts as on main.
    assert!(!route_key(app, KeyCode::KeyW, true, false));
    assert!(route_key(app, KeyCode::KeyE, true, false));
    assert_pre_start_abort_ending(app);
    assert!(!app.play.pre_start_rearrange_requested);
    fixture.cleanup();
}

fn case_request_is_dropped_when_the_setting_turns_off(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;
    enable_e3_shortcut(app);
    assert!(!route_key(app, KeyCode::KeyE, true, false));
    assert!(app.play.pre_start_rearrange_requested);

    app.boot.profile_config.play.pre_start_e3_quick_retry = false;
    assert!(!app.apply_pending_pre_start_rearrange());
    assert!(!app.play.pre_start_rearrange_requested);
    assert!(app.play.pending_play_start.is_some());
    fixture.cleanup();
}

/// The setting is off in every case below: the abort retry is always on.
fn case_escape_abort_then_e1_press_retries(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;

    assert!(app.stop_play_like_escape("test escape during loading"));
    assert_pre_start_abort_ending(app);
    assert!(app.play.active_play.is_none());

    assert!(!route_key(app, KeyCode::KeyQ, true, false));
    assert_retry_started(app);
    fixture.cleanup();
}

fn case_e2_e3_abort_then_e2_press_retries(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;

    assert!(!route_key(app, KeyCode::KeyW, true, false));
    assert!(route_key(app, KeyCode::KeyE, true, false));
    assert_pre_start_abort_ending(app);

    // A key repeat of a key still held from the chord must not retry.
    assert!(!route_key(app, KeyCode::KeyW, true, true));
    assert_pre_start_abort_ending(app);

    // Release and press E2 again: a fresh press retries.
    assert!(!route_key(app, KeyCode::KeyW, false, false));
    assert!(!route_key(app, KeyCode::KeyE, false, false));
    assert_pre_start_abort_ending(app);
    assert!(!route_key(app, KeyCode::KeyW, true, false));
    assert_retry_started(app);
    fixture.cleanup();
}

fn case_e4_press_after_abort_retries(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;

    assert!(app.stop_play_like_escape("test escape during loading"));
    assert!(!route_key(app, KeyCode::KeyR, true, false));
    assert_retry_started(app);
    fixture.cleanup();
}

fn case_abort_without_press_stays_in_the_ending(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;

    assert!(app.stop_play_like_escape("test escape during loading"));
    // Keys with no quick-retry meaning (E3, a release) leave the ending alone.
    assert!(!route_key(app, KeyCode::KeyE, true, false));
    assert!(!route_key(app, KeyCode::KeyE, false, false));
    assert!(!route_key(app, KeyCode::KeyQ, false, false));
    assert_pre_start_abort_ending(app);
    assert!(!app.play.pre_start_rearrange_requested);
    fixture.cleanup();
}

fn case_course_abort_does_not_retry(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let definition = CourseDefinition {
        key: "pre-start-abort-course".into(),
        title: "Pre-start abort course".into(),
        kind: CourseKind::Course,
        entries: Vec::new(),
        constraints: Default::default(),
        trophies: Vec::new(),
        release: false,
    };
    let app = &mut fixture.app;
    app.play.active_course = Some(active_course(1, &definition, 0));

    assert!(app.stop_play_like_escape("test escape during course loading"));
    assert!(app.play.play_ending.is_some());
    for key in [KeyCode::KeyQ, KeyCode::KeyW, KeyCode::KeyR] {
        assert!(!route_key(app, key, true, false));
        assert!(!route_key(app, key, false, false));
    }
    assert!(app.play.play_ending.as_ref().is_some_and(|ending| ending.pre_start_abort));
    fixture.cleanup();
}

fn case_autoplay_abort_does_not_retry(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;
    app.result.last_play_session_mode = SessionMode::Autoplay;

    assert!(app.stop_play_like_escape("test escape during autoplay loading"));
    assert!(!route_key(app, KeyCode::KeyQ, true, false));
    assert!(app.play.play_ending.is_some());
    fixture.cleanup();
}

/// winit allows only one `EventLoop` per process, so every case shares this one loop.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn pre_start_rearrange_app_cases() {
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    case_fresh_e3_press_while_loading_requests_retry(&event_loop);
    case_e3_key_repeat_while_loading_does_not_request(&event_loop);
    case_e2_then_e3_while_loading_aborts_without_request(&event_loop);
    case_ignored_for_course_and_autoplay_while_loading(&event_loop);
    case_ignored_after_ready_started(&event_loop);
    case_e3_does_nothing_while_the_setting_is_off(&event_loop);
    case_request_is_dropped_when_the_setting_turns_off(&event_loop);
    case_escape_abort_then_e1_press_retries(&event_loop);
    case_e2_e3_abort_then_e2_press_retries(&event_loop);
    case_e4_press_after_abort_retries(&event_loop);
    case_abort_without_press_stays_in_the_ending(&event_loop);
    case_course_abort_does_not_retry(&event_loop);
    case_autoplay_abort_does_not_retry(&event_loop);
}
