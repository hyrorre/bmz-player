use super::*;
use crate::screens::play_finish::FinishResultMode;
use bmz_gameplay::input::backend::DeviceTimestamp;
#[cfg(target_os = "windows")]
use winit::platform::windows::EventLoopBuilderExtWindows;
#[cfg(target_os = "linux")]
use winit::platform::x11::EventLoopBuilderExtX11;

fn enter_result(app: &mut WinitApp, chart_id: i64) {
    app.clear_pending_play_start();
    show_result_fixture(app, chart_id);
}

fn show_result_fixture(app: &mut WinitApp, chart_id: i64) {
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

fn control_event(app: &mut WinitApp, control: PhysicalControl, pressed: bool) {
    let event = match &control {
        PhysicalControl::KeyboardKey(name) => ControlInputEvent::keyboard_parts(
            PhysicalKey::Code(match name.as_str() {
                "C" => KeyCode::KeyC,
                "V" => KeyCode::KeyV,
                _ => unreachable!(),
            }),
            if pressed { ElementState::Pressed } else { ElementState::Released },
            false,
        ),
        PhysicalControl::GamepadButton(name) => {
            ControlInputEvent::gamepad_button(&crate::input::gamepad::GamepadButtonEvent {
                name: name.clone(),
                device_id: DeviceId(16),
                pressed,
                timestamp: DeviceTimestamp::MonotonicNs(0),
                synthesized_analog_axis: false,
            })
        }
        _ => unreachable!(),
    };
    app.input.track_control(&event);
    app.sync_result_lane_holds_from_pressed_controls();
}

fn with_result_app(test: impl FnOnce(Box<WinitApp>, i64, &std::path::Path)) {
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
fn practice_direct_and_random_start_use_the_chart_rule_before_decide() {
    use crate::app::play_flow_launch_preload::ChartPlaySourcePolicy;
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};

    with_result_app(|mut app, id, _| {
        assert_eq!(app.key_mode_for_chart(id), SourceKeyMode::K5);
        app.boot.profile_config.activate_play_mode(InputKeyMode::K5);
        app.boot.profile_config.play.rule_mode = RuleMode::Dx;
        app.boot.profile_config.play.gauge_auto_shift = GaugeAutoShiftConfig::BestClear;
        app.boot.profile_config.activate_play_mode(InputKeyMode::K7);
        app.boot.profile_config.play.rule_mode = RuleMode::Beatoraja;
        app.select.gauge_option = GaugeTypeConfig::Hard;
        app.select.gauge_auto_shift_option = GaugeAutoShiftConfig::Off;
        app.select.session_mode = SessionMode::Practice;
        let selected = app.current_select_play_options();
        for direct in [true, false] {
            if direct {
                app.enter_practice(id, PracticeCliOverrides::default());
            } else {
                app.start_chart_with_policy(id, ChartPlaySourcePolicy::RequireExactHash);
            }
            let decide = app.play.pending_decide.take().unwrap();
            let practice = decide.launch.into_practice_session().unwrap();
            assert_eq!(app.boot.profile_config.active_source_mode, SourceKeyMode::K7);
            assert_eq!(app.current_select_play_options(), selected);
            assert_eq!(practice.rules.rule_mode, RuleMode::Dx);
            assert_eq!(practice.property.start_gauge, 100);
            assert_eq!(decide.options.gauge_auto_shift, GaugeAutoShiftConfig::BestClear);
            let pending = app.play.pending_play_preload.take().unwrap();
            let loaded = pending.rx.recv_timeout(Duration::from_secs(15)).unwrap().result.unwrap();
            assert_eq!(loaded.preloaded.score_key.rule_mode, practice.rules.rule_mode);
            if !direct {
                let key = loaded.preloaded.score_key;
                let mut score = crate::storage::score_db::fixture_score_record(
                    10,
                    bmz_core::clear::ClearType::Normal,
                );
                score.chart_sha256 = key.chart_sha256;
                score.ln_policy = key.ln_policy;
                score.double_option = key.double_option;
                score.rule_mode = key.rule_mode.as_str().to_owned();
                score.score.max_combo = 5;
                app.boot.score_db.insert_score(&score).unwrap();
                app.play.preloaded_play_session = Some(loaded);
                app.play.practice_session = Some(practice);
                app.enter_play_scene(id, decide.options, decide.snapshot);
                app.refresh_practice_preview_snapshot();
                assert_eq!(app.boot.profile_config.active_source_mode, SourceKeyMode::K5);
                let preview = app.play.practice_session.as_ref().unwrap();
                assert_eq!(preview.rules.rule_mode, RuleMode::Dx);
                let snapshot = app.play.last_play_snapshot.as_ref().unwrap();
                assert!(snapshot.practice_preview);
                assert_eq!(snapshot.skin_attempt.chart_records.max_combo, Some(5));
                assert_eq!(snapshot.skin_attempt.chart_records.play_count, 1);
            }
        }
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn lr2_preloaded_layout_never_reselects_the_primary_rule() {
    use crate::screens::play_session::build_prepared_play_session_from_preloaded;
    use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};
    with_result_app(|mut app, _, path| {
        let path = path.with_file_name("lr2-layout.bms");
        // An empty channel 21 switches only OpenLR2's layout scan to 14K.
        std::fs::write(
            &path,
            "#BPM 120\n#WAV01 a.wav\n#00111:01\n#00115:01\n#00118:01\n#00119:01\n#00121:00\n",
        )
        .unwrap();
        let id = crate::storage::import::import_chart_file(
            &mut app.boot.library_db,
            &path,
            None,
            Some(1),
            0,
        )
        .unwrap()
        .chart_id;
        app.boot.profile_config.activate_play_mode(InputKeyMode::K14);
        app.boot.profile_config.play.rule_mode = RuleMode::Dx;
        app.boot.profile_config.activate_play_mode(InputKeyMode::K7);
        app.boot.profile_config.play.rule_mode = RuleMode::Lr2;
        assert_eq!(app.key_mode_for_chart(id), SourceKeyMode::K7);
        let options = app.play_start_options();
        app.start_play_preload(id, options.clone());
        // Force the fast path: the worker has published the rebuilt chart before Decide ends.
        let loaded = app
            .play
            .pending_play_preload
            .as_ref()
            .unwrap()
            .rx
            .recv_timeout(Duration::from_secs(15))
            .unwrap()
            .result
            .unwrap();
        let snapshot = app.decide_snapshot_for_chart(id);
        app.enter_play_scene(id, options, snapshot);
        assert_eq!(app.boot.profile_config.active_source_mode, SourceKeyMode::K7);
        assert_eq!(app.boot.profile_config.active_play_mode, InputKeyMode::K14);
        let play = build_prepared_play_session_from_preloaded(
            loaded.preloaded,
            &app.boot.profile_config,
            loaded.session_options,
            Box::new(loaded.input),
        );
        assert_eq!(play.score_key.rule_mode, RuleMode::Lr2);
        assert_eq!(play.session.rule_mode, play.score_key.rule_mode);
        assert!(!play.score_save_disabled);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn result_retries_restart_the_recording_and_keep_manual_play_separate() {
    use crate::ln_policy::{LnPolicySetting, LnScorePolicy};
    use crate::screens::play_session::build_prepared_play_session_from_preloaded;
    use crate::storage::replay::ReplayFile;
    use bmz_core::time::TimeUs;

    with_result_app(|mut app, _, path| {
        let path = path.with_file_name("clock.bms");
        std::fs::write(&path, "#TITLE Retry\n#BPM 120\n#RANK 1\n#DEFEXRANK 82\n#WAV01 a.wav\n#00011:01\n#00159:0101\n")
            .unwrap();
        let imported = crate::storage::import::import_chart_file(
            &mut app.boot.library_db,
            &path,
            None,
            Some(1),
            0,
        )
        .unwrap();
        let id = imported.chart_id;
        app.boot.profile_config.play.rule_mode = RuleMode::Lr2;
        app.boot.profile_config.play.additional_rules = vec![RuleMode::Dx];
        app.boot.profile_config.play.ln_mode_policy = LnPolicySetting::AutoLn;
        let event = bmz_core::replay::ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind: bmz_core::input::InputKind::Press,
            time: TimeUs(1_000_000),
            device_kind: bmz_core::input::InputDeviceKind::Keyboard,
            scratch_direction: None,
        };
        let mut file = ReplayFile::new(
            imported.chart.identity.file_sha256,
            1,
            None,
            ArrangeOption::Normal,
            Some(1729),
            None,
            vec![event],
        );
        file.recorded_beatoraja_rule = true;
        file.ln_policy = "ForceCn".into();
        let receive = |app: &mut WinitApp| {
            let pending = app.play.pending_play_preload.take().unwrap();
            pending.rx.recv_timeout(Duration::from_secs(15)).unwrap().result.unwrap()
        };
        app.start_external_replay(Ok(file));
        let initial = app.play.last_play_snapshot.as_ref().unwrap();
        assert_eq!(initial.total_notes, 3);
        // #DEFEXRANK is relative to 7K NORMAL (75%).
        assert_eq!(initial.judge_rank, Some(82 * 75 / 100));
        assert_eq!(
            initial.rule_mode_index,
            crate::skin_extension::rule_mode_index(RuleMode::Beatoraja)
        );
        let recorded = receive(&mut app).preloaded;
        assert_eq!(recorded.score_key.rule_mode, RuleMode::Beatoraja);
        assert_eq!(recorded.score_key.ln_policy, LnScorePolicy::ForceCn);
        assert_eq!(recorded.chart.metadata.start_note_margin, TimeUs(1_000_000));
        assert_eq!(bmz_gameplay::score::scored_note_count(&recorded.chart), 3);

        // R, KEY5 and KEY7 must all replay the same input from the beginning.
        // Each retry supplies the next Result's own launch, without a slot.
        for key in [None, Some("C"), Some("V")] {
            app.finish_pending_play_start();
            show_result_fixture(&mut app, id);
            let finished = app.result.finished_play.as_mut().unwrap();
            finished.replay_playback = true;
            finished.result.chart_sha256 = imported.chart.identity.file_sha256;
            if let Some(name) = key {
                control_event(&mut app, PhysicalControl::KeyboardKey(name.into()), true);
                app.apply_result_action(ResultAction::Leave, false);
            } else {
                app.apply_result_action(ResultAction::Retry, false);
            }
            app.result.result_exit.as_mut().unwrap().started_at =
                Instant::now() - Duration::from_secs(60);
            app.advance_result_exit();
            if let Some(name) = key {
                control_event(&mut app, PhysicalControl::KeyboardKey(name.into()), false);
            }
            assert!(app.result.finished_play.is_none(), "{key:?}");
            let options = &app.play.pending_play_start.as_ref().unwrap().options;
            let player = options.replay_player.as_ref().expect("retry lost replay input");
            assert_eq!(player.events, [event]);
            assert_eq!(player.next_index, 0);
            assert_eq!(options.arrange_seed, Some(1729));
            assert!(!options.autoplay);
            let loaded = receive(&mut app);
            let again = &loaded.preloaded;
            assert_eq!(again.score_key, recorded.score_key);
            assert_eq!(again.chart.metadata.start_note_margin, TimeUs(1_000_000));
            assert_eq!(bmz_gameplay::score::scored_note_count(&again.chart), 3);
            let play = build_prepared_play_session_from_preloaded(
                loaded.preloaded,
                &app.boot.profile_config,
                loaded.session_options,
                Box::new(loaded.input),
            );
            assert_eq!(play.session.rule_mode, RuleMode::Beatoraja);
            assert_eq!(play.session.comparisons.len(), 1);
            assert_eq!(play.session.comparisons[0].session.rule_mode, RuleMode::Dx);
        }

        // A subsequent human attempt must still use the selected profile.
        // Even a supplied cache from another scoring context must be rejected.
        enter_result(&mut app, id);
        app.result.finished_play.as_mut().unwrap().result.chart_sha256 =
            recorded.chart.identity.file_sha256;
        app.result.finished_play.as_mut().unwrap().applied_arrange =
            recorded.applied_arrange.clone();
        app.play.play_media_cache = Some(PlayMediaCache {
            chart_id: id,
            prepared_chart: Some(recorded.prepared_chart()),
            chart_normalization_gain: 1.0,
            bga_frames: Default::default(),
            bga_animations: Default::default(),
            bga_assets: vec![],
            video_bga_decoders: Default::default(),
        });
        app.retry_last_chart_with_mode(ResultRetryMode::SameArrange);
        let initial = app.play.last_play_snapshot.as_ref().unwrap();
        assert_eq!(initial.total_notes, 2);
        assert_eq!(initial.judge_rank, Some(50)); // LR2 reads #RANK 1.
        assert_eq!(initial.rule_mode_index, crate::skin_extension::rule_mode_index(RuleMode::Lr2));
        let retry = receive(&mut app).preloaded;
        assert!(!Arc::ptr_eq(&recorded.chart, &retry.chart));
        assert_eq!(retry.score_key.rule_mode, RuleMode::Lr2);
        assert_eq!(retry.score_key.ln_policy, LnScorePolicy::ForceLn);
        assert_eq!(retry.chart.metadata.start_note_margin, TimeUs(2_000_000));
        assert_eq!(bmz_gameplay::score::scored_note_count(&retry.chart), 2);
        assert_eq!(
            retry.applied_arrange.bms_random_choices,
            recorded.applied_arrange.bms_random_choices
        );
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn external_replay_drop_selects_by_hash_and_discards_stale_loads() {
    use crate::storage::replay::{ReplayFile, save_replay};
    with_result_app(|mut app, chart_id, path| {
        let hash = bmz_chart::import::import_chart(path, Some(1), false)
            .unwrap()
            .chart
            .identity
            .file_sha256;
        let replay = |sha| ReplayFile::new(sha, 1, None, ArrangeOption::Normal, None, None, vec![]);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("対戦 01.bmzreplay");
        let text = Localizer::new(app.boot.profile_config.ui.locale());
        assert!(app.can_open_select_drop());
        app.select.ir_battle.active = true;
        assert!(!app.can_open_select_drop());
        app.select.ir_battle.active = false;
        app.select.ir_battle.hold_started_at = Some(Instant::now());
        assert!(!app.can_open_select_drop());
        app.select.ir_battle.hold_started_at = None;
        app.select.autoplay_folder =
            Some(AutoplayFolderSession { chart_ids: vec![chart_id], next_index: 0 });
        assert!(!app.can_open_select_drop());
        app.select.autoplay_folder = None;
        assert!(app.can_open_select_drop());
        app.start_external_replay(Ok(replay([0; 32])));
        assert_eq!(
            app.smoke.left_overlay_toast.take().unwrap().message,
            text.text("toast-replay-missing-chart")
        );
        let (tx, rx) = mpsc::channel();
        app.jobs.dropped_replay = Some(play_flow_replay::DroppedReplay { rx, cancelled: false });
        enter_result(&mut app, chart_id);
        app.poll_dropped_replay();
        app.result.finished_play = None;
        app.open_external_replay(&file);
        tx.send(Ok(replay(hash))).unwrap();
        app.poll_dropped_replay();
        assert_eq!(app.view_state(), AppViewState::Select);
        assert!(app.jobs.dropped_replay.is_none());
        assert!(app.smoke.left_overlay_toast.is_none());
        app.boot.profile_config.play.assist.auto_scratch = true;
        app.boot.profile_config.play.assist.mark_note = true;
        save_replay(&file, &replay(hash).with_freq_semitones(-3)).unwrap();
        let bytes = std::fs::read(&file).unwrap();
        app.set_search_mode(true);
        app.open_dropped_file(path);
        assert!(!app.viewer_mode);
        assert!(app.select.search.is_active());
        app.open_dropped_file(&file);
        assert!(app.jobs.dropped_replay.is_some());
        app.open_dropped_file(&dir.path().join("missing.bmzreplay"));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.jobs.dropped_replay.is_some() {
            assert!(Instant::now() < deadline);
            app.poll_dropped_replay();
            std::thread::yield_now();
        }
        let pending = app.play.pending_play_start.as_ref().unwrap();
        // The fixture registers two identical copies. Either verified source is valid.
        let source =
            app.boot.library_db.verified_chart_source_with_bytes(pending.chart_id).unwrap();
        assert_eq!(source.source.chart.sha256, hash);
        assert!(pending.options.replay_player.is_some());
        assert!(pending.options.read_archive_assets);
        assert!(pending.options.assist.mark_note);
        assert!(!pending.options.assist.auto_scratch);
        assert_eq!(pending.options.freq_semitones, -3);
        assert_eq!(pending.options.playback_rate_percent, 84);
        assert!(!app.select.search.is_active());
        assert!(!app.can_open_select_drop());
        assert_eq!(std::fs::read(file).unwrap(), bytes);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn exiting_select_viewer_saves_select_settings_without_resuming_select() {
    use crate::config::app_config::DifficultyTableSource;
    use crate::difficulty_table::{FetchedDifficultyTable, FetchedTableEntry};
    use crate::storage::common::hash_to_hex;

    with_result_app(|mut app, chart_id, path| {
        let original_hash =
            app.boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
        std::fs::write(path, "#TITLE Viewer edit\n#BPM 120\n#00111:01\n").unwrap();
        let sha256 = bmz_chart::import::import_chart(path, Some(1), false)
            .unwrap()
            .chart
            .identity
            .file_sha256;
        assert_ne!(sha256, original_hash);
        let source = "https://example.com/local-table";
        app.boot.app_config.tables.sources =
            vec![DifficultyTableSource { url: source.into(), enabled: true }];
        app.boot
            .library_db
            .upsert_difficulty_table(&FetchedDifficultyTable {
                source_url: source.into(),
                head_url: source.into(),
                name: "Fixture table".into(),
                symbol: "sl".into(),
                level_order: vec![],
                entries: vec![FetchedTableEntry {
                    level: "12".into(),
                    sha256: hash_to_hex(&sha256),
                    ..Default::default()
                }],
                courses: vec![],
                fetched_at: 1,
            })
            .unwrap();

        let mut options = app.current_select_play_options();
        options.arrange = ArrangeOption::Mirror;
        options.gauge = GaugeTypeConfig::Hard;
        options.target = TargetOption::IrTop;
        options.gauge_auto_shift = GaugeAutoShiftConfig::Continue;
        options.bottom_shiftable_gauge = BottomShiftableGaugeConfig::Normal;
        options.hs_fix = HsFixOption::MinBpm;
        app.set_select_play_options(options);
        let previous_hispeed = app.boot.profile_config.lane.hispeed;
        app.boot.profile_config.select.mode_filter = "14K".into();
        app.boot.profile_config.select.difficulty_filter = "HYPER".into();
        app.boot.profile_config.select.sort = "BPM".into();

        app.integrations.last_scene_kind = Some(AppSceneKind::Select);
        app.select.select_scene_timer_armed = true;
        let select_started_at = app.select.select_scene_started_at;
        app.audio.select_bgm_pending = false;
        app.open_dropped_file(path);
        assert!(app.viewer_mode && app.select_viewer.is_some());
        assert_ne!(app.select.target_option, options.target);
        let snapshot = app.play.last_play_snapshot.as_ref().unwrap();
        assert_eq!(snapshot.difficulty_tables.joined(), "sl12");
        assert_eq!(snapshot.table_text_primary, "Fixture table");
        assert!(app.play_library().list_difficulty_tables().unwrap().is_empty());
        assert_eq!(
            app.boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap(),
            Some(original_hash)
        );
        app.boot.profile_config.select.mode_filter = "ALL".into();
        let profile_path = app.boot.profile_paths.profile_toml.clone();
        app.save_profile_config_now().unwrap();
        assert_eq!(
            crate::config::load::load_profile_config(&profile_path).unwrap().select.mode_filter,
            "14K"
        );

        app.save_configs_for_exit(Some(37.0), "test window close");

        let saved =
            crate::config::load::load_profile_config(&app.boot.profile_paths.profile_toml).unwrap();
        assert_eq!(saved.select.mode_filter, "14K");
        assert_eq!(saved.select.difficulty_filter, "HYPER");
        assert_eq!(saved.select.sort, "BPM");
        let saved_options = select_play_options_from_profile(&saved.play);
        assert_eq!(saved_options.arrange, options.arrange);
        assert_eq!(saved_options.gauge, options.gauge);
        assert_eq!(saved_options.target, options.target);
        assert_eq!(saved_options.gauge_auto_shift, options.gauge_auto_shift);
        assert_eq!(saved_options.bottom_shiftable_gauge, options.bottom_shiftable_gauge);
        assert_eq!(saved_options.hs_fix, options.hs_fix);
        assert_eq!(saved_options.session_mode, SessionMode::Normal);
        assert_eq!(saved.lane.hispeed, previous_hispeed);
        assert!(app.select_viewer.is_none() && !app.viewer_mode);
        assert!(app.play.pending_play_start.is_none() && app.play.active_play.is_none());
        assert!(app.select.select_scene_timer_armed);
        assert_eq!(app.select.select_scene_started_at, select_started_at);
        assert!(!app.audio.select_bgm_pending);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn only_explicit_resident_viewer_automatically_saves_configs() {
    with_result_app(|mut app, _, _| {
        let app_path = app.boot.app_paths.config_toml.clone();
        let profile_path = app.boot.profile_paths.profile_toml.clone();
        let config_files = || [&app_path, &profile_path].map(|path| std::fs::read(path).unwrap());
        let before = config_files();
        let mut normal_profile = crate::config::load::load_profile_config(&profile_path).unwrap();

        app.viewer_mode = true;
        app.select.session_mode = SessionMode::Autoplay;
        app.save_configs_after_play(Some(2.0), "test natural viewer end");
        app.jobs.config_saver.flush();
        assert_eq!(config_files(), before);
        app.save_configs_for_exit(Some(2.0), "test viewer process exit");
        assert_eq!(config_files(), before);

        normal_profile.lane.hispeed = 3.0;
        crate::config::save::save_profile_config(&profile_path, &normal_profile).unwrap();
        app.boot.profile_config = crate::config::load::load_profile_config(&profile_path).unwrap();
        app.viewer_resident = true;
        app.integrations.exit_configs_saved = false;
        app.save_configs_for_exit(Some(4.0), "test resident viewer exit");
        let saved = crate::config::load::load_profile_config(&profile_path).unwrap();
        assert_eq!(saved.lane.hispeed, 4.0);
        assert_eq!(saved.play.session_mode, Some(SessionMode::Autoplay));
    });
}

#[test]
#[ignore = "requires an isolated Windows Winit event loop, offscreen GPU and audio output"]
fn chart_drop_viewer_is_transient_and_resumes_normal_play() {
    use crate::config::profile_config::{IrProviderConfig, IrSendPolicyConfig};
    use crate::storage::network_db::IrScoreJobListFilter;
    use std::net::TcpListener;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _runtime = runtime.enter();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();

    with_result_app(|mut app, chart_id, existing| {
        let original_hash =
            app.boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let replacement = dir.path().join("編集 中.BMS");
        let broken = dir.path().join("broken.bmson");
        let modified_bytes = b"#TITLE Unreleased edit\n#BPM 120\n#00111:01\n";
        std::fs::write(existing, modified_bytes).unwrap();
        std::fs::write(&replacement, "#TITLE Another private chart\n#BPM 150\n#00112:01\n")
            .unwrap();
        std::fs::write(&broken, "{ invalid").unwrap();

        let mut provider = IrProviderConfig::bmz_ir();
        provider.provider_key = provider.provider.clone();
        provider.base_url = format!("http://{}", listener.local_addr().unwrap());
        provider.enabled = true;
        provider.send_policy = IrSendPolicyConfig::Always;
        app.boot.profile_config.ir.primary_provider = provider.provider_key.clone();
        app.boot.profile_config.ir.providers = vec![provider];
        app.boot.profile_config.replay.auto_save = true;
        app.select.target_option = TargetOption::IrTop;
        app.select.folder_stack = vec!["fixture".to_owned()];
        app.select.selected_index = 2;
        app.select.session_mode = SessionMode::Normal;
        app.select.hs_fix_option = HsFixOption::MinBpm;
        app.select.gauge_auto_shift_option = GaugeAutoShiftConfig::Continue;
        app.select.bottom_shiftable_gauge_option = BottomShiftableGaugeConfig::Normal;
        let selected_options = app.current_select_play_options();
        let selected_modes = app.boot.profile_config.active_play_mode;
        let app_roots = app
            .boot
            .app_config
            .songs
            .roots
            .iter()
            .map(|root| root.path.clone())
            .collect::<Vec<_>>();
        let ir_jobs = |app: &WinitApp| {
            app.boot.network_db.count_ir_score_jobs(&IrScoreJobListFilter::default()).unwrap()
        };

        app.select.select_option_panel = 1;
        app.open_dropped_file(existing);
        assert!(!app.viewer_mode);
        app.select.select_option_panel = 0;
        enter_result(&mut app, chart_id);
        app.open_dropped_file(existing);
        assert_eq!(app.view_state(), AppViewState::Result);
        app.result.finished_play = None;

        app.open_dropped_file(&broken);
        assert_eq!(app.view_state(), AppViewState::Select);
        assert!(app.select_viewer.is_none());
        assert!(app.smoke.left_overlay_toast.take().is_some());

        app.ensure_audio_output();
        assert!(app.audio.audio_runtime.is_some(), "Windows test audio device unavailable");
        app.open_dropped_file(existing);
        assert_eq!(app.view_state(), AppViewState::Play);
        let pending = app.play.pending_play_start.as_ref().unwrap();
        assert!(pending.options.autoplay && pending.options.score_save_disabled);
        assert_eq!(
            app.play_library().list_charts_by_ids(&[pending.chart_id]).unwrap()[0].title,
            "Unreleased edit"
        );
        let first_generation = app.play.play_preload_generation;
        app.open_dropped_file(&replacement);
        assert_eq!(app.play.play_preload_generation, first_generation);

        let exit = Stroke {
            physical_key: PhysicalKey::Code(KeyCode::Escape),
            state: ElementState::Pressed,
            repeat: false,
            timestamp: DeviceTimestamp::MonotonicNs(0),
            text: None,
            native: false,
        };
        app.route_keyboard_input(&exit);
        assert_eq!(
            app.play.play_ending.as_ref().unwrap().completion,
            PlayEndingCompletion::ViewerExit
        );
        app.finish_play_ending();
        assert!(!app.viewer_mode && app.select_viewer.is_none());
        assert!(app.play.pending_play_preload.is_none());
        assert!(!app.shutdown_requested.load(Ordering::SeqCst));
        app.chart_drop_since_redraw = false;

        let pump = |app: &mut WinitApp, until: fn(&WinitApp) -> bool| {
            let limit = Instant::now() + Duration::from_secs(12);
            while !until(app) {
                assert!(Instant::now() < limit, "scene {:?} did not advance", app.view_state());
                app.chart_drop_since_redraw = false;
                app.drain_pending_skins();
                app.poll_scene_skin_entries();
                app.poll_chart_bga_texture_load();
                app.poll_play_preload();
                app.refresh_play_target_from_source();
                app.advance_play_ending();
                app.consume_active_play();
                std::thread::sleep(Duration::from_millis(4));
            }
        };
        app.open_dropped_file(existing);
        pump(&mut app, |app| app.viewer_waiting);
        app.open_dropped_file(&broken);
        assert!(app.viewer_waiting);
        app.open_dropped_file(&replacement);
        assert!(app.select_viewer.is_some() && !app.viewer_waiting);
        assert_eq!(app.play.last_play_snapshot.as_ref().unwrap().title, "Another private chart");
        pump(&mut app, |app| app.viewer_waiting);

        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(
            app.boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap(),
            Some(original_hash)
        );
        assert!(app.boot.library_db.chart_id_by_chart_file_path(&replacement).unwrap().is_none());
        assert_eq!(std::fs::read(existing).unwrap(), modified_bytes);
        assert!(app.boot.score_db.recent_history(1, 0).unwrap().is_empty());
        assert!(app.boot.score_db.all_best_scores().unwrap().is_empty());
        let stats = app.boot.score_db.player_stats().unwrap();
        assert_eq!((stats.play_count, stats.clear_count, stats.playtime_seconds), (0, 0, 0));
        assert_eq!(std::fs::read_dir(&app.boot.profile_paths.replay_dir).unwrap().count(), 0);
        assert_eq!(ir_jobs(&app), 0);

        app.route_keyboard_input(&exit);
        app.finish_play_ending();
        assert_eq!(app.view_state(), AppViewState::Select);
        assert_eq!(app.select.folder_stack, ["fixture"]);
        assert_eq!(app.select.selected_index, 2);
        assert_eq!(app.select.session_mode, SessionMode::Normal);
        assert_eq!(app.select.hs_fix_option, HsFixOption::MinBpm);
        assert_eq!(app.current_select_play_options(), selected_options);
        assert_eq!(app.boot.profile_config.active_play_mode, selected_modes);
        assert_eq!(
            app.boot
                .app_config
                .songs
                .roots
                .iter()
                .map(|root| root.path.clone())
                .collect::<Vec<_>>(),
            app_roots
        );
        assert!(!app.shutdown_requested.load(Ordering::SeqCst));
        assert!(
            app.play.practice_chart_zero_time.is_none() && app.play.last_play_snapshot.is_none()
        );

        std::fs::write(existing, "#TITLE Original\n#BPM 120\n#00011:01\n").unwrap();
        let options = app.play_start_options();
        app.start_chart_with_options(chart_id, options);
        app.open_dropped_file(&replacement);
        assert!(app.select_viewer.is_none());
        pump(&mut app, |app| app.play.active_play.is_some());
        assert!(!app.play.active_play.as_ref().unwrap().running.score_save_disabled);
        pump(&mut app, |app| app.result.finished_play.is_some());
        assert_eq!(app.boot.score_db.recent_history(2, 0).unwrap().len(), 1);
        assert_eq!(ir_jobs(&app), 1);
        assert!(listener.accept().is_ok(), "normal play must reach the local IR listener");
    });
}

fn finish_replay_fixture(
    app: &mut WinitApp,
    path: &std::path::Path,
    played_at: i64,
    finish_mode: FinishResultMode,
) -> FinishedPlaySession {
    app.boot.profile_config.replay.auto_save = false;
    finish_with_replay_config(app, path, played_at, finish_mode, Default::default())
}

fn finish_with_replay_config(
    app: &mut WinitApp,
    path: &std::path::Path,
    played_at: i64,
    finish_mode: FinishResultMode,
    assist: bmz_gameplay::session::AssistLevel,
) -> FinishedPlaySession {
    use crate::screens::play_finish::{
        FinishSessionResultRequest, finish_session_result, fixture_finished_session,
    };
    use bmz_core::input::{InputDeviceKind, InputEvent, InputKind, InputSource};

    let mut session = fixture_finished_session();
    session.assist.level = assist;
    session.chart = Arc::new(bmz_chart::import::import_chart(path, Some(1), false).unwrap().chart);
    session.replay_recorder.record(InputEvent {
        lane: Lane::Key1,
        kind: InputKind::Press,
        time: bmz_core::time::TimeUs(10),
        source: InputSource::Human,
        device_kind: InputDeviceKind::Keyboard,
        scratch_direction: None,
    });
    let key = crate::storage::score_db::ScoreKey::new(
        session.chart.identity.file_sha256,
        crate::ln_policy::LnScorePolicy::ForceLn,
    );
    finish_session_result(
        &mut app.boot.score_db,
        &mut app.boot.network_db,
        FinishSessionResultRequest {
            ir_privacy: None,
            profile_paths: &app.boot.profile_paths,
            replay_config: &app.boot.profile_config.replay,
            ir_config: &Default::default(),
            session: &session,
            played_at,
            applied_arrange: &Default::default(),
            source_ln_profile: crate::ln_policy::ChartLnProfile::from_chart(&session.chart),
            chart_length_ms: None,
            play_duration_ms: None,
            target_ex_score: None,
            score_key: key,
            practice_mode: false,
            finish_mode,
        },
    )
    .unwrap()
}

#[cfg(windows)]
#[test]
#[ignore = "requires isolated Winit, GPU, BMZ_TEST_FFMPEG and BMZ_TEST_NVENC_WORKER"]
fn result_video_export_shortcut_queues_unsaved_play_once_without_leaving() {
    with_result_app(|mut app, chart_id, path| {
        enter_result(&mut app, chart_id);
        app.boot.app_paths.resource_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data")
            .canonicalize()
            .unwrap();
        app.boot.profile_config.skin = Default::default();
        app.ui.video_export.configure_result_test();
        app.boot.profile_config.input.ui.bindings.push(
            crate::config::profile_config::BindingConfigEntry {
                device: "keyboard".into(),
                control: "F6".into(),
                action: Some(InputActionConfig::SelectExportVideo),
                lane: None,
                keyboard_slot: None,
                scratch: None,
            },
        );
        app.test_apply_input_config();
        let key = PhysicalControl::KeyboardKey("F6".into());
        let press = |app: &mut WinitApp, repeat| {
            app.route_finished_play_keyboard(&app.test_input(&key, true, repeat), false);
        };
        press(&mut app, false);
        assert!(!app.ui.video_export.is_running());
        let finished = finish_replay_fixture(&mut app, path, 1234, FinishResultMode::Normal);
        let id = finished.stored.score_history_id;
        app.result.finished_play = Some(finished);
        press(&mut app, true);
        assert!(!app.ui.video_export.is_running());
        press(&mut app, false);
        assert!(app.ui.video_export.is_running());
        assert!(app.result.result_exit.is_none());
        assert!(app.boot.score_db.replay_path_for_history(id).unwrap().is_none());
        assert!(app.result.finished_play.as_ref().unwrap().stored.pending_replay.is_some());
        app.result.finished_play = None;
        let text = Localizer::new(app.boot.profile_config.ui.locale());
        let deadline = Instant::now() + Duration::from_secs(60);
        let message = loop {
            if let Some(message) = app.ui.video_export.poll(text) {
                break message;
            }
            assert!(Instant::now() < deadline, "export timeout");
            std::thread::sleep(Duration::from_millis(30));
        };
        let files = std::fs::read_dir(app.boot.app_paths.data_dir.join("videos"))
            .unwrap_or_else(|err| panic!("{message}: {err}"));
        let json = files
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "json"))
            .unwrap_or_else(|| panic!("{message}"));
        let metadata: serde_json::Value =
            serde_json::from_slice(&std::fs::read(json).unwrap()).unwrap();
        assert_eq!(metadata["replay"]["played_at"], 1234);
        assert_eq!(metadata["replay"]["events"].as_array().unwrap().len(), 1);
        assert!(app.boot.score_db.replay_path_for_history(id).unwrap().is_none());
        assert!(!app.ui.video_export.is_running());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn result_replay_digits_and_skin_save_with_auto_save_off() {
    with_result_app(|mut app, chart_id, path| {
        enter_result(&mut app, chart_id);
        let finished = finish_replay_fixture(&mut app, path, 1234, FinishResultMode::Normal);
        let key = crate::storage::score_db::ScoreKey::new(
            finished.result.chart_sha256,
            finished.ln_policy,
        );
        let id = finished.stored.score_history_id;
        app.result.finished_play = Some(finished);
        let press = |app: &mut WinitApp, code: KeyCode, repeat| {
            let control = physical_key_to_control(PhysicalKey::Code(code)).unwrap();
            app.route_finished_play_keyboard(&app.test_input(&control, true, repeat), false);
        };
        assert!(app.result_input_ready());
        press(&mut app, KeyCode::Digit1, true);
        assert!(app.boot.score_db.replay_path_for_history(id).unwrap().is_none());
        app.boot
            .score_db
            .conn()
            .execute_batch(
                "CREATE TRIGGER block_slot BEFORE INSERT ON replay_slots
             BEGIN SELECT RAISE(ABORT, 'test save failure'); END;",
            )
            .unwrap();
        press(&mut app, KeyCode::Digit1, false);
        let text = Localizer::new(app.boot.profile_config.ui.locale());
        assert_eq!(
            app.build_overlay_snapshot(None).system_message,
            text.text("toast-result-replay-slot-save-failed")
        );
        let AppSceneSnapshot::Result(snapshot) = app.scene_snapshot() else { panic!() };
        assert!(!snapshot.replay_saved);
        assert_eq!(snapshot.saved_replay_slots, [false; 4]);
        app.boot.score_db.conn().execute_batch("DROP TRIGGER block_slot").unwrap();
        for code in [KeyCode::Digit1, KeyCode::Numpad2, KeyCode::Digit3] {
            press(&mut app, code, false);
        }
        app.execute_result_skin_event(318, 0);
        let mut args = FluentArgs::new();
        args.set("slot", 4);
        assert_eq!(
            app.build_overlay_snapshot(None).system_message,
            text.format("toast-result-replay-slot-saved", &args)
        );
        let AppSceneSnapshot::Result(snapshot) = app.scene_snapshot() else { panic!() };
        assert!(snapshot.replay_saved);
        assert_eq!(snapshot.saved_replay_slots, [true; 4]);
        assert_eq!(snapshot.replay_slots, [true; 4]);
        let path = app.boot.score_db.replay_path_for_history(id).unwrap().unwrap();
        for slot in app.boot.score_db.replay_slots_for_chart(key).unwrap() {
            assert_eq!(slot.unwrap().replay_path, path);
        }
        let file = crate::storage::replay::load_replay_for_chart(
            &app.boot.profile_paths.root_dir.join(path),
            key.chart_sha256,
        )
        .unwrap();
        assert_eq!(file.events.len(), 1);
        assert_eq!(file.events[0].time, bmz_core::time::TimeUs(10));

        app.result.finished_play = None;
        app.boot.profile_config.play.rule_mode = key.rule_mode;
        app.boot.profile_config.play.freq_semitones = 5;
        assert!(app.try_start_replay_for_chart(chart_id, 0, false));
        let options = &app.play.pending_play_start.as_ref().unwrap().options;
        assert!(!options.autoplay);
        assert_eq!(options.freq_semitones, file.recorded_freq_semitones());
        assert_eq!(options.replay_player.as_ref().unwrap().events[0].time, file.events[0].time);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn course_reimport_during_play_cannot_replace_the_shorter_course_replay() {
    use crate::app::tests::{course_sources::course_definition, course_transitions::active_course};
    use crate::config::profile_config::ReplaySlotRule;
    use crate::storage::{course_score_db::tests::sample_score, replay};

    with_result_app(|mut app, chart_id, path| {
        enter_result(&mut app, chart_id);
        app.boot.profile_config.replay.auto_save = true;
        app.boot.profile_config.replay.slot_rules = [ReplaySlotRule::Always; 4];
        let [first, second, last] = [100, 200, 300].map(|at| {
            finish_with_replay_config(
                &mut app,
                path,
                at,
                FinishResultMode::CourseStage,
                Default::default(),
            )
        });
        let sha = first.result.chart_sha256;
        let short = course_definition(chart_id, sha);
        let id = app.boot.library_db.upsert_course("test", &short, 0, 1).unwrap();
        let (_, short_identity) = app.course_identity_with_stored(id).unwrap();
        let short_hash = short_identity.course_hash;
        let mut old = sample_score(&short_hash, 0, "NoPlay", 1);
        old.chart_sha256s_json = short_identity.chart_sha256s_json;
        old.charts.resize(2, old.charts[0].clone());
        old.replays.resize(2, old.replays[0].clone());
        let mut originals = Vec::new();
        for i in 0..2 {
            let name = replay::imported_course_replay_file_name(
                &short_hash,
                old.ln_policy,
                old.rule_mode,
                0,
                i,
            );
            old.charts[i].position = i as i64;
            old.charts[i].chart_sha256 = sha;
            old.replays[i].position = i as i64;
            old.replays[i].chart_sha256 = sha;
            old.replays[i].replay_path = format!("replay/course-import-123456789abc/{name}");
            let file = app.boot.profile_paths.root_dir.join(&old.replays[i].replay_path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, b"original replay").unwrap();
            originals.push(file);
        }
        let imported = app
            .boot
            .score_db
            .insert_imported_course_replay(&old, 0, "source.brd", "original", None)
            .unwrap();
        let mut started = short.clone();
        started.entries.push(short.entries[0].clone());
        assert_eq!(app.boot.library_db.upsert_course("test", &started, 0, 2).unwrap(), id);
        let (_, identity) = app.course_identity_with_stored(id).unwrap();
        assert_ne!(short_hash, identity.course_hash);
        let mut course = active_course(id, &started, 2);
        course.entry_results[0].finished = first;
        course.entry_results[1].finished = second;
        app.play.active_course = Some(course);

        // Reimporting the same source and key keeps the library ID.
        assert_eq!(app.boot.library_db.upsert_course("test", &short, 0, 3).unwrap(), id);
        app.prepare_terminal_course_finish(chart_id, &last);
        app.advance_course_after_finish(last);
        app.finish_course_after_intermediate_result();
        assert!(originals.iter().all(|path| path.is_file()), "deleted shorter course recordings");
        assert_eq!(app.result.finished_course_hash.as_ref(), Some(&identity.course_hash));
        let result = app.result.finished_course.as_ref().unwrap();
        let score = result.course_score_id.unwrap();
        assert_eq!(result.saved_replay_slots, [true; 4]);
        assert_eq!(app.boot.score_db.list_course_score_charts(score).unwrap().len(), 3);
        assert_eq!(app.boot.score_db.list_course_replays(score).unwrap().len(), 3);
        assert!(app.save_finished_course_replay_slot(0));
        let slot = app
            .boot
            .score_db
            .course_replay_slot(&short_hash, old.ln_policy, old.rule_mode, 0)
            .unwrap()
            .unwrap();
        assert_eq!(slot.course_score_id, imported);
        for file in originals {
            assert_eq!(std::fs::read(file).unwrap(), b"original replay");
        }
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn md5_course_cannot_save_under_the_replacement_charts_hash() {
    use crate::app::tests::{course_sources::course_definition, course_transitions::active_course};
    use crate::config::profile_config::ReplaySlotRule;
    use crate::storage::common::hash_to_hex;

    with_result_app(|mut app, chart_id, path| {
        let chart = app.boot.library_db.verified_chart_source(chart_id).unwrap().chart;
        let mut definition = course_definition(chart_id, chart.sha256);
        for entry in &mut definition.entries {
            entry.sha256 = None;
            entry.md5 = Some(hash_to_hex(&chart.md5));
        }
        let id = app.boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
        let (_, identity) = app.course_identity_with_stored(id).unwrap();
        let mut saved = None;
        for stale in [false, true] {
            enter_result(&mut app, chart_id);
            app.boot.profile_config.replay.auto_save = true;
            app.boot.profile_config.replay.slot_rules = [ReplaySlotRule::Always; 4];
            let [first, last] = [100, 200].map(|at| {
                finish_with_replay_config(
                    &mut app,
                    path,
                    if stale { at + 300 } else { at },
                    FinishResultMode::CourseStage,
                    Default::default(),
                )
            });
            let mut course = active_course(id, &definition, 1);
            course.ir_charts =
                resolve_course_chart_sources(&app.boot.library_db, &mut course.definition, None)
                    .unwrap();
            if stale {
                // A reused ID resolved to this chart, but the course requested a different one.
                course.definition.entries[1].md5 = Some("ff".repeat(16));
            }
            let policy = course.ln_policy;
            let rule = course.rule_mode;
            course.entry_results[0].finished = first;
            app.play.active_course = Some(course);
            app.smoke.left_overlay_toast = None;
            app.prepare_terminal_course_finish(chart_id, &last);
            app.advance_course_after_finish(last);
            assert!(app.smoke.left_overlay_toast.is_none());
            app.finish_course_after_intermediate_result();
            let text = Localizer::new(app.boot.profile_config.ui.locale());
            assert_eq!(
                app.smoke.left_overlay_toast.take().map(|toast| toast.message),
                stale.then(|| text.text("toast-result-course-score-save-failed"))
            );
            let result = app.result.finished_course.as_ref().unwrap();
            if stale {
                assert!(result.course_score_id.is_none());
                assert!(app.result.finished_course_hash.is_none());
                assert_eq!(result.saved_replay_slots, [false; 4]);
                assert!(!app.save_finished_course_replay_slot(0));
            } else {
                saved = Some(result.course_score_id.unwrap());
                assert_eq!(result.saved_replay_slots, [true; 4]);
            }
            let slot = app
                .boot
                .score_db
                .course_replay_slot(&identity.course_hash, policy, rule, 0)
                .unwrap()
                .unwrap();
            assert_eq!(Some(slot.course_score_id), saved);
            app.result.finished_course = None;
        }
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn course_result_reports_an_automatic_replay_failure_only_on_the_final_screen() {
    use crate::app::tests::{course_sources::course_definition, course_transitions::active_course};
    use crate::config::profile_config::ReplaySlotRule;
    use bmz_gameplay::session::AssistLevel;

    with_result_app(|mut app, chart_id, path| {
        let text = Localizer::new(app.boot.profile_config.ui.locale());
        let message = text.text("toast-result-replay-save-failed");
        for (i, case) in [
            "intact",
            "disabled",
            "rule skipped",
            "missing file",
            "missing history",
            "write failure",
            "write failure before assist",
            "course insert failure",
        ]
        .into_iter()
        .enumerate()
        {
            enter_result(&mut app, chart_id);
            app.boot.profile_config.replay.auto_save = case != "disabled";
            let rule = if case == "rule skipped" {
                ReplaySlotRule::ScoreUpdate
            } else {
                ReplaySlotRule::Always
            };
            app.boot.profile_config.replay.slot_rules = [rule; 4];
            let base = (i as i64 + 1) * 100;
            let dir = app.boot.profile_paths.replay_dir.clone();
            let mixed = case == "write failure before assist";
            let blocked = dir.join("not-a-directory");
            if case.starts_with("write failure") {
                std::fs::write(&blocked, b"blocked").unwrap();
            }
            if mixed {
                app.boot.profile_paths.replay_dir = blocked.clone();
            }
            let first = finish_with_replay_config(
                &mut app,
                path,
                base,
                FinishResultMode::CourseStage,
                AssistLevel::None,
            );
            app.boot.profile_paths.replay_dir =
                if case == "write failure" { blocked } else { dir.clone() };
            let last = finish_with_replay_config(
                &mut app,
                path,
                base + 1,
                FinishResultMode::CourseStage,
                if mixed { AssistLevel::LightAssist } else { AssistLevel::None },
            );
            app.boot.profile_paths.replay_dir = dir;
            assert_eq!(first.stored.replay_save_failed, mixed);
            assert_eq!(last.stored.replay_save_failed, case == "write failure");
            if case == "missing file" {
                std::fs::remove_file(
                    app.boot.profile_paths.root_dir.join(&first.stored.replay_path),
                )
                .unwrap();
            } else if case == "missing history" {
                app.boot
                    .score_db
                    .conn()
                    .execute(
                        "UPDATE score_history SET replay_path='' WHERE id=?1",
                        [first.stored.score_history_id],
                    )
                    .unwrap();
            }
            let definition = course_definition(chart_id, first.result.chart_sha256);
            let course_id = app.boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
            let mut course = active_course(course_id, &definition, 1);
            course.entry_results[0].finished = first;
            app.play.active_course = Some(course);
            app.smoke.left_overlay_toast = None;
            app.notify_replay_save_failure(last.stored.replay_save_failed);
            let insert_failed = case == "course insert failure";
            if insert_failed {
                app.boot
                    .score_db
                    .conn()
                    .execute_batch(
                        "CREATE TEMP TRIGGER block_course BEFORE INSERT ON course_scores
                         BEGIN SELECT RAISE(ABORT, 'course insert failed'); END;",
                    )
                    .unwrap();
            }
            app.prepare_terminal_course_finish(chart_id, &last);
            assert!(app.result.prepared_course_finish.is_some());
            app.advance_course_after_finish(last);
            assert!(app.is_course_intermediate_result());
            assert!(app.smoke.left_overlay_toast.is_none(), "{case}");
            app.finish_course_after_intermediate_result();
            let result = app.result.finished_course.as_ref().unwrap();
            assert_eq!(result.course_score_id.is_none(), insert_failed, "{case}");
            assert_eq!(result.saved_replay_slots, [case == "intact"; 4], "{case}");
            let toast = app.smoke.left_overlay_toast.take().map(|t| t.message);
            let expected = if insert_failed {
                Some(text.text("toast-result-course-score-save-failed"))
            } else if case.starts_with("missing") || case.starts_with("write failure") {
                Some(message.clone())
            } else {
                None
            };
            assert_eq!(toast, expected, "{case}");
            app.result.finished_course = None;
            assert!(app.result.prepared_course_finish.is_none());
        }
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn course_replay_manual_save_after_the_last_stage_uses_the_same_history_file() {
    use crate::app::tests::{course_sources::course_definition, course_transitions::active_course};

    with_result_app(|mut app, chart_id, path| {
        enter_result(&mut app, chart_id);
        let first = finish_replay_fixture(&mut app, path, 100, FinishResultMode::CourseStage);
        let last = finish_replay_fixture(&mut app, path, 200, FinishResultMode::CourseStage);
        let first_id = first.stored.score_history_id;
        let last_id = last.stored.score_history_id;
        let definition = course_definition(chart_id, first.result.chart_sha256);
        let course_id = app.boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
        let mut course = active_course(course_id, &definition, 1);
        course.entry_results[0].finished = first;
        app.play.active_course = Some(course);
        app.prepare_terminal_course_finish(chart_id, &last);
        assert!(app.result.prepared_course_finish.is_some());
        app.advance_course_after_finish(last);
        assert!(app.is_course_intermediate_result());
        assert!(app.boot.score_db.replay_path_for_history(last_id).unwrap().is_none());
        app.execute_result_skin_event(19, 0);
        let last_path = app.boot.score_db.replay_path_for_history(last_id).unwrap().unwrap();
        app.finish_course_after_intermediate_result();
        let course = app.result.finished_course.as_ref().unwrap();
        let id = course.course_score_id.unwrap();
        assert_eq!(course.saved_replay_slots, [false; 4]);
        assert!(app.boot.score_db.replay_path_for_history(first_id).unwrap().is_none());
        let AppSceneSnapshot::Result(snapshot) = app.scene_snapshot() else { panic!() };
        assert!(!snapshot.replay_saved);
        app.execute_result_skin_event(316, 0);
        let AppSceneSnapshot::Result(snapshot) = app.scene_snapshot() else { panic!() };
        assert!(snapshot.replay_saved);
        assert_eq!(snapshot.saved_replay_slots, [false, true, false, false]);
        let files = app.boot.score_db.list_course_replays(id).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[1].replay_path, last_path);
        assert_ne!(files[0].replay_path, last_path);
        assert_eq!(app.boot.score_db.recent_history(10, 0).unwrap().len(), 2);
        assert_eq!(std::fs::read_dir(&app.boot.profile_paths.replay_dir).unwrap().count(), 2);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn partial_md5_course_replay_keeps_the_ranking_target_on_retry() {
    use crate::app::tests::{course_sources::course_definition, course_transitions::active_course};
    use crate::config::profile_config::ReplaySlotRule;
    use crate::storage::common::hash_to_hex;

    with_result_app(|mut app, chart_id, path| {
        enter_result(&mut app, chart_id);
        let db = &mut app.boot.library_db;
        let first = db.verified_chart_source(chart_id).unwrap().chart;
        let missing = path.with_file_name("later.bms");
        std::fs::write(&missing, "#TITLE Later\n#BPM 140\n#00012:01\n").unwrap();
        let later_id = crate::storage::import::import_chart_file(db, &missing, None, None, 1)
            .unwrap()
            .chart_id;
        let later = db.verified_chart_source(later_id).unwrap().chart;
        let mut definition = course_definition(chart_id, first.sha256);
        for (entry, chart) in definition.entries.iter_mut().zip([first, later]) {
            entry.chart_id = Some(chart.chart_id);
            entry.sha256 = None;
            entry.md5 = Some(hash_to_hex(&chart.md5));
        }
        let id = db.upsert_course("test", &definition, 0, 1).unwrap();
        let (_, identity) = app.course_identity_with_stored(id).unwrap();
        app.boot.profile_config.replay.auto_save = true;
        app.boot.profile_config.replay.slot_rules = [ReplaySlotRule::Always; 4];
        let mut course = active_course(id, &definition, 1);
        course.ir_charts =
            resolve_course_chart_sources(&app.boot.library_db, &mut course.definition, None)
                .unwrap();
        course.entry_results[0].finished = finish_with_replay_config(
            &mut app,
            path,
            100,
            FinishResultMode::CourseStage,
            Default::default(),
        );
        let mut played = course.entry_results.clone();
        played[0].finished.replay_playback = true;
        app.play.active_course = Some(course);
        app.finish_active_course();
        let result = app.result.finished_course.as_ref().unwrap();
        assert!(result.course_failed);
        let score = result.course_score_id.unwrap();
        assert!(app.boot.score_db.course_replay_attempt_is_complete(score).unwrap());
        // The replay ended after stage one. Its original course still has two
        // entries and the second file is not required for playback or retry.
        std::fs::remove_file(missing).unwrap();
        app.start_course_replay(id, score);
        for attempt in 0..2 {
            if attempt == 1 {
                app.retry_course_with_mode(ResultRetryMode::SameArrange);
            }
            let course = app.play.active_course.as_mut().unwrap();
            assert_eq!(course.replay_stage_limit, Some(1));
            assert!(course.ir_charts[1].source.is_none());
            course.entry_results = played.clone();
            app.finish_active_course();
            let result = app.result.finished_course.as_ref().unwrap();
            assert!(result.course_score_id.is_none());
            let target = app.course_result_ir_target(result).expect("replay ranking target");
            assert_eq!(target.course_hash, identity.course_hash);
            assert_eq!(target.rian_course_hash_v1, identity.rian_course_hash_v1);
        }
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn course_replay_retries_restart_at_stage_one_and_keep_the_recorded_limit() {
    use crate::app::tests::{course_sources::course_definition, course_transitions::active_course};
    use crate::storage::replay::ReplayFile;

    with_result_app(|mut app, chart_id, _| {
        let sha = app.boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
        let definition = course_definition(chart_id, sha);
        let course_id = app.boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
        for (limit, mode) in
            [(1, ResultRetryMode::DifferentArrange), (2, ResultRetryMode::SameArrange)]
        {
            let mut course = active_course(course_id, &definition, limit);
            course.ir_charts = resolve_course_chart_sources(
                &app.boot.library_db,
                &mut course.definition,
                Some(limit),
            )
            .unwrap();
            course.replay_stage_limit = Some(limit);
            course.auto_advance_intermediate_results = true;
            for (i, entry) in course.entry_results.iter_mut().enumerate() {
                entry.finished.replay_playback = true;
                let file = ReplayFile::new(
                    sha,
                    1,
                    None,
                    ArrangeOption::Random,
                    Some(101 + i as i64),
                    None,
                    vec![],
                );
                crate::screens::play_start::apply_replay(&mut course.entry_start_options[i], &file)
                    .unwrap();
            }
            app.play.active_course = Some(course);
            app.finish_active_course();
            assert!(app.result.finished_course.as_ref().unwrap().course_score_id.is_none());
            app.retry_course_with_mode(mode);
            assert_eq!(app.view_state(), AppViewState::Decide);
            assert!(app.result.finished_course.is_none());
            assert!(app.result.finished_play.is_none());
            let course = app.play.active_course.as_mut().unwrap();
            assert_eq!(course.current_index, 0);
            assert!(course.entry_results.is_empty());
            assert_eq!(course.replay_stage_limit, Some(limit));
            assert!(course.auto_advance_intermediate_results);
            for i in 0..limit {
                course.current_index = i;
                let (_, _, options) = course.next_stage_start().unwrap();
                assert!(options.replay_player.is_some());
                assert_eq!(options.arrange_seed, Some(101 + i as i64));
                assert!(options.initial_gauge_values.is_none());
                assert!(options.initial_course_combo.is_none());
            }
            course.current_index = limit;
            assert!(course.next_stage_start().is_none());
            app.abort_pending_play_start();
        }
        assert!(app.boot.score_db.recent_history(10, 0).unwrap().is_empty());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn result_rule_controls_cycle_only_comparisons_and_preserve_replay_digits() {
    use crate::screens::play_finish::ComparisonResult;
    use crate::screens::result_model::ResultLaneDetails;
    use bmz_gameplay::rule::RuleMode;
    with_result_app(|mut app, chart_id, path| {
        enter_result(&mut app, chart_id);
        app.execute_result_skin_event(345, 1);
        assert_eq!(app.result.finished_play.as_ref().unwrap().display_index, 0);
        assert!(app.result.result_rule_switched_at.is_none());
        let key4 = PhysicalControl::KeyboardKey("D".into());
        assert!(app.result_input_ready());
        for (lane, control) in [
            (Lane::Key2, PhysicalControl::KeyboardKey("S".into())),
            (Lane::Key4, key4.clone()),
            (Lane::Key2, PhysicalControl::GamepadButton("Button2".into())),
            (Lane::Key4, PhysicalControl::GamepadButton("Button4".into())),
        ] {
            let input = app.test_input(&control, true, false);
            assert_eq!(input.scene().ui_lane(), Some(lane), "{control:?}");
            if input.is_keyboard() {
                app.route_finished_play_keyboard(&input, false);
            } else {
                app.route_gamepad_button(&input);
            }
            assert!(app.result.result_exit.is_none(), "single: {control:?}");
            assert!(app.result.result_rule_switched_at.is_none());
            app.handle_course_intermediate_control(&input);
            assert!(app.result.result_exit.is_none(), "between stages: {control:?}");
            app.handle_course_result_control(&input);
            assert!(app.result.result_exit.is_none(), "course: {control:?}");
        }

        let play = app.result.finished_play.as_mut().unwrap();
        play.rule_mode = RuleMode::Beatoraja;
        let chart = bmz_chart::import::import_chart(path, Some(1), false).unwrap().chart;
        let lanes = ResultLaneDetails::new(
            &chart,
            &play.result,
            &play.applied_arrange,
            &[false; bmz_core::lane::LANE_COUNT],
        );
        let mut summary = play.summary.clone();
        summary.ex_score = 17;
        summary.skin_attempt.display_rule_index =
            Some(crate::skin_extension::rule_mode_index(RuleMode::Dx));
        play.comparisons.push(ComparisonResult {
            rule: RuleMode::Dx,
            summary,
            lanes,
            interrupted: false,
        });
        assert!(app.build_overlay_snapshot(None).system_message.is_empty());
        let primary_lua = app.result_lua_runtime_state(ResultSkinSlot::Normal, false, None);
        assert_eq!(primary_lua.text_values[&1987], "beatoraja");
        app.show_left_overlay_toast("REPLAY 4");
        let f7 = PhysicalControl::KeyboardKey("F7".into());
        assert!(app.handle_result_control(&app.test_input(&f7, true, false)));
        assert_eq!(app.current_result_summary().unwrap().ex_score, 17);
        let message = app.build_overlay_snapshot(None).system_message;
        assert!(message.starts_with("DX · "));
        assert!(message.ends_with(" | REPLAY 4"));
        app.smoke.left_overlay_toast = None;
        assert!(app.build_overlay_snapshot(None).system_message.starts_with("DX · "));
        let lua = app.result_lua_runtime_state(ResultSkinSlot::Normal, false, None);
        assert_eq!(lua.number_values[&1987], 2);
        assert_eq!(lua.event_index_values[&1987], 2);
        assert_eq!(lua.text_values[&1987], "DX");
        for option in 1988..=1990 {
            assert_eq!(lua.option_values[&option], option == 1990);
            assert_eq!(lua.option_values[&-option], option != 1990);
        }
        assert_eq!(lua.text_values[&bmz_render::skin::STRING_PRIMARY_SCORING_RULE], "beatoraja");
        assert_eq!(lua.text_values[&bmz_render::skin::STRING_DISPLAY_SCORING_RULE], "DX");
        assert_eq!(
            lua.text_values[&bmz_render::skin::STRING_CONFIGURED_PRIMARY_SCORING_RULE],
            "beatoraja"
        );
        assert!(
            lua.text_values[&bmz_render::skin::STRING_SCORING_RULE].starts_with("Secondary: DX / ")
        );
        assert_eq!(
            lua.text_values[&bmz_render::skin::STRING_PRIMARY_SCORING_DETAILS],
            "beatoraja → beatoraja"
        );
        assert!(!app.current_result_score_save_enabled());
        for digit in [KeyCode::Digit4, KeyCode::Numpad4] {
            let control = physical_key_to_control(PhysicalKey::Code(digit)).unwrap();
            let input = app.test_input(&control, true, false);
            assert!(!app.handle_result_control(&input));
            assert_eq!(digit_to_replay_slot(input.scene()), Some(3));
        }
        for (pressed, repeat) in [(true, true), (false, false)] {
            assert!(app.handle_result_control(&app.test_input(&key4, pressed, repeat)));
            assert_eq!(app.result.finished_play.as_ref().unwrap().display_index, 1);
        }
        // Expire the notice while this Result is still active.
        app.result.result_scene_started_at = Instant::now() - Duration::from_secs(10);
        app.result.result_rule_switched_at = Some(Instant::now() - LEFT_OVERLAY_TOAST_DURATION);
        assert!(app.build_overlay_snapshot(None).system_message.is_empty());
        assert_eq!(app.current_result_summary().unwrap().ex_score, 17);
        let pad4 = PhysicalControl::GamepadButton("Button4".into());
        assert!(app.handle_result_control(&app.test_input(&pad4, true, false)));
        assert_eq!(app.result.finished_play.as_ref().unwrap().display_index, 0);
        assert!(app.build_overlay_snapshot(None).system_message.starts_with("beatoraja · "));
        assert!(app.handle_result_control(&app.test_input(&key4, true, false)));
        let graph_type = app.result.result_gauge_graph_type;
        let pad6 = PhysicalControl::GamepadButton("Button6".into());
        assert!(app.handle_result_control(&app.test_input(&pad6, true, false)));
        assert_ne!(app.result.result_gauge_graph_type, graph_type);
        let changed = app.result_lua_runtime_state(ResultSkinSlot::Normal, false, None);
        assert_ne!(
            changed.text_values[&bmz_render::skin::STRING_SCORING_RULE],
            lua.text_values[&bmz_render::skin::STRING_SCORING_RULE]
        );
        assert_eq!(app.result.finished_play.as_ref().unwrap().display_index, 1);
        assert!(app.result.result_exit.is_none());
        use crate::config::key_config::{KeyBindingSlot, KeyBindingTarget, apply_play_binding};
        use crate::config::profile_config::LaneConfig;
        for (lane, key) in [(LaneConfig::Key4, "4"), (LaneConfig::Key6, "2")] {
            apply_play_binding(
                &mut app.boot.profile_config.input,
                KeyMode::K7,
                KeyBindingTarget::Key { lane, slot: KeyBindingSlot::KeyboardPrimary },
                key,
            )
            .unwrap();
        }
        app.test_apply_input_config();
        let four = app.test_input(&PhysicalControl::KeyboardKey("4".into()), true, false);
        assert_eq!(four.scene().ui_lane(), Some(Lane::Key4));
        assert!(!app.handle_result_control(&four));
        assert_eq!(digit_to_replay_slot(four.scene()), Some(3));
        let two = app.test_input(&PhysicalControl::KeyboardKey("2".into()), true, false);
        assert_eq!(two.scene().ui_lane(), Some(Lane::Key6));
        let graph = app.result.result_gauge_graph_type;
        assert!(app.handle_result_control(&two));
        assert_ne!(app.result.result_gauge_graph_type, graph);

        // With two comparisons the direction of a skin click is observable.
        let play = app.result.finished_play.as_mut().unwrap();
        let mut other = play.comparisons[0].clone();
        other.rule = RuleMode::Lr2Oraja;
        other.summary.ex_score = 23;
        play.comparisons.push(other);
        play.display_index = 0;
        let primary = play.summary.ex_score;
        crate::skin_loader::set_decoded_skin_context(
            &mut app.renderer,
            SkinKind::Result,
            default_skin_manifest(),
            serde_json::from_value(serde_json::json!({
                "type":7, "input":1000, "fadeout":3000, "w":100, "h":100,
                "destination":[{"id":"rules","act":"scoring_rule","click":0,
                    "dst":[{"x":0,"y":0,"w":100,"h":100}]}]
            }))
            .unwrap(),
            None,
            vec![],
            false,
        );
        app.result.result_scene_started_at = Instant::now();
        app.execute_result_skin_event(345, -1);
        assert_eq!(app.result.finished_play.as_ref().unwrap().display_index, 0);
        app.result.result_scene_started_at = Instant::now() - Duration::from_secs(2);
        app.handle_result_skin_click(MouseButton::Right, 0.5, 0.5);
        assert_eq!(app.current_result_summary().unwrap().ex_score, 23);
        app.handle_result_skin_click(MouseButton::Left, 0.5, 0.5);
        assert_eq!(app.current_result_summary().unwrap().ex_score, primary);
        app.execute_result_skin_event(345, 0);
        assert_eq!(app.current_result_summary().unwrap().ex_score, 17);
        assert_eq!(app.result.result_gauge_graph_type, graph_type);
        assert_eq!(app.result.finished_play.as_ref().unwrap().summary.ex_score, primary);
        app.begin_result_exit(ResultExitAction::Leave);
        app.execute_result_skin_event(345, -1);
        assert_eq!(app.result.finished_play.as_ref().unwrap().display_index, 1);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn result_gauge_graph_key_cycles_recorded_gauges_of_stage_and_course_results() {
    use bmz_core::clear::GaugeType;

    with_result_app(|mut app, _, _| {
        let summary = |kinds: &[GaugeType]| {
            let mut summary = debug_boot_finished_play_session().summary;
            Arc::make_mut(&mut summary.graph).gauge_points = kinds
                .iter()
                .map(|&kind| bmz_render::snapshot::ResultGaugeGraphPoint {
                    gauge_type: kind as i32,
                    ..Default::default()
                })
                .collect();
            summary
        };
        let pad6 = PhysicalControl::GamepadButton("Button6".into());
        app.result.result_scene_started_at = Instant::now() - Duration::from_secs(10);
        // The between-stage result of a grade.
        let mut play = debug_boot_finished_play_session();
        play.summary = summary(&[GaugeType::Normal, GaugeType::Hard, GaugeType::Hazard]);
        app.result.finished_play = Some(play);
        app.result.result_gauge_graph_type = GaugeType::Hazard as i32;
        assert!(app.handle_result_control(&app.test_input(&pad6, true, false)));
        assert_eq!(app.result.result_gauge_graph_type, GaugeType::Normal as i32);

        // The total result shows the course graph, not the last stage's.
        app.result.finished_course_skin_summary =
            Some(Box::new(summary(&[GaugeType::Easy, GaugeType::Normal])));
        assert!(app.handle_course_result_control(&app.test_input(&pad6, true, false)));
        assert_eq!(app.result.result_gauge_graph_type, GaugeType::Easy as i32);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn result_rule_settings_keep_same_song_retry_media() {
    with_result_app(|mut app, chart_id, _| {
        app.play.play_media_cache = Some(PlayMediaCache {
            chart_id,
            prepared_chart: None,
            chart_normalization_gain: 0.75,
            bga_frames: Default::default(),
            bga_animations: Default::default(),
            bga_assets: Vec::new(),
            video_bga_decoders: Default::default(),
        });
        for primary_change in [false, true] {
            let before = ProfileSettingsSnapshot::capture(&app.boot.profile_config);
            let generation = app.play.play_preload_generation;
            if primary_change {
                app.boot.profile_config.play.rule_mode = RuleMode::Dx;
            } else {
                app.boot.profile_config.play.additional_rules.push(RuleMode::Dx);
            }
            app.apply_profile_settings_changes(&before, None);
            assert_ne!(app.play.play_preload_generation, generation);
            assert_eq!(app.play.play_media_cache.as_ref().unwrap().chart_normalization_gain, 0.75);
        }
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn result_retry_uses_holds_at_exit_after_taps_skips_and_physical_resets() {
    with_result_app(|app, chart_id, _| check_retry_holds(app, chart_id));
}

fn check_retry_holds(mut app: Box<WinitApp>, chart_id: i64) {
    for control in [
        PhysicalControl::KeyboardKey("C".into()),
        PhysicalControl::KeyboardKey("V".into()),
        PhysicalControl::GamepadButton("Button5".into()),
        PhysicalControl::GamepadButton("Button7".into()),
    ] {
        enter_result(&mut app, chart_id);
        control_event(&mut app, control.clone(), true);
        assert!({
            let input = app.test_input(&control, true, false);
            app.handle_result_control(&input)
        });
        assert_eq!(app.result.result_exit.as_ref().unwrap().action, ResultExitAction::HeldLanes);
        app.advance_result_exit();
        assert!(app.result.finished_play.is_some(), "press must wait for the fadeout");
        assert!(app.play.pending_play_start.is_none());
        control_event(&mut app, control.clone(), false);
        app.result.result_exit.as_mut().unwrap().started_at =
            Instant::now() - Duration::from_secs(60);
        app.advance_result_exit();
        assert!(app.result.finished_play.is_none(), "tap leaves without retry");
        assert!(app.play.pending_play_start.is_none());

        enter_result(&mut app, chart_id);
        app.apply_result_action(ResultAction::Leave, false);
        control_event(&mut app, control.clone(), true);
        assert!({
            let input = app.test_input(&control, true, false);
            app.request_result_exit_skip_for_control(&input)
        });
        let exit = app.result.result_exit.as_mut().unwrap();
        assert!(exit.skip_requested, "Key5/7 must skip like Key1/3");
        exit.started_at = Instant::now() - Duration::from_secs(60);
        app.advance_result_exit();
        assert!(app.result.result_exit.as_ref().unwrap().skip_final_frame_held);
        control_event(&mut app, control.clone(), false);
        app.advance_result_exit();
        assert!(app.result.finished_play.is_none(), "release on the final frame cancels retry");
        assert!(app.play.pending_play_start.is_none());
    }

    for held in [vec!["C"], vec!["V"], vec!["C", "V"]] {
        enter_result(&mut app, chart_id);
        app.apply_result_action(ResultAction::Leave, false);
        for name in &held {
            control_event(&mut app, PhysicalControl::KeyboardKey((*name).into()), true);
        }
        app.sync_result_lane_holds_from_pressed_controls();
        let mode =
            result_action_for_held_lanes(app.result.result_key5_held, app.result.result_key7_held)
                .unwrap();
        assert_eq!(
            mode,
            if held.contains(&"V") {
                ResultRetryMode::SameArrange
            } else {
                ResultRetryMode::DifferentArrange
            },
        );
        let retry_options = match mode {
            ResultRetryMode::SameArrange => app.result_retry_same_arrange_options(),
            ResultRetryMode::DifferentArrange => app.result_retry_different_arrange_options(),
        };
        if mode == ResultRetryMode::SameArrange {
            assert_eq!(retry_options.arrange_seed, Some(42));
            assert_eq!(retry_options.h_random_threshold_ms, None);
        } else {
            assert_eq!(
                retry_options.h_random_threshold_ms,
                Some(crate::screens::play_session::DEFAULT_H_RANDOM_THRESHOLD_MS)
            );
        }
        let preload_generation = app.play.play_preload_generation;
        app.result.result_exit.as_mut().unwrap().started_at =
            Instant::now() - Duration::from_secs(60);
        app.advance_result_exit();
        assert!(app.result.finished_play.is_none());
        // The isolated app has no audio output. Verify that retry launches a
        // new preload even if an immediately completed worker then fails to open audio.
        assert!(
            app.play.play_preload_generation > preload_generation,
            "{held:?} must retry rather than return directly to Select",
        );
        for name in held {
            control_event(&mut app, PhysicalControl::KeyboardKey(name.into()), false);
        }
    }

    enter_result(&mut app, chart_id);
    control_event(&mut app, PhysicalControl::KeyboardKey("C".into()), true);
    control_event(&mut app, PhysicalControl::GamepadButton("Button5".into()), true);
    control_event(&mut app, PhysicalControl::KeyboardKey("C".into()), false);
    app.sync_result_lane_holds_from_pressed_controls();
    assert!(app.result.result_key5_held, "another physical binding still holds Key5");
    // A backend resync/focus loss does not dispatch ordinary result release events.
    app.input.handle_focus_lost();
    app.begin_result_exit(ResultExitAction::Leave);
    app.result.result_exit.as_mut().unwrap().started_at = Instant::now() - Duration::from_secs(60);
    app.advance_result_exit();
    assert!(app.result.finished_play.is_none(), "stale hold must not retry after focus loss");
    assert!(app.play.pending_play_start.is_none());
}
