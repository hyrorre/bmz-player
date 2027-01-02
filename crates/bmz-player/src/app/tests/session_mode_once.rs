//! AUTO / PRACTICE apply to one start, and AUTOPLAY chosen as the SESSION MODE setting goes back
//! to NORMAL with the return to the select screen.

use bmz_core::course::{CourseDefinition, CourseEntry, CourseKind};
#[cfg(target_os = "windows")]
use winit::platform::windows::EventLoopBuilderExtWindows;
#[cfg(target_os = "linux")]
use winit::platform::x11::EventLoopBuilderExtX11;

use super::*;

fn with_select_app(test: impl FnOnce(Box<WinitApp>, i64)) {
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut boot, path, _) = super::boot_chart::registered_charts(&data);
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
    app.renderer
        .attach_offscreen(bmz_render::renderer::SurfaceSize { width: 32, height: 32 })
        .unwrap();
    app.viewer_mode = false;
    app.viewer_waiting = false;
    app.deferred_boot = None;
    test(app, chart_id);
}

fn select_chart(app: &mut WinitApp, chart_id: i64) {
    let mut row = select_chart_row(chart_id as usize);
    row.chart = app.boot.library_db.list_charts_by_ids(&[chart_id]).unwrap().pop();
    app.select.select_items = vec![SelectItem::Chart(row)];
    app.select.selected_index = 0;
}

fn assert_setting(app: &WinitApp, expected: SessionMode) {
    assert_eq!(app.select.session_mode, expected);
    assert_eq!(app.boot.profile_config.play.session_mode, Some(expected));
    assert_eq!(app.boot.profile_config.play.auto_play, expected.primary_autoplay());
    assert_eq!(app.select.session_mode_once, None, "the one-shot mode does not stay");
}

fn select_course(app: &mut WinitApp, chart_id: i64) {
    let sha256 = app.boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
    let definition = CourseDefinition {
        key: "once".into(),
        title: "Once".into(),
        kind: CourseKind::Course,
        entries: vec![CourseEntry {
            title_hint: "Original".into(),
            md5: None,
            sha256: Some(crate::storage::common::hash_to_hex(&sha256)),
            chart_id: Some(chart_id),
        }],
        constraints: Default::default(),
        trophies: Vec::new(),
        release: false,
    };
    let course_id = app.boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
    let mut row = select_course_row(1, 1);
    row.course_id = course_id;
    app.select.select_items = vec![SelectItem::Course(row)];
    app.select.selected_index = 0;
}

/// Takes the decided play into the Play scene.
fn enter_decided_play(app: &mut WinitApp) -> SessionMode {
    let decide = app.play.pending_decide.take().expect("a play was decided");
    let mode = decide.options.session_mode;
    assert_eq!(decide.options.autoplay, mode.primary_autoplay());
    app.enter_play_scene(decide.chart_id, decide.options, decide.snapshot);
    assert_eq!(app.result.last_play_session_mode, mode);
    mode
}

fn cancel_decide(app: &mut WinitApp) {
    app.begin_decide_fadeout(true);
    let decide = app.play.pending_decide.as_mut().unwrap();
    decide.fadeout_started_at = Instant::now().checked_sub(Duration::from_secs(60));
    app.advance_decide_transition();
    assert!(app.play.pending_decide.is_none());
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn auto_and_practice_buttons_start_once_and_keep_the_session_mode_setting() {
    with_select_app(|mut app, chart_id| {
        for setting in [
            SessionMode::Normal,
            SessionMode::GBattle,
            SessionMode::Autoplay,
            SessionMode::AutoplayBattle,
            SessionMode::LocalBattle,
        ] {
            app.set_session_mode(setting);
            // On a folder row the buttons only enter it.
            for event in [16, 315] {
                app.select.select_items = vec![SelectItem::Folder {
                    path: "missing".into(),
                    name: "missing".into(),
                    kind: SelectRowKind::Folder,
                    summary: None,
                }];
                app.select.selected_index = 0;
                app.execute_select_skin_event(event, 1);
                assert_setting(&app, setting);
                assert!(app.play.pending_decide.is_none());
                app.select.list_loader.cancel();
                app.select.folder_stack.clear();
            }

            select_chart(&mut app, chart_id);
            app.execute_select_skin_event(16, 1);
            assert_setting(&app, setting);
            assert_eq!(enter_decided_play(&mut app), SessionMode::Autoplay);
            let retry = app.result_retry_same_arrange_options();
            assert_eq!(retry.session_mode, SessionMode::Autoplay);
            assert!(retry.local_battle.is_none());
            if setting == SessionMode::LocalBattle {
                app.set_session_mode(SessionMode::Normal);
                app.set_session_mode(SessionMode::LocalBattle);
                assert!(app.result_retry_same_arrange_options().local_battle.is_some());
            }
            app.abort_pending_play_start();
            assert_setting(&app, setting);

            select_chart(&mut app, chart_id);
            app.execute_select_skin_event(315, 1);
            assert_setting(&app, setting);
            let decide = app.play.pending_decide.as_ref().unwrap();
            assert_eq!(decide.options.session_mode, SessionMode::Practice);
            cancel_decide(&mut app);
            assert_setting(&app, setting);

            // The next decision of the chart uses the setting again.
            select_chart(&mut app, chart_id);
            app.enter_or_play_selected();
            assert_eq!(app.play.pending_decide.as_ref().unwrap().options.session_mode, setting);
            cancel_decide(&mut app);
        }
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn local_battle_course_buttons_use_the_one_shot_mode() {
    with_select_app(|mut app, chart_id| {
        app.set_session_mode(SessionMode::LocalBattle);
        for (event, expected) in [(315, SessionMode::Normal), (16, SessionMode::Autoplay)] {
            select_course(&mut app, chart_id);
            app.execute_select_skin_event(event, 1);
            assert_setting(&app, SessionMode::LocalBattle);
            let decide = app.play.pending_decide.as_ref().unwrap();
            assert_eq!(decide.options.session_mode, expected);
            assert!(decide.options.local_battle.is_none());
            if event == 315 {
                cancel_decide(&mut app);
            } else {
                assert_eq!(enter_decided_play(&mut app), expected);
                app.clear_pending_play_start();
                app.finish_active_course();
                app.retry_course_with_mode(ResultRetryMode::SameArrange);
                let course = app.play.active_course.as_ref().unwrap();
                assert_eq!(course.entry_start_options[0].session_mode, expected);
                assert_setting(&app, SessionMode::LocalBattle);
            }
        }
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn retries_of_an_auto_button_play_and_course_stay_autoplay() {
    with_select_app(|mut app, chart_id| {
        app.set_session_mode(SessionMode::Normal);
        select_chart(&mut app, chart_id);
        app.execute_select_skin_event(16, 1);
        enter_decided_play(&mut app);
        for options in [
            app.result_retry_same_arrange_options(),
            app.result_retry_different_arrange_options(),
            app.active_play_retry_options(ResultRetryMode::SameArrange),
        ] {
            assert_eq!(options.session_mode, SessionMode::Autoplay);
            assert!(options.autoplay);
        }
        app.retry_last_chart_with_mode(ResultRetryMode::DifferentArrange);
        assert_eq!(app.result.last_play_session_mode, SessionMode::Autoplay);
        app.abort_pending_play_start();
        assert_setting(&app, SessionMode::Normal);

        select_course(&mut app, chart_id);
        app.execute_select_skin_event(16, 1);
        assert_setting(&app, SessionMode::Normal);
        assert_eq!(enter_decided_play(&mut app), SessionMode::Autoplay);
        app.clear_pending_play_start();
        app.finish_active_course();
        assert!(app.result.finished_course.is_some());
        app.retry_course_with_mode(ResultRetryMode::SameArrange);
        let course = app.play.active_course.as_ref().expect("the course restarted");
        assert_eq!(course.entry_start_options[0].session_mode, SessionMode::Autoplay);
        assert_setting(&app, SessionMode::Normal);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn autoplay_from_the_setting_returns_to_normal_with_the_select_screen() {
    with_select_app(|mut app, chart_id| {
        for mode in [SessionMode::Autoplay, SessionMode::AutoplayBattle] {
            // Cancelled on Decide.
            app.set_session_mode(mode);
            select_chart(&mut app, chart_id);
            app.enter_or_play_selected();
            assert_setting(&app, mode);
            cancel_decide(&mut app);
            assert_setting(&app, SessionMode::Normal);

            // Left during Play.
            app.set_session_mode(mode);
            select_chart(&mut app, chart_id);
            app.enter_or_play_selected();
            enter_decided_play(&mut app);
            assert_setting(&app, mode);
            app.abort_pending_play_start();
            assert_setting(&app, SessionMode::Normal);

            // Left from Result, after a retry that stayed in the mode.
            app.set_session_mode(mode);
            select_chart(&mut app, chart_id);
            app.enter_or_play_selected();
            enter_decided_play(&mut app);
            assert_eq!(app.result_retry_same_arrange_options().session_mode, mode);
            app.clear_pending_play_start();
            app.leave_result();
            app.jobs.config_saver.flush();
            assert_setting(&app, SessionMode::Normal);
            let saved =
                crate::config::load::load_profile_config(&app.boot.profile_paths.profile_toml)
                    .unwrap();
            assert_eq!(saved.play.session_mode, Some(SessionMode::Normal));
            assert!(!saved.play.auto_play);
        }
        // A retried course keeps the mark of the start that the setting made.
        app.set_session_mode(SessionMode::Autoplay);
        select_course(&mut app, chart_id);
        app.enter_or_play_selected();
        enter_decided_play(&mut app);
        app.clear_pending_play_start();
        app.finish_active_course();
        app.retry_course_with_mode(ResultRetryMode::SameArrange);
        assert_setting(&app, SessionMode::Autoplay);
        enter_decided_play(&mut app);
        app.clear_pending_play_start();
        app.finish_active_course();
        app.leave_result();
        assert_setting(&app, SessionMode::Normal);

        for mode in [SessionMode::GBattle, SessionMode::Practice] {
            app.set_session_mode(mode);
            select_chart(&mut app, chart_id);
            app.enter_or_play_selected();
            cancel_decide(&mut app);
            assert_setting(&app, mode);
        }
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn folder_autoplay_replays_and_a_cli_launch_keep_the_session_mode_setting() {
    with_select_app(|mut app, chart_id| {
        app.set_session_mode(SessionMode::Autoplay);
        select_chart(&mut app, chart_id);
        app.start_autoplay_folder_selected();
        enter_decided_play(&mut app);
        app.abort_pending_play_start();
        assert_setting(&app, SessionMode::Autoplay);

        let replay = PlayStartOptions {
            replay_player: Some(bmz_gameplay::replay::ReplayPlayer::default()),
            ..Default::default()
        };
        app.start_replay_chart_with_options(chart_id, replay, true);
        enter_decided_play(&mut app);
        app.abort_pending_play_start();
        assert_setting(&app, SessionMode::Autoplay);

        app.select.autoplay_from_cli = true;
        select_chart(&mut app, chart_id);
        app.enter_or_play_selected();
        enter_decided_play(&mut app);
        app.abort_pending_play_start();
        assert_setting(&app, SessionMode::Autoplay);
    });
}

/// A change made in the BMZ menu, which reaches the app as a profile settings change.
fn choose_in_menu(app: &mut WinitApp, change: impl FnOnce(&mut ProfileConfig)) {
    let before =
        crate::app::profile_settings::ProfileSettingsSnapshot::capture(&app.boot.profile_config);
    change(&mut app.boot.profile_config);
    app.apply_profile_settings_changes(&before, None);
}

fn choose_mode_in_menu(app: &mut WinitApp, mode: SessionMode) {
    choose_in_menu(app, |profile| {
        profile.play.session_mode = Some(mode);
        profile.play.auto_play = mode.primary_autoplay();
    });
}

fn play_to_result(app: &mut WinitApp, chart_id: i64) {
    select_chart(app, chart_id);
    app.enter_or_play_selected();
    enter_decided_play(app);
    app.clear_pending_play_start();
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_session_mode_chosen_after_an_autoplay_stays_on_the_select_screen() {
    with_select_app(|mut app, chart_id| {
        for (played, chosen) in [
            (SessionMode::Autoplay, SessionMode::AutoplayBattle),
            (SessionMode::AutoplayBattle, SessionMode::Autoplay),
        ] {
            app.set_session_mode(played);
            play_to_result(&mut app, chart_id);
            choose_mode_in_menu(&mut app, chosen);
            assert_eq!(app.result_retry_same_arrange_options().session_mode, played);
            app.retry_last_chart_with_mode(ResultRetryMode::SameArrange);
            assert_eq!(app.result.last_play_session_mode, played);
            app.clear_pending_play_start();
            app.leave_result();
            assert_setting(&app, chosen);

            // The next play that the setting makes is marked again.
            play_to_result(&mut app, chart_id);
            app.leave_result();
            assert_setting(&app, SessionMode::Normal);
        }

        // Choosing another mode and then the same one again is still the user's choice.
        app.set_session_mode(SessionMode::Autoplay);
        play_to_result(&mut app, chart_id);
        choose_mode_in_menu(&mut app, SessionMode::Normal);
        choose_mode_in_menu(&mut app, SessionMode::Autoplay);
        app.leave_result();
        assert_setting(&app, SessionMode::Autoplay);

        // Another setting changed in the menu does not keep the mode.
        play_to_result(&mut app, chart_id);
        choose_in_menu(&mut app, |profile| {
            profile.play.freq_semitones = 1;
        });
        app.leave_result();
        assert_setting(&app, SessionMode::Normal);
    });
}
