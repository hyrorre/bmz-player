use super::*;
use bmz_render::renderer::{SurfaceFailure, SurfaceFailureKind};

/// A lost device on the Result screen is replaced on the same window: the
/// scene returns to Select, loads in flight become stale and the player is told.
#[test]
#[ignore = "creates an isolated Winit event loop, a hidden window and a GPU device; run alone"]
fn device_loss_recreates_the_renderer_and_returns_result_to_select() {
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
    #[allow(deprecated)]
    let window = Arc::new(
        event_loop
            .create_window(
                Window::default_attributes()
                    .with_visible(false)
                    .with_inner_size(PhysicalSize::new(200, 200)),
            )
            .unwrap(),
    );
    let size = SurfaceSize { width: 200, height: 200 };
    app.renderer
        .attach_surface(Arc::clone(&window), event_loop.owned_display_handle(), size)
        .unwrap();
    app.window = Some(window);
    app.viewer_mode = false;
    app.viewer_waiting = false;
    app.result.finished_play = Some(debug_boot_finished_play_session());
    assert_eq!(app.current_scene_kind(), AppSceneKind::Result);
    let uploader = app.renderer.gpu_uploader().unwrap();
    let generations = [SkinKind::Select, SkinKind::Decide, SkinKind::Play, SkinKind::Result]
        .map(|kind| app.skin.skin_pipeline.generation(kind));

    app.renderer.simulate_device_loss("app recovery test");
    let failure = app.renderer.take_surface_failure().unwrap();
    assert_eq!(failure.kind, SurfaceFailureKind::DeviceLost);
    app.begin_renderer_recovery(failure);
    assert!(app.renderer_recovery.pending());
    assert!(app.presentation_suspended());
    assert!(!app.shutdown_requested.load(Ordering::SeqCst));
    // Left before the first attempt; Select's skin waits for the new device.
    assert_eq!(app.current_scene_kind(), AppSceneKind::Select);
    assert!(!app.skin.skin_pipeline.is_pending(SkinKind::Select));
    app.recreate_renderer(event_loop.owned_display_handle());
    assert!(app.skin.skin_pipeline.is_pending(SkinKind::Select));

    assert!(!app.renderer_recovery.pending());
    assert!(app.renderer.gpu_attached());
    assert!(!app.shutdown_requested.load(Ordering::SeqCst));
    assert!(app.surface_error.is_none());
    assert_eq!(app.current_scene_kind(), AppSceneKind::Select);
    assert!(app.result.finished_play.is_none());
    for (kind, before) in [SkinKind::Select, SkinKind::Decide, SkinKind::Play, SkinKind::Result]
        .into_iter()
        .zip(generations)
    {
        assert_ne!(app.skin.skin_pipeline.generation(kind), before, "{kind:?}");
    }
    assert!(app.renderer.result_skin_document().is_none());
    let toast = app.smoke.left_overlay_toast.as_ref().unwrap();
    let text = Localizer::new(app.boot.profile_config.ui.locale());
    assert_eq!(toast.message, text.text("toast-renderer-recreated"));
    assert_eq!(toast.duration, LEFT_OVERLAY_DETAIL_TOAST_DURATION);
    // Uploaders handed out before the loss now upload to the new device.
    let prepared = uploader.upload(1, 1, &[255, 255, 255, 255]).unwrap();
    assert!(app.renderer.insert_prepared_texture(TextureId(1234), prepared));
    app.prepare_for_process_exit(false, "renderer recovery test");
}

fn injected_failure() -> SurfaceFailure {
    SurfaceFailure { kind: SurfaceFailureKind::DeviceLost, message: "injected".into() }
}

/// Recovery needs a window; nothing is drawn, so no GPU is attached.
fn attach_hidden_window(app: &mut WinitApp, event_loop: &EventLoop<AppUserEvent>) {
    #[allow(deprecated)]
    let window = event_loop
        .create_window(
            Window::default_attributes()
                .with_visible(false)
                .with_inner_size(PhysicalSize::new(64, 64)),
        )
        .unwrap();
    app.window = Some(Arc::new(window));
}

/// Fails `attempts` recreations, then runs what each frame runs until the retry.
fn wait_through_failed_attempts(app: &mut WinitApp, attempts: u32) {
    let now = Instant::now();
    for _ in 0..attempts {
        assert!(app.renderer_recovery.attempt_failed("injected", now).is_none());
    }
    assert!(app.renderer_recovery.pending());
    for _ in 0..3 {
        app.cancel_play_started_during_renderer_recovery();
        app.advance_decide_transition();
        app.advance_play_ending();
        app.finish_play_ending();
        app.consume_active_play();
    }
}

/// A failure as a folder autoplay chart ends: the next chart would start
/// during a failed attempt's wait. The play is left when the failure is seen.
#[test]
#[ignore = "requires an isolated Winit event loop; run alone"]
fn failed_recreation_attempts_cannot_finish_a_play_or_start_the_next_chart() {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    for attempts in 1..=2 {
        let (_data, mut app, [first, ..]) =
            super::autoplay_folder::folder_autoplay_app(&event_loop);
        attach_hidden_window(&mut app, &event_loop);
        super::autoplay_folder::enter_first_folder_autoplay_chart(&mut app, first);
        app.play.play_ending = Some(super::autoplay_folder::folder_autoplay_ending());

        app.begin_renderer_recovery(injected_failure());
        assert_eq!(app.view_state(), AppViewState::Select, "{attempts}");
        assert!(app.play.active_play.is_none());
        assert!(app.select.autoplay_folder.is_none());
        assert!(!app.skin.skin_pipeline.has_pending());

        wait_through_failed_attempts(&mut app, attempts);
        assert_eq!(app.view_state(), AppViewState::Select, "{attempts}");
        assert_eq!(app.play.last_started_chart_id, Some(first), "{attempts}");
        assert!(app.play.pending_decide.is_none());
        assert!(app.play.pending_play_preload.is_none());
        assert!(app.result.finished_play.is_none());
        assert!(app.play.result_saves_left_by_renderer_loss.is_empty());
        assert!(!app.skin.skin_pipeline.has_pending());
        app.prepare_for_process_exit(false, "renderer recovery test");
    }
}

/// A course ends with the failure, and a play started by input while the
/// recreation waits is cancelled before it leaves Decide.
#[test]
#[ignore = "requires an isolated Winit event loop; run alone"]
fn renderer_failure_ends_a_course_and_cancels_plays_started_while_waiting() {
    use bmz_core::course::{CourseDefinition, CourseEntry, CourseKind};
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    for attempts in 1..=2 {
        let (_data, mut app, charts) = super::autoplay_folder::folder_autoplay_app(&event_loop);
        attach_hidden_window(&mut app, &event_loop);
        super::autoplay_folder::enter_first_folder_autoplay_chart(&mut app, charts[0]);
        app.select.autoplay_folder = None;
        let definition = CourseDefinition {
            key: "recovery-test".into(),
            title: "Recovery test".into(),
            kind: CourseKind::Course,
            entries: charts
                .iter()
                .map(|&chart_id| CourseEntry {
                    title_hint: String::new(),
                    md5: None,
                    sha256: None,
                    chart_id: Some(chart_id),
                })
                .collect(),
            constraints: Default::default(),
            trophies: Vec::new(),
            release: false,
        };
        app.play.active_course = Some(super::course_transitions::active_course(1, &definition, 0));
        app.play.play_ending =
            Some(result_play_ending(Instant::now(), false, false, PlayEndingCompletion::Result));

        app.begin_renderer_recovery(injected_failure());
        assert_eq!(app.view_state(), AppViewState::Select, "{attempts}");
        assert!(app.play.active_course.is_none());
        assert!(app.play.pending_course_stage_launch.is_none());

        wait_through_failed_attempts(&mut app, attempts);
        assert!(app.play.active_course.is_none());
        assert_eq!(app.play.last_started_chart_id, Some(charts[0]), "{attempts}");

        app.begin_decide_for_chart(charts[1], app.play_start_options());
        assert_eq!(app.view_state(), AppViewState::Decide);
        wait_through_failed_attempts(&mut app, 0);
        assert_eq!(app.view_state(), AppViewState::Select, "{attempts}");
        assert!(app.play.pending_decide.is_none());
        assert!(app.play.pending_play_preload.is_none());
        assert_eq!(app.play.last_started_chart_id, Some(charts[0]), "{attempts}");
        app.prepare_for_process_exit(false, "renderer recovery test");
    }
}

/// A result save that started before the failure is not cancelled with its
/// play: Select picks up its record and exit waits for it.
#[test]
#[ignore = "requires an isolated Winit event loop; run alone"]
fn a_result_save_started_before_the_failure_is_kept_and_waited_for_at_exit() {
    use crate::screens::play_finish::PendingFinishedPlaySession;
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let (_data, mut app, [first, ..]) = super::autoplay_folder::folder_autoplay_app(&event_loop);
    attach_hidden_window(&mut app, &event_loop);
    let prepared = crate::screens::play_start::prepare_play_session_for_chart_with_winit_input(
        &app.boot.library_db,
        &app.boot.app_config,
        &app.boot.profile_config,
        first,
        Default::default(),
    )
    .unwrap();
    let audio = AudioRuntime::open(&app.boot.app_config.audio).unwrap();
    let mut started =
        open_prepared_winit_play_session(&app.boot.score_db, &audio, prepared).unwrap();
    let saved = Arc::new(AtomicBool::new(false));
    let worker_saved = Arc::clone(&saved);
    started.running.pending_finished =
        Some(PendingFinishedPlaySession::spawn_for_test(move || {
            std::thread::sleep(Duration::from_millis(200));
            worker_saved.store(true, Ordering::SeqCst);
            Ok(debug_boot_finished_play_session())
        }));
    app.play.active_play = Some(started);
    app.play.last_started_chart_id = Some(first);
    app.play.play_ending =
        Some(result_play_ending(Instant::now(), false, false, PlayEndingCompletion::Result));
    assert_eq!(app.view_state(), AppViewState::Play);

    app.begin_renderer_recovery(injected_failure());
    assert_eq!(app.view_state(), AppViewState::Select);
    assert_eq!(app.play.result_saves_left_by_renderer_loss.len(), 1);
    app.poll_result_saves_left_by_renderer_loss();
    assert_eq!(app.play.result_saves_left_by_renderer_loss.len(), 1);

    app.prepare_for_process_exit(false, "renderer recovery test");
    assert!(saved.load(Ordering::SeqCst));
    assert!(app.play.result_saves_left_by_renderer_loss.is_empty());
}
