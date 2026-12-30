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
use crate::app::integrations::{clear_obs_notice_log, obs_notice_log};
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
    app.boot.profile_config.activate_play_mode(bmz_core::key_mode::InputKeyMode::K7);
    app.boot.profile_config.sync_active_play_mode();
    let snapshot = RenderSnapshot::default();
    app.play.last_started_chart_id = Some(chart_id);
    app.play.pending_play_start = Some(PendingPlayStart::from_snapshot(
        chart_id,
        PlayStartOptions::default(),
        &snapshot,
        &app.boot.profile_config,
        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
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

fn mark_pending_as_replay(app: &mut WinitApp) {
    let pending = app.play.pending_play_start.as_mut().expect("pending play start");
    pending.options.replay_player = Some(bmz_gameplay::replay::ReplayPlayer::default());
}

fn case_replay_abort_does_not_retry(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;
    mark_pending_as_replay(app);

    assert!(app.stop_play_like_escape("test escape during replay loading"));
    assert_pre_start_abort_ending(app);
    assert!(app.play.play_ending.as_ref().unwrap().pre_start_abort_replay);
    for key in [KeyCode::KeyQ, KeyCode::KeyW, KeyCode::KeyR] {
        assert!(!route_key(app, key, true, false));
        assert!(!route_key(app, key, false, false));
    }
    assert!(app.play.play_ending.as_ref().is_some_and(|ending| ending.pre_start_abort));
    assert!(app.play.pending_play_start.as_ref().unwrap().options.replay_player.is_some());
    fixture.cleanup();
}

fn case_e3_is_ignored_for_replay_while_loading(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    enable_e3_shortcut(&mut fixture.app);
    let app = &mut fixture.app;
    mark_pending_as_replay(app);

    assert!(!route_key(app, KeyCode::KeyE, true, false));
    assert!(app.play.play_e3_held);
    assert!(!app.play.pre_start_rearrange_requested);
    assert!(app.play.play_ending.is_none());
    fixture.cleanup();
}

fn case_e3_is_ignored_in_autoplay_folder_while_loading(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    enable_e3_shortcut(&mut fixture.app);
    let app = &mut fixture.app;
    app.select.autoplay_folder = Some(AutoplayFolderSession { chart_ids: vec![], next_index: 0 });

    assert!(!route_key(app, KeyCode::KeyE, true, false));
    assert!(!app.play.pre_start_rearrange_requested);
    fixture.cleanup();
}

/// A loading abort keeps the pending lane's Classic HS in the profile when it is retried.
fn case_loading_abort_retry_saves_pending_hispeed(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;
    let pending = app.play.pending_play_start.as_mut().unwrap();
    pending.lane.hispeed_mode = HispeedMode::Classic;
    pending.lane.base_hispeed_mode = HispeedMode::Classic;
    pending.lane.hispeed = 1.75;
    let expected = pending.lane.display_hispeed();
    app.boot.profile_config.lane.hispeed = 1.0;
    app.boot.profile_config.sync_active_play_mode();

    assert!(app.stop_play_like_escape("test escape during loading"));
    assert!(!route_key(app, KeyCode::KeyQ, true, false));
    assert_retry_started(app);
    // The retry may switch the active play mode, so read the K7 entry it saved to.
    let saved = app.boot.profile_config.play_mode[KeyMode::K7.play_map_key()].hispeed;
    assert!(
        (saved - expected).abs() < 0.01,
        "retry must save the pending HS {expected}, got {saved}"
    );
    fixture.cleanup();
}

/// Holds E1+E2 until the play-exit hold elapses, the way the frame loop fires it.
fn hold_e1_e2_until_abort(app: &mut WinitApp) {
    assert!(!route_key(app, KeyCode::KeyQ, true, false));
    assert!(!route_key(app, KeyCode::KeyW, true, false));
    assert!(app.play.play_e1_held && app.play.play_e2_held);
    assert!(app.play.play_exit_hold_started_at.is_some());
    assert!(!app.stop_play_if_exit_hold_elapsed(), "the hold must not fire immediately");
    assert!(app.play.play_ending.is_none());
    let hold = Duration::from_millis(u64::from(app.boot.profile_config.play.play_exit_hold_ms) + 1);
    app.play.play_exit_hold_started_at = Some(Instant::now() - hold);
    assert!(app.stop_play_if_exit_hold_elapsed());
    assert_pre_start_abort_ending(app);
}

fn release_e1_e2(app: &mut WinitApp) {
    assert!(!route_key(app, KeyCode::KeyQ, false, false));
    assert!(!route_key(app, KeyCode::KeyW, false, false));
}

/// Installs an opened session as `active_play` while `pending_play_start` stays set, as the
/// loading path does before READY.
fn install_active_session(app: &mut WinitApp, audio: &AudioRuntime, chart_id: i64) {
    let prepared = crate::screens::play_start::prepare_play_session_for_chart_with_winit_input(
        &app.boot.library_db,
        &app.boot.app_config,
        &app.boot.profile_config,
        chart_id,
        PlayStartOptions::default(),
    )
    .unwrap();
    let started = open_prepared_winit_play_session(&app.boot.score_db, audio, prepared).unwrap();
    app.play.active_play = Some(started);
}

/// Waits for the preload that is pending now and keeps it as the loaded session.
/// Returns the arrangement the preload settled on.
fn wait_for_preload(app: &mut WinitApp) -> AppliedArrange {
    // A fast worker may already have been polled into the loaded session (the E2 retry polls
    // at its end), so only wait when the preload is still pending.
    if let Some(preloaded) = &app.play.preloaded_play_session {
        return preloaded.preloaded.applied_arrange.clone();
    }
    if let Some(active) = &app.play.active_play {
        return active.running.applied_arrange.clone();
    }
    let pending = app.play.pending_play_preload.take().expect("a play preload is pending");
    let preloaded = pending.rx.recv_timeout(Duration::from_secs(15)).unwrap().result.unwrap();
    let arrange = preloaded.preloaded.applied_arrange.clone();
    app.play.preloaded_play_session = Some(preloaded);
    arrange
}

/// Stage 1: E1+E2 held before the start aborts. Releasing both does not retry; a fresh E1
/// press retries, then the same is repeated and a fresh E2 press retries.
fn case_hold_abort_then_e1_then_e2_retry(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;
    clear_obs_notice_log();

    hold_e1_e2_until_abort(app);
    assert_eq!(obs_notice_log(), ["play_ended"]);
    release_e1_e2(app);
    assert_pre_start_abort_ending(app);
    assert!(app.play.pending_play_start.is_some());
    assert_eq!(obs_notice_log(), ["play_ended"], "releasing both keys must not retry");

    assert!(!route_key(app, KeyCode::KeyQ, true, false));
    assert_retry_started(app);
    assert_eq!(obs_notice_log(), ["play_ended", "retry_play"]);

    // Second attempt: abort again, then E2 retries.
    assert!(!route_key(app, KeyCode::KeyQ, false, false));
    hold_e1_e2_until_abort(app);
    release_e1_e2(app);
    assert_pre_start_abort_ending(app);
    assert_eq!(obs_notice_log(), ["play_ended", "retry_play", "play_ended"]);
    assert!(!route_key(app, KeyCode::KeyW, true, false));
    assert_retry_started(app);
    assert_eq!(obs_notice_log(), ["play_ended", "retry_play", "play_ended", "retry_play"]);
    fixture.cleanup();
}

/// Stage 2: the abort happens while the READY animation runs with an installed session.
fn case_abort_during_ready_then_retry(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let audio = AudioRuntime::open(&fixture.app.boot.app_config.audio).unwrap();
    let app = &mut fixture.app;
    let chart_id = app.play.last_started_chart_id.unwrap();
    install_active_session(app, &audio, chart_id);
    app.play.play_ready_sound_started_at = Some(Instant::now());
    assert!(app.play.active_play.is_some());
    assert!(app.play.play_ready_sound_started_at.is_some());
    clear_obs_notice_log();

    hold_e1_e2_until_abort(app);
    release_e1_e2(app);
    assert_pre_start_abort_ending(app);
    assert_eq!(obs_notice_log(), ["play_ended"]);

    // E2 retry keeps the running session's arrangement, so the #RANDOM choices are applied.
    assert!(!route_key(app, KeyCode::KeyW, true, false));
    assert_retry_started(app);
    assert!(app.play.active_play.is_none());
    let options = &app.play.pending_play_start.as_ref().unwrap().options;
    assert!(options.bms_random_choices.is_some(), "E2 must reproduce the running arrangement");
    assert_eq!(obs_notice_log(), ["play_ended", "retry_play"]);
    fixture.cleanup();
}

/// Stage 3: the arrangement settled by the preload before the abort is kept.
/// E2 reproduces its seed and #RANDOM choices; E1 keeps the settings and re-rolls the pattern.
fn case_abort_keeps_settled_arrange_for_e2_and_e1(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    let app = &mut fixture.app;
    let chart_id = app.play.last_started_chart_id.unwrap();

    // The real preload settles a seeded Random arrangement; no session is installed.
    app.start_play_preload(
        chart_id,
        PlayStartOptions {
            arrange: ArrangeOption::Random,
            arrange_seed: Some(0x5EED),
            ..Default::default()
        },
    );
    let settled = wait_for_preload(app);
    let sha = app.boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
    assert!(settled.seed.is_some(), "the settled arrangement must carry a seed");
    assert!(app.play.active_play.is_none());

    hold_e1_e2_until_abort(app);
    release_e1_e2(app);
    assert_pre_start_abort_ending(app);
    assert!(app.play.preloaded_play_session.is_none(), "the abort drops the preload");
    assert_eq!(
        app.play.play_ending.as_ref().unwrap().pre_start_abort_arrange.as_ref(),
        Some(&(settled.clone(), sha)),
        "the abort must keep the settled arrangement with the ending"
    );

    assert!(!route_key(app, KeyCode::KeyW, true, false));
    assert_retry_started(app);
    let options = &app.play.pending_play_start.as_ref().unwrap().options;
    assert_eq!(options.arrange_seed, settled.seed);
    assert_eq!(options.retry_chart_sha256, Some(sha));
    assert_eq!(options.bms_random_choices, Some(settled.bms_random_choices.clone()));
    assert_eq!(options.arrange, settled.arrange);

    // E1 round: the retry's own preload settles again; abort it and retry with E1.
    assert!(!route_key(app, KeyCode::KeyW, false, false));
    let settled_again = wait_for_preload(app);
    hold_e1_e2_until_abort(app);
    release_e1_e2(app);
    assert_eq!(
        app.play.play_ending.as_ref().unwrap().pre_start_abort_arrange.as_ref(),
        Some(&(settled_again.clone(), sha))
    );
    assert!(!route_key(app, KeyCode::KeyQ, true, false));
    assert_retry_started(app);
    let options = &app.play.pending_play_start.as_ref().unwrap().options;
    assert_eq!(options.arrange, settled_again.arrange);
    assert_eq!(options.retry_chart_sha256, None);
    assert!(options.arrange_pattern.is_none(), "E1 re-rolls the pattern");
    fixture.cleanup();
}

/// Stage 4: an E3 rearrange before READY sends neither PLAY_ENDED nor a retry notice.
fn case_pre_ready_e3_rearrange_sends_no_obs_notice(event_loop: &EventLoop<AppUserEvent>) {
    let mut fixture = new_loading_app(event_loop);
    enable_e3_shortcut(&mut fixture.app);
    let audio = AudioRuntime::open(&fixture.app.boot.app_config.audio).unwrap();
    let app = &mut fixture.app;
    let chart_id = app.play.last_started_chart_id.unwrap();
    install_active_session(app, &audio, chart_id);
    assert!(app.play.play_ready_sound_started_at.is_none());
    clear_obs_notice_log();

    assert!(!route_key(app, KeyCode::KeyE, true, false));
    assert!(app.play.active_play.is_none());
    assert_retry_started(app);
    assert_eq!(obs_notice_log(), Vec::<&str>::new(), "E3 before READY sends no OBS notice");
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
    case_replay_abort_does_not_retry(&event_loop);
    case_e3_is_ignored_for_replay_while_loading(&event_loop);
    case_e3_is_ignored_in_autoplay_folder_while_loading(&event_loop);
    case_loading_abort_retry_saves_pending_hispeed(&event_loop);
    case_hold_abort_then_e1_then_e2_retry(&event_loop);
    case_abort_during_ready_then_retry(&event_loop);
    case_abort_keeps_settled_arrange_for_e2_and_e1(&event_loop);
    case_pre_ready_e3_rearrange_sends_no_obs_notice(&event_loop);
}

/// The quick retries are closed in an arena room: before READY with E3, and from the ending
/// of a stopped play.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn quick_retries_are_closed_in_an_arena_room() {
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();

    let mut fixture = new_loading_app(&event_loop);
    let app = &mut fixture.app;
    enable_e3_shortcut(app);
    super::arena::join(app);
    assert!(!route_key(app, KeyCode::KeyE, true, false));
    assert!(!app.play.pre_start_rearrange_requested);
    fixture.cleanup();

    let mut fixture = new_loading_app(&event_loop);
    let app = &mut fixture.app;
    super::arena::join(app);
    assert!(app.stop_play_like_escape("test escape during loading"));
    assert_pre_start_abort_ending(app);
    let event = ControlInputEvent::keyboard_parts(
        PhysicalKey::Code(KeyCode::KeyQ),
        ElementState::Pressed,
        false,
    );
    app.input.track_control(&event);
    let input = app.resolve_control_event(event);
    app.sync_play_control_holds_from_pressed_controls();
    assert!(!app.handle_quick_retry_control(&input), "the press is not taken");
    assert_pre_start_abort_ending(app);
    assert!(!app.arena.refused_start, "closed before a start was asked for");
    fixture.cleanup();
}
