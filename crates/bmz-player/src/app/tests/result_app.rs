use super::*;
#[cfg(target_os = "windows")]
use winit::platform::windows::EventLoopBuilderExtWindows;
#[cfg(target_os = "linux")]
use winit::platform::x11::EventLoopBuilderExtX11;

pub(super) fn enter_result(app: &mut WinitApp, chart_id: i64) {
    app.clear_pending_play_start();
    show_result_fixture(app, chart_id);
}

pub(super) fn show_result_fixture(app: &mut WinitApp, chart_id: i64) {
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

pub(super) fn with_result_app(test: impl FnOnce(Box<WinitApp>, i64, &std::path::Path)) {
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

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn local_battle_retry_into_practice_stages_configuration() {
    with_result_app(|mut app, chart_id, _| {
        for mode in [ResultRetryMode::SameArrange, ResultRetryMode::DifferentArrange] {
            enter_result(&mut app, chart_id);
            app.result.last_play_session_mode = SessionMode::LocalBattle;
            app.set_session_mode(SessionMode::Practice);
            app.retry_last_chart_with_mode(mode);
            let decide = app.play.pending_decide.take().expect("practice decide");
            assert!(decide.options.local_battle.is_none());
            let practice = decide.launch.into_practice_session().unwrap();
            assert_eq!(practice.chart_id, chart_id);
            assert_eq!(practice.phase, PracticePhase::Config);
        }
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
                assert_eq!(options.session_mode, next);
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
        let finished = app.result.finished_play.as_mut().unwrap();
        let finished_sha = prepared.chart.identity.file_sha256;
        finished.result.chart_sha256 = finished_sha;
        finished.applied_arrange = prepared.applied_arrange.clone();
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
        let retry = app.result_retry_same_arrange_options();
        assert_eq!(retry.retry_chart_sha256, Some(finished_sha));
        let again = prepare(&app, retry);
        assert_eq!(again.applied_arrange.seed, seed);
        assert_eq!(again.chart.total_notes, 2);
        assert_eq!(again.opponent_chart.unwrap().total_notes, 2);
        assert!(again.chart.bgm_events.is_empty());
        app.local_battle.player.profile_id = Some("second".into());
        let (_, created) = app.local_battle.player.participant().unwrap();
        app.play.last_player2_profile = Some(("second".into(), created + 1));
        let replacement = app.result_retry_same_arrange_options();
        assert!(replacement.local_battle.is_some());
        assert_eq!(replacement.retry_chart_sha256, None);
    });
}
