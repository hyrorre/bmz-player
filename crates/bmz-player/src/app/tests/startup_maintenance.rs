use super::frame_stalls::wait_for_select_list;
use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use winit::platform::windows::EventLoopBuilderExtWindows;

fn select_app(mut boot: BootstrappedApp, event_loop: &EventLoop<AppUserEvent>) -> Box<WinitApp> {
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
    app.viewer_mode = false;
    app.viewer_waiting = false;
    app
}

#[test]
#[ignore = "creates an isolated Winit event loop; run alone"]
fn import_deletion_obeys_the_menu_scene_and_replay_import_lifetimes() {
    use crate::ui::ImportDeleteRequest;
    use bmz_gameplay::input::backend::DeviceTimestamp;

    fn finish_deletion_job(app: &mut WinitApp) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.jobs.import_deletion.is_some() {
            app.poll_import_deletion();
            assert!(Instant::now() < deadline, "import deletion timed out");
            thread::sleep(Duration::from_millis(1));
        }
    }

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let (data, mut app, [chart, ..]) = super::autoplay_folder::folder_autoplay_app(&event_loop);
    assert!(!app.can_delete_imports());
    app.first_frame_startup_completed = true;
    // The completed IR download can launch a battle without a new input event.
    app.select.ir_battle.pending = Some(mpsc::channel().1);
    assert!(!app.can_delete_imports());
    app.select.ir_battle.pending = None;
    app.boot
        .score_db
        .conn()
        .execute("INSERT INTO imported_key_press_counts VALUES(1,1,1,5)", [])
        .unwrap();
    #[allow(deprecated)]
    let window =
        event_loop.create_window(Window::default_attributes().with_visible(false)).unwrap();
    let mut ui = EguiLayer::new(&window, false, vec![], app.jobs.ir_manual.clone());
    ui.open_import_tab_for_test(false);
    app.window = Some(Arc::new(window));
    app.ui.egui = Some(ui);
    app.run_egui_frame(None);

    // A preview finishing after F1 closes and reopens the menu must not reappear.
    app.start_import_deletion(ImportDeleteRequest::Preview(None));
    assert!(app.jobs.import_deletion.is_some());
    app.ui.egui.as_mut().unwrap().toggle();
    app.ui.egui.as_mut().unwrap().toggle();
    finish_deletion_job(&mut app);
    assert!(!app.ui.egui.as_ref().unwrap().import_deletion_blocks_input());

    let replay = || ImportBeatorajaReplaysRequest::new(data.paths.data_dir.join("missing-replay"));
    app.start_import_deletion(ImportDeleteRequest::Preview(None));
    app.spawn_beatoraja_replay_import(replay());
    assert!(app.jobs.pending_replay_import.is_none());
    finish_deletion_job(&mut app);
    assert!(app.ui.egui.as_ref().unwrap().blocks_game_input(false));
    app.run_egui_frame(None);
    assert!(app.ui.egui.as_ref().unwrap().import_deletion_blocks_input());
    app.spawn_beatoraja_replay_import(replay());
    assert!(app.jobs.pending_replay_import.is_none());

    app.ui.egui.as_mut().unwrap().open_import_tab_for_test(true);
    app.run_egui_frame(None);
    assert!(!app.ui.egui.as_ref().unwrap().import_deletion_blocks_input());
    assert!(!app.ui.egui.as_ref().unwrap().blocks_game_input(false));
    app.spawn_beatoraja_replay_import(replay());
    assert!(app.jobs.pending_replay_import.is_some());
    app.ui.egui.as_mut().unwrap().open_import_tab_for_test(false);
    app.start_import_deletion(ImportDeleteRequest::Preview(None));
    assert!(app.jobs.import_deletion.is_none());
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.jobs.pending_replay_import.is_some() {
        app.poll_pending_replay_import();
        assert!(Instant::now() < deadline, "replay import timed out");
        thread::sleep(Duration::from_millis(1));
    }

    app.start_import_deletion(ImportDeleteRequest::Preview(None));
    finish_deletion_job(&mut app);
    assert!(app.ui.egui.as_ref().unwrap().import_deletion_blocks_input());
    app.ui.egui.as_mut().unwrap().open_skin_settings();
    app.run_egui_frame(None);
    assert!(!app.ui.egui.as_ref().unwrap().import_deletion_blocks_input());

    app.ui.egui.as_mut().unwrap().open_import_tab_for_test(false);
    app.start_import_deletion(ImportDeleteRequest::Preview(None));
    finish_deletion_job(&mut app);
    assert!(app.ui.egui.as_ref().unwrap().import_deletion_blocks_input());
    app.viewer_mode = true;
    app.viewer_waiting = true;
    app.play.last_play_snapshot = Some(Default::default());
    assert_eq!(app.current_scene_kind(), AppSceneKind::Play);
    app.run_egui_frame(None);
    assert!(!app.ui.egui.as_ref().unwrap().import_deletion_blocks_input());
    let path = app.boot.profile_paths.score_db.clone();
    let confirm = || {
        let db = ScoreDatabase::open(&path).unwrap();
        let plan =
            crate::storage::score_db::delete_imports::ImportDeletion::preview(db, None).unwrap();
        ImportDeleteRequest::Confirm(Box::new(plan))
    };
    let imported_rows = |app: &WinitApp| {
        app.boot
            .score_db
            .conn()
            .query_row("SELECT count(*) FROM imported_key_press_counts", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    app.start_import_deletion(ImportDeleteRequest::Preview(None));
    assert!(app.jobs.import_deletion.is_none());
    app.start_import_deletion(confirm());
    assert!(app.jobs.import_deletion.is_none());
    assert_eq!(imported_rows(&app), 1);

    app.viewer_mode = false;
    app.viewer_waiting = false;
    app.play.last_play_snapshot = None;
    app.play.pending_play_start = Some(PendingPlayStart::from_snapshot(
        chart,
        Default::default(),
        &RenderSnapshot::default(),
        &app.boot.profile_config,
        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        Default::default(),
    ));
    assert_eq!(app.current_scene_kind(), AppSceneKind::Play);
    app.start_import_deletion(confirm());
    assert!(app.jobs.import_deletion.is_none());
    app.play.pending_play_start = None;

    // Closing F1 must not let Enter start a chart until the write has been applied.
    let play_selected = |app: &mut WinitApp, ns| {
        app.select.select_items = vec![SelectItem::Chart(select_chart_row(chart as usize))];
        app.select.selected_index = 0;
        for state in [ElementState::Pressed, ElementState::Released] {
            app.route_keyboard_input(&Stroke {
                physical_key: PhysicalKey::Code(KeyCode::Enter),
                state,
                repeat: false,
                timestamp: DeviceTimestamp::MonotonicNs(ns),
                text: None,
                native: false,
            });
        }
    };
    app.run_egui_frame(None);
    assert_eq!(app.current_scene_kind(), AppSceneKind::Select);
    app.start_import_deletion(confirm());
    assert!(app.jobs.import_deletion.is_some());
    app.ui.egui.as_mut().unwrap().toggle();
    app.run_egui_frame(None);
    play_selected(&mut app, 1_000_000_000);
    assert_eq!(app.current_scene_kind(), AppSceneKind::Select);
    app.execute_select_skin_event(15, 0);
    assert_eq!(app.current_scene_kind(), AppSceneKind::Select);
    assert!(app.ui.egui.as_ref().unwrap().blocks_game_input(false));
    finish_deletion_job(&mut app);
    assert_eq!(imported_rows(&app), 0);
    assert!(!app.ui.egui.as_ref().unwrap().blocks_game_input(false));
    wait_for_select_list(&mut app);
    play_selected(&mut app, 2_000_000_000);
    assert_eq!(app.current_scene_kind(), AppSceneKind::Decide);
}

fn finish_unchanged_scan(app: &mut WinitApp, roots: &[PathEntry]) {
    let (tx, finished) = mpsc::channel();
    app.jobs.song_scan.pending = Some(PendingSongScan {
        finished,
        progress: std::sync::Weak::new(),
        library_roots: Some((roots.to_vec(), mpsc::channel().1)),
        scope: SongScanScope::Startup,
        download_ids: Vec::new(),
        download_dirs: Vec::new(),
    });
    let mut report = ScanReport::default();
    let cleanup_error = app
        .check_scan_roots(roots)
        .and_then(|()| app.boot.library_db.finish_song_scan(&mut report, Some(roots), None))
        .err();
    tx.send(Ok(SongScanResult { report, cleanup_error, downloaded: Vec::new() })).unwrap();
    app.poll_pending_song_scan();
}

#[test]
#[ignore = "creates an isolated Winit event loop; run alone"]
fn startup_scan_refreshes_removed_root_even_when_no_charts_changed() {
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let (mut boot, chart, _) = super::boot_chart::registered_charts(&data);
    // The fixture adds native paths directly. Normal startup loads their saved spelling.
    crate::config::app_config::normalize_song_root_paths(&mut boot.app_config.songs.roots);
    let mut app = select_app(boot, &event_loop);
    app.save_app_config_now().unwrap();
    // Publish the saved spelling and bundled sample just as bootstrap does.
    app.publish_song_scope().unwrap();
    let roots = crate::songs_cmd::configured_library_roots(&app.boot.app_config, &data.paths);
    let song_root = app.boot.app_config.songs.roots[0].path.clone();
    let contains_root = |app: &WinitApp| {
        app.select
            .select_items
            .iter()
            .any(|item| matches!(item, SelectItem::Folder { path, .. } if path == &song_root))
    };
    app.reload_select_items();
    wait_for_select_list(&mut app);
    assert!(contains_root(&app));
    finish_unchanged_scan(&mut app, &roots);
    assert!(!app.select.list_loader.loading());

    let mut saved = app.boot.app_config.clone();
    saved.songs.roots.clear();
    crate::config::save::save_app_config(&data.paths.config_toml, &saved).unwrap();
    finish_unchanged_scan(&mut app, &roots);
    assert!(app.select.list_loader.loading());
    wait_for_select_list(&mut app);
    assert!(contains_root(&app));

    app.boot.app_config.songs.roots.clear();
    app.save_app_config_now().unwrap();
    app.publish_song_scope().unwrap();
    finish_unchanged_scan(&mut app, &roots);
    wait_for_select_list(&mut app);
    assert!(!contains_root(&app));
    assert!(app.boot.library_db.chart_id_by_chart_file_path(&chart).unwrap().is_some());
}

#[test]
#[ignore = "creates an isolated Winit event loop; run alone"]
fn select_ranking_cache_is_invalidated_by_mode_edits_and_ir_folder_settings() {
    use crate::screens::result_ir::{ResultIrRanking, ResultIrRankingEntry};
    use bmz_core::key_mode::InputKeyMode;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let (mut boot, chart, _) = super::boot_chart::registered_charts(&data);
    crate::config::app_config::normalize_song_root_paths(&mut boot.app_config.songs.roots);
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&chart).unwrap().unwrap();
    let sha = boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
    let mut provider = crate::config::profile_config::IrProviderConfig::bmz_ir();
    provider.provider_key = provider.provider.clone();
    provider.base_url = "http://127.0.0.1:9".into();
    provider.enabled = true;
    provider.account_id = "test".into();
    let ir = crate::config::profile_config::IrConfig {
        primary_provider: provider.provider_key.clone(),
        providers: vec![provider],
        ..Default::default()
    };
    let mut app = select_app(boot, &event_loop);
    app.first_frame_startup_completed = true;
    assert!(app.select_maintenance_allowed());
    let cache_ranking = |app: &mut WinitApp| {
        app.select.select_ir.cache_result_global_ranking(
            &crate::storage::common::hash_to_hex(&sha),
            &ResultIrRanking {
                all_rules: None,
                scope: crate::ir::types::IrRankingScope::Global,
                entries: vec![ResultIrRankingEntry {
                    origin: None,
                    rank: 1,
                    player_name: "test".into(),
                    ex_score: 2,
                    clear: "Normal".into(),
                    bp: 0,
                    max_combo: 1,
                }],
                clear_rate: None,
                clear_counts: None,
                self_rank: None,
                previous_rank: None,
                total: Some(1),
            },
        )
    };
    let cached_target = |app: &WinitApp| {
        app.select.select_ir.resolved_target_for(&ir, Some(sha), TargetOption::IrTop, None)
    };
    // The fixture chart is 5K. Edit its primary rule from the 7K cursor,
    // then verify the old target is unavailable before any cursor change.
    app.boot.profile_config.activate_play_mode(InputKeyMode::K7);
    cache_ranking(&mut app);
    assert!(cached_target(&app).is_some());
    let before = SelectScoreContext::from_profile(&app.boot.profile_config);
    app.boot.profile_config.activate_play_mode(InputKeyMode::K5);
    app.boot.profile_config.play.rule_mode = bmz_gameplay::rule::RuleMode::Dx;
    app.boot.profile_config.activate_play_mode(InputKeyMode::K7);
    app.sync_changed_select_score_context(before);
    assert!(cached_target(&app).is_none());
    wait_for_select_list(&mut app);

    // Both inactive and active LN edits invalidate the scored chart while
    // keeping the same file's media reusable on retry.
    let prepared = crate::screens::play_session::prepare_play_chart(
        &app.boot.library_db,
        chart_id,
        &Default::default(),
        false,
    )
    .unwrap();
    for active in [InputKeyMode::K7, InputKeyMode::K5] {
        app.boot.profile_config.activate_play_mode(active);
        app.play.play_media_cache = Some(PlayMediaCache {
            chart_id,
            prepared_chart: Some(prepared.clone()),
            chart_normalization_gain: 0.75,
            bga_frames: Default::default(),
            bga_animations: Default::default(),
            bga_assets: Vec::new(),
            video_bga_decoders: Default::default(),
        });
        let before = SelectScoreContext::from_profile(&app.boot.profile_config);
        if active == InputKeyMode::K7 {
            app.boot.profile_config.source_options.get_mut("5k").unwrap().ln_mode_policy =
                crate::ln_policy::LnPolicySetting::ForceCn;
        } else {
            app.boot.profile_config.play.ln_mode_policy =
                crate::ln_policy::LnPolicySetting::ForceHcn;
        }
        app.sync_changed_select_score_context(before);
        let cache = app.play.play_media_cache.as_ref().unwrap();
        assert!(cache.prepared_chart.is_none());
        assert_eq!(cache.chart_normalization_gain, 0.75);
        wait_for_select_list(&mut app);
    }
    app.boot.profile_config.activate_play_mode(InputKeyMode::K7);

    cache_ranking(&mut app);
    assert!(cached_target(&app).is_some());
    assert!(app.select.applied_ir_roots.is_empty());
    app.boot.app_config.songs.roots[0].disable_ir = true;
    app.load_songs_and_reload(false);
    assert_eq!(app.select.applied_ir_roots.len(), 1);
    assert!(cached_target(&app).is_none());
    let profile_root = app.boot.profile_paths.root_dir.clone();
    let load_policy = || crate::ir::folder_privacy::FolderPrivacy::load(&profile_root).unwrap();
    assert!(load_policy().blocks_path(&chart));
    app.boot.app_config.songs.roots[0].disable_ir = false;
    app.queue_app_config_save("test before debounced save");
    assert!(app.select.applied_ir_roots.is_empty());
    assert!(!load_policy().blocks_path(&chart));
    let pending = app.jobs.song_scan.pending.take().unwrap();
    let (roots, check) = pending.library_roots.unwrap();
    let reply = check.recv_timeout(Duration::from_secs(10)).unwrap();
    reply.send(app.check_scan_roots(&roots)).unwrap();
    let result = pending.finished.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
    assert!(result.cleanup_error.is_none());
}

#[test]
#[ignore = "creates an isolated Winit event loop; run alone"]
fn startup_course_repair_updates_the_open_course_list_once() {
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let (mut boot, path, _) = super::boot_chart::registered_charts(&data);
    let id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let sha = boot.library_db.chart_sha256_by_chart_id(id).unwrap().unwrap();
    let course = super::course_sources::course_definition(id, sha);
    let course_id = boot.library_db.upsert_course("test", &course, 0, 1).unwrap();
    boot.library_db
        .conn()
        .execute("UPDATE course_entries SET chart_id = NULL WHERE course_id = ?1", [course_id])
        .unwrap();
    let mut app = select_app(boot, &event_loop);
    app.change_select_list(SelectListAction::Enter(COURSE_ROOT_PATH.into()));
    wait_for_select_list(&mut app);
    let resolved = |app: &WinitApp| {
        app.select
            .select_items
            .iter()
            .find_map(|item| match item {
                SelectItem::Course(row) if row.course_id == course_id => Some(row.resolved_count),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(resolved(&app), 0);

    for expected in [2, 0] {
        let repair =
            crate::storage::migration::repair_course_entry_chart_links_once(&data.paths.library_db)
                .unwrap();
        assert_eq!(repair.repaired_entries, expected);
        let (tx, rx) = mpsc::channel();
        app.jobs.pending_course_link_repair = Some(rx);
        tx.send(Ok(repair)).unwrap();
        app.poll_pending_course_link_repair();
        assert_eq!(app.select.list_loader.loading(), expected > 0);
        wait_for_select_list(&mut app);
        assert_eq!(resolved(&app), 2);
    }
}
