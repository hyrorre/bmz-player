//! App-level checks for the pre-READY E3 quick rearrange.
//!
//! `route_keyboard_input` cannot be driven here because a winit `KeyEvent` cannot be built
//! on Windows without a window. `route_key` therefore repeats the play-hold part of that
//! router in the same order: `track_control`, then `sync_play_control_holds_from_pressed_controls`
//! (which sets `play_e3_held` before the edge is read), then `update_play_hold_controls`.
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
    LoadingApp { app, path, copy, _data: data }
}

/// Mirrors the play-hold part of `route_keyboard_input` for one key. Returns whether the
/// play was stopped by the hold controls.
fn route_key(app: &mut WinitApp, key: KeyCode, pressed: bool, repeat: bool) -> bool {
    let physical_key = PhysicalKey::Code(key);
    let state = if pressed { ElementState::Pressed } else { ElementState::Released };
    let repeat = app.input.keyboard_repeat(physical_key, repeat);
    let event = ControlInputEvent::keyboard_parts(physical_key, state, repeat);
    app.input.track_control(&event);
    let input = app.resolve_control_event(event);
    app.sync_play_control_holds_from_pressed_controls();
    app.update_play_hold_controls(&input).stopped
}

fn case_fresh_e3_press_while_loading_requests_retry(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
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
    let app = &mut fixture.app;
    app.play.play_ready_sound_started_at = Some(Instant::now());

    assert!(!route_key(app, KeyCode::KeyE, true, false));

    assert!(app.play.play_e3_held);
    assert!(!app.play.pre_start_rearrange_requested);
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
}
