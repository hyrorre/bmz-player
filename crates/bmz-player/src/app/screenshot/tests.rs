use super::*;

const STAMP: &str = "20261207_234255";

fn filename(scene: &AppSceneSnapshot, template: &str) -> String {
    let (scene, fields) = screenshot_fields(scene, None);
    filename_stem(template, scene, &CaptureTime::example(), &fields).unwrap().with_png_suffix(0)
}

#[test]
fn default_names_follow_the_captured_scene() {
    let mut select = bmz_render::sample::sample_select_scene();
    let AppSceneSnapshot::Select(snapshot) = &mut select else { unreachable!() };
    snapshot.current_folder = "Stella > st0".into();
    assert_eq!(filename(&select, " "), format!("{STAMP}_Music_Select.png"));
    assert_eq!(filename(&select, "{folder}"), "Stella ＞ st0.png");

    let play = RenderSnapshot {
        title: "曲名".into(),
        subtitle: "[ANOTHER]".into(),
        play_level: "12".into(),
        ..Default::default()
    };
    assert_eq!(
        filename(&AppSceneSnapshot::Decide(play.clone()), ""),
        format!("{STAMP}_Decide.png")
    );
    assert_eq!(
        filename(&AppSceneSnapshot::Play(play), ""),
        format!("{STAMP}_Play_LEVEL12 曲名 [ANOTHER].png")
    );

    let mut result = bmz_render::sample::sample_result_scene();
    let AppSceneSnapshot::Result(snapshot) = &mut result else { unreachable!() };
    snapshot.title = "Played Song".into();
    snapshot.subtitle = "[A]".into();
    snapshot.table_text_secondary = "sl11".into();
    snapshot.play_level = "12".into();
    snapshot.clear_type = ClearType::Hard;
    snapshot.best_clear_type = Some(ClearType::Max);
    snapshot.score_save_enabled = false;
    snapshot.autoplay = true;
    snapshot.ex_score = 1700;
    snapshot.ex_score_rate = 0.85;
    snapshot.total_notes = 1000;
    assert_eq!(filename(&result, ""), format!("{STAMP}_sl11 Played Song [A] HARD CLEAR AA.png"));
    assert_eq!(filename(&result, "{play_level} {ex_score} {rate}"), "12 1700 85.00.png");

    let AppSceneSnapshot::Result(snapshot) = &mut result else { unreachable!() };
    snapshot.title = "Course Title".into();
    snapshot.course_result.stage_count = 4;
    assert_eq!(filename(&result, ""), format!("{STAMP}_Course Title HARD CLEAR AA.png"));
    assert_eq!(filename(&result, "{scene}_{level}_{full_title}"), "COURSE RESULT_Course Title.png");
}

#[test]
fn custom_chart_metadata_combines_names_and_applies_freq_only_to_titles() {
    let mut play = RenderSnapshot {
        subtitle: "Subtitle".into(),
        artist: "Artist".into(),
        subartist: " ".into(),
        genre: "Genre".into(),
        ..Default::default()
    };
    play.skin_input.freq_semitones = 7;
    let mut scene = AppSceneSnapshot::Play(play);
    assert_eq!(
        filename(&scene, "{title}_{full_title}_{full_artist}_{genre}"),
        "[1.50x] Subtitle_Artist_Genre.png"
    );
    let AppSceneSnapshot::Play(snapshot) = &mut scene else { unreachable!() };
    snapshot.title = "Title".into();
    snapshot.subtitle.clear();
    snapshot.artist.clear();
    snapshot.subartist = "Subartist".into();
    assert_eq!(
        filename(&scene, "{title} {full_title} {full_artist} {subartist}"),
        "[1.50x] Title [1.50x] Title Subartist Subartist.png"
    );
    assert_eq!(filename(&scene, "{title} {rank} {clear}"), "[1.50x] Title.png");
}

#[test]
fn custom_course_decide_uses_stage_metadata_before_the_title_override() {
    let chart = RenderSnapshot {
        title: "Stage Song".into(),
        artist: "Stage Artist".into(),
        ..Default::default()
    };
    let mut rendered = RenderSnapshot { title: "Course Title".into(), ..Default::default() };
    rendered.skin_input.freq_semitones = 7;
    let scene = AppSceneSnapshot::Decide(rendered);
    let (scene, fields) = screenshot_fields(&scene, Some(&chart));
    let stem =
        filename_stem("{full_title} {artist}", scene, &CaptureTime::example(), &fields).unwrap();
    assert_eq!(stem.with_png_suffix(0), "[1.50x] Stage Song Stage Artist.png");
}

#[test]
fn screenshot_paths_reserve_inflight_names_and_keep_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = ScreenshotRuntime::default();
    let title = "曲😀".repeat(100);
    let stem = filename_stem(
        "",
        ScreenshotScene::Result,
        &CaptureTime::example(),
        &ScreenshotFields {
            title: &title,
            result: Some(ScreenshotResult {
                clear: ClearType::Hard,
                ex_score: 17,
                notes: 10,
                rate: 0.85,
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let first = runtime.next_path(dir.path(), &stem);
    let second = runtime.next_path(dir.path(), &stem);
    assert_ne!(first, second, "readbacks have not created either file yet");
    assert!(second.file_name().unwrap().to_str().unwrap().ends_with(" HARD CLEAR AA_1.png"));
    std::fs::write(&first, b"existing screenshot").unwrap();
    let third = runtime.next_path(dir.path(), &stem);
    assert_ne!(third, first);
    assert_ne!(third, second);
    for path in [&first, &second, &third] {
        let file = path.file_name().unwrap().to_str().unwrap();
        assert!(file.len() <= 240);
        assert!(file.starts_with(&format!("{STAMP}_曲😀")));
        assert!(file.contains(" HARD CLEAR AA"));
    }
    assert_eq!(std::fs::read(&first).unwrap(), b"existing screenshot");
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn screenshot_capture_hides_the_notice_and_uses_the_rendered_scene_for_the_name() {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    boot.app_config.screenshot.copy_to_clipboard = false;
    boot.app_config.screenshot.filename_templates.insert(
        ScreenshotScene::Result,
        "{date}_{time}_{level} {genre} {full_title} {clear}".into(),
    );
    let dir = data.paths.data_dir.join("screenshots");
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
    app.renderer.attach_offscreen(SurfaceSize { width: 32, height: 32 }).unwrap();
    app.clear_pending_play_start();
    app.play.pending_decide = None;
    app.viewer_mode = true;
    app.viewer_waiting = true;
    app.play.last_play_snapshot =
        Some(RenderSnapshot { title: "Active Song".into(), ..Default::default() });
    assert_eq!(app.view_state(), AppViewState::Play);
    app.show_left_overlay_toast("Background task");
    let overlay = app.build_overlay_snapshot(Some("Library scan"));
    assert!(overlay.system_message.is_empty());
    assert!(overlay.play_notice.is_empty());

    app.request_manual_screenshot();
    app.screenshots.pending.as_mut().unwrap().time = CaptureTime::example();
    let message = app.smoke.left_overlay_toast.as_ref().unwrap().message.clone();
    assert!(app.build_overlay_snapshot(None).play_notice.is_empty());
    app.render_current_scene(None);
    let Some(AppSceneSnapshot::Play(rendered)) = app.renderer.last_scene() else {
        panic!("the captured frame must be Play");
    };
    assert!(rendered.overlay.play_notice.is_empty());
    app.flush_pending_screenshots("play screenshot regression test");
    let path = dir.join(format!("{STAMP}_Play_Active Song.png"));
    assert!(path.is_file());

    app.smoke.left_overlay_toast.as_mut().unwrap().shown_at = Instant::now();
    assert_eq!(app.build_overlay_snapshot(None).play_notice, message);
    app.render_current_scene(None);
    assert!(app.renderer.last_plan().unwrap().commands.iter().any(|command| {
        matches!(command, bmz_render::plan::DrawCommand::Text { text, .. } if text == &message)
    }));
    let repeat_path = dir.join("play-repeat.png");
    app.renderer.request_screenshot(&repeat_path);
    assert!(app.build_overlay_snapshot(None).play_notice.is_empty());
    app.show_play_toast("Viewer paused");
    assert!(app.build_overlay_snapshot(None).play_notice.is_empty());
    app.render_current_scene(None);
    app.flush_pending_screenshots("repeated play screenshot regression test");
    assert!(repeat_path.is_file());
    assert_eq!(app.build_overlay_snapshot(None).play_notice, "Viewer paused");

    app.viewer_mode = false;
    app.viewer_waiting = false;
    assert_eq!(app.view_state(), AppViewState::Select);
    app.request_manual_screenshot();
    app.screenshots.pending.as_mut().unwrap().time = CaptureTime::example();
    let toast = app.smoke.left_overlay_toast.as_ref().unwrap().message.clone();
    assert!(!toast.is_empty());
    let overlay = app.build_overlay_snapshot(None);
    assert!(overlay.system_message.is_empty());
    assert!(!app.renderer.has_pending_screenshot());
    // Input was received in Select; the next rendered frame is already Result.
    let mut finished = debug_boot_finished_play_session();
    finished.summary.title = "Played Song".into();
    finished.summary.subtitle = "[ANOTHER]".into();
    finished.summary.play_level = "12".into();
    finished.summary.genre.clear();
    finished.summary.clear_type = ClearType::Failed;
    finished.summary.best_clear_type = Some(ClearType::Max);
    finished.applied_arrange.freq_semitones = 7;
    app.result.finished_play = Some(finished);
    app.render_current_scene(None);
    let Some(AppSceneSnapshot::Result(rendered)) = app.renderer.last_scene() else {
        panic!("the captured frame must be Result");
    };
    assert_eq!(rendered.title, "Played Song");
    assert_eq!(rendered.clear_type, ClearType::Failed);
    assert!(rendered.overlay.system_message.is_empty());
    app.flush_pending_screenshots("screenshot regression test");
    let path = dir.join(format!("{STAMP}_LEVEL12 [1.50x] Played Song [ANOTHER] FAILED.png"));
    let png = image::open(&path).unwrap();
    assert_eq!((png.width(), png.height()), (32, 32));
    assert!(app.screenshots.pending.is_none());
    // Explicit smoke paths still bypass manual naming.
    let explicit = dir.join("explicit.png");
    app.smoke.smoke_screenshot_path = Some(explicit.clone());
    app.smoke.smoke_exit_after_frames = Some(1);
    app.render_current_scene(None);
    app.flush_pending_screenshots("explicit smoke screenshot regression test");
    assert!(explicit.is_file());
    assert!(path.is_file());
}
