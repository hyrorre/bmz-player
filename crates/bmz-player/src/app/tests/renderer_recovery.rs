use super::*;
use bmz_render::renderer::SurfaceFailureKind;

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
    app.recreate_renderer(event_loop.owned_display_handle());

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
