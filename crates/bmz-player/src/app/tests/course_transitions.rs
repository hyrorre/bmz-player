use super::*;
use bmz_core::course::{
    CourseClassConstraint, CourseConstraints, CourseDefinition, CourseEntry, CourseKind,
    CourseTrophy,
};
#[cfg(target_os = "windows")]
use winit::platform::windows::EventLoopBuilderExtWindows;
#[cfg(target_os = "linux")]
use winit::platform::x11::EventLoopBuilderExtX11;

pub(super) fn active_course(
    course_id: i64,
    definition: &CourseDefinition,
    completed: usize,
) -> ActiveCourseSession {
    let entry_results = (0..completed)
        .map(|index| {
            let mut finished = debug_boot_finished_play_session();
            if let Some(hash) = &definition.entries[index].sha256 {
                finished.result.chart_sha256 = crate::storage::common::hex_to_hash(hash).unwrap();
            }
            finished.result.clear_type = ClearType::Max;
            finished.result.total_notes = 1;
            finished.result.score = Default::default();
            finished.result.score.judges.fast_pgreat = 1;
            finished.result.score.past_notes = 1;
            finished.result.score.combo = 1;
            finished.result.score.max_combo = 1;
            finished.summary.total_notes = 1;
            finished.summary.ex_score = 2;
            finished.summary.clear_type = ClearType::Max;
            finished.applied_arrange.seed = Some(42 + index as i64);
            CourseEntryResult { chart_id: definition.entries[index].chart_id.unwrap(), finished }
        })
        .collect();
    ActiveCourseSession {
        folder_ir_disabled: false,
        ir_charts: Vec::new(),
        course_source: "test".into(),
        course_id,
        definition: definition.clone(),
        ln_policy_setting: crate::ln_policy::LnPolicySetting::ForceLn,
        ln_policy: crate::ln_policy::LnScorePolicy::ForceLn,
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        score_save_disabled: false,
        course_total_notes: definition.entries.len() as u32,
        course_ln_mode: None,
        current_index: completed,
        entry_results,
        entry_start_options: vec![PlayStartOptions::default(); definition.entries.len()],
        stage_charts: vec![Default::default(); definition.entries.len()],
        replay_stage_limit: None,
        auto_advance_intermediate_results: false,
    }
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn course_result_freq_matches_skin_screenshot_and_saved_score() {
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut boot, path, _) = super::boot_chart::registered_charts(&data);
    boot.app_config.input.gamepad_enabled = false;
    boot.app_config.screenshot.copy_to_clipboard = false;
    boot.profile_config.play.freq_semitones = 7;
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let sha256 = boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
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

    let dir = data.paths.data_dir.join("screenshots");
    for (title, kind, start_freq, mixed_replay, expected_freq, file_title) in [
        ("Regular", CourseKind::Course, 7, false, 7, "[1.50x] Regular"),
        ("Dan", CourseKind::Dan, 0, false, 0, "Dan"),
        ("Mixed replay", CourseKind::Course, 7, true, 0, "Mixed replay"),
    ] {
        let definition = CourseDefinition {
            key: title.into(),
            title: title.into(),
            kind,
            entries: vec![
                CourseEntry {
                    title_hint: "Original".into(),
                    md5: None,
                    sha256: Some(crate::storage::common::hash_to_hex(&sha256)),
                    chart_id: Some(chart_id),
                };
                2
            ],
            constraints: CourseConstraints {
                class: if kind == CourseKind::Dan {
                    CourseClassConstraint::Grade
                } else {
                    CourseClassConstraint::None
                },
                ..Default::default()
            },
            trophies: Vec::new(),
            release: false,
        };
        let course_id = app.boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
        app.try_start_course_with_arrange(course_id, Vec::new(), false).unwrap();
        app.clear_pending_play_start();
        let course = app.play.active_course.as_mut().unwrap();
        assert_eq!(course.definition.kind, kind);
        course.entry_results = active_course(course_id, &definition, 2).entry_results;
        course.current_index = course.entry_results.len();
        for (index, (entry, options)) in
            course.entry_results.iter_mut().zip(&course.entry_start_options).enumerate()
        {
            assert_eq!(options.freq_semitones, start_freq);
            entry.finished.replay_playback = mixed_replay;
            entry.finished.summary.max_bpm = 120.0;
            Arc::make_mut(&mut entry.finished.summary.graph).bpm_graph_segments.clear();
            // A mixed replay can apply a different recorded value on its first stage.
            entry.finished.applied_arrange.freq_semitones =
                if mixed_replay && index == 0 { 0 } else { options.freq_semitones };
        }
        app.finish_active_course();
        assert_eq!(app.view_state(), AppViewState::Result);
        app.ensure_skin_ready(SkinKind::Result);
        let score_id = app.result.finished_course.as_ref().unwrap().course_score_id;
        if mixed_replay {
            assert_eq!(score_id, None);
        } else {
            let saved =
                app.boot.score_db.course_score_entry_by_id(score_id.unwrap()).unwrap().unwrap();
            assert_eq!(saved.freq_semitones, Some(expected_freq));
        }
        let load = app.result_lua_runtime_state(ResultSkinSlot::Course, false, None);
        assert_eq!(load.freq_semitones, expected_freq);
        assert_eq!(load.text_values.get(&10).map(String::as_str), Some(file_title));
        assert_eq!(load.number_values.get(&90), Some(&if expected_freq == 7 { 180 } else { 120 }));
        // Two single-note stages, both PGREAT, give a course rate of 100.00%.
        assert_eq!((load.number_values[&102], load.number_values[&103]), (100, 0));

        app.request_manual_screenshot();
        app.render_current_scene(None);
        let Some(AppSceneSnapshot::Result(rendered)) = app.renderer.last_scene() else {
            panic!("expected course result");
        };
        assert_eq!(rendered.title, title);
        assert_eq!(rendered.course_result.stage_count, 2);
        assert_eq!(rendered.skin_input.freq_semitones, expected_freq);
        assert_eq!((rendered.ex_score, rendered.total_notes), (4, 2));
        assert_eq!(rendered.clear_type, ClearType::Max);
        let suffix = format!("_{file_title} MAX AAA.png");
        app.flush_pending_screenshots("course FREQ screenshot regression test");
        let paths: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.file_name().unwrap().to_string_lossy().ends_with(&suffix))
            .collect();
        let [png] = paths.as_slice() else {
            panic!("expected one screenshot ending in {suffix}: {paths:?}")
        };
        let png = image::open(png).unwrap();
        assert_eq!((png.width(), png.height()), (32, 32));
    }
}

/// CLEAR is left-only and FAILED is right-only, so a mixed outcome is audible in PCM.
fn result_sound_processor(
    app: &mut WinitApp,
    variant: usize,
) -> bmz_audio::command::CommandedAudioEngine {
    use crate::system_sound::SoundType::*;
    let sounds = match variant {
        0 => vec![ResultClear, ResultFail, CourseClear, CourseFail],
        1 => vec![ResultClear, ResultFail],
        _ => vec![
            ResultClear,
            ResultFail,
            CourseClear,
            CourseFail,
            ResultEnterClear,
            ResultEnterFail,
            ResultBgmClear,
            ResultBgmFail,
            CourseEnterClear,
            CourseEnterFail,
            CourseBgmClear,
            CourseBgmFail,
        ],
    };
    let mut engine = bmz_audio::engine::AudioEngine::new(48_000);
    let ids = sounds
        .into_iter()
        .enumerate()
        .map(|(index, sound)| {
            let id = bmz_core::ids::SoundId(index as u32 + 1);
            let failed = matches!(
                sound,
                ResultFail
                    | CourseFail
                    | ResultEnterFail
                    | ResultBgmFail
                    | CourseEnterFail
                    | CourseBgmFail
            );
            let frame = if failed { [0.0, 0.125] } else { [0.125, 0.0] };
            engine.insert_sample(
                id,
                bmz_audio::sample::DecodedSample {
                    channels: 2,
                    sample_rate: 48_000,
                    frames: frame.repeat(64),
                },
            );
            (sound, id)
        })
        .collect();
    let handle = bmz_audio::command::AudioEngineHandle::new(engine);
    let processor = handle.processor();
    app.audio.system_sound =
        Some(crate::system_sound_manager::SystemSoundManager::with_id_map(handle, ids));
    let mix = &mut app.boot.profile_config.audio_mix;
    mix.master_volume = 100;
    mix.system_bgm_volume = 100;
    mix.system_se_volume = 100;
    processor
}

fn assert_result_pcm(
    processor: &mut bmz_audio::command::CommandedAudioEngine,
    frame: u64,
    failed: bool,
    variant: usize,
) {
    let amplitude = if variant == 2 { 0.25 } else { 0.125 };
    let expected = if failed { [0.0, amplitude] } else { [amplitude, 0.0] };
    let mut pcm = [0.0; 2];
    assert!(processor.render_stereo(frame, &mut pcm));
    assert_eq!(pcm, expected, "only the course outcome's SE and optional course BGM may play");
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn course_retirement_and_retry_preserve_results_and_cancel_pending_launches() {
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut boot, path, copy) = super::boot_chart::registered_charts(&data);
    boot.app_config.input.gamepad_enabled = false;
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let sha256 = boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
    let definition = CourseDefinition {
        key: "retire-test".into(),
        title: "Retire test".into(),
        kind: CourseKind::Course,
        entries: vec![
            CourseEntry {
                title_hint: "Original".into(),
                md5: None,
                sha256: Some(crate::storage::common::hash_to_hex(&sha256)),
                chart_id: Some(chart_id),
            };
            3
        ],
        constraints: Default::default(),
        trophies: vec![CourseTrophy {
            name: "gold".into(),
            max_miss_rate: 100.0,
            min_score_rate: 0.0,
        }],
        release: false,
    };
    let course_id = boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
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
    let attempts = |app: &WinitApp| -> i64 {
        app.boot
            .score_db
            .conn()
            .query_row("SELECT COUNT(*) FROM course_scores", [], |row| row.get(0))
            .unwrap()
    };

    for mode in 0..3 {
        for completed in 0..3 {
            for gesture in 0..4 {
                let sound_variant = gesture % 3;
                let mut sound_processor = result_sound_processor(&mut app, sound_variant);
                app.integrations.last_scene_kind = Some(AppSceneKind::Play);
                app.clear_finished_course();
                app.result.finished_play = None;
                let mut course = active_course(course_id, &definition, completed);
                for entry in &mut course.entry_results {
                    entry.finished.result.autoplay = mode == 1;
                    entry.finished.replay_playback = mode == 2;
                }
                app.play.active_course = Some(course);
                let snapshot = RenderSnapshot::default();
                app.play.pending_play_start = Some(PendingPlayStart::from_snapshot(
                    chart_id,
                    PlayStartOptions::default(),
                    &snapshot,
                    &app.boot.profile_config,
                    bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
                    Default::default(),
                ));
                app.play.last_play_snapshot = Some(snapshot);
                app.play.play_option_input =
                    Some(play_option_input_for(&app.boot.profile_config.input, KeyMode::K7));
                let generation = app.play.play_preload_generation;
                app.play.pending_course_stage_launch = Some(PendingCourseStageLaunch {
                    course_id,
                    entry_index: completed,
                    chart_id,
                    options: PlayStartOptions::default(),
                    preload_generation: generation,
                    preload_error: None,
                });
                let (tx, rx) = mpsc::channel();
                app.play.pending_play_preload = Some(PendingPlayPreload {
                    #[cfg(windows)]
                    pad_deadline: None,
                    generation,
                    chart_id,
                    gamepad_slots: Default::default(),
                    input: Default::default(),
                    audio_progress: Arc::new(AtomicU32::new(0)),
                    prepared_chart: Arc::new(OnceLock::new()),
                    skin_chart_state: Default::default(),
                    cancelled: Arc::default(),
                    rx,
                });
                let before = attempts(&app);
                match gesture {
                    0 => assert!(app.stop_play_like_escape("test Escape")),
                    1 | 3 => {
                        let key = if gesture == 1 { "Q" } else { "R" };
                        {
                            let input = app.test_device_input(
                                W_KEYBOARD_DEVICE_ID,
                                &PhysicalControl::KeyboardKey(key.into()),
                                true,
                                false,
                            );
                            app.update_play_e1_control_state(&input)
                        };
                        {
                            let input = app.test_device_input(
                                W_KEYBOARD_DEVICE_ID,
                                &PhysicalControl::KeyboardKey("W".into()),
                                true,
                                false,
                            );
                            app.update_play_exit_control_state(&input)
                        };
                        app.play.play_exit_hold_started_at =
                            Some(Instant::now() - Duration::from_secs(60));
                        assert!(app.stop_play_if_exit_hold_elapsed());
                    }
                    _ => {
                        {
                            let input = app.test_device_input(
                                W_KEYBOARD_DEVICE_ID,
                                &PhysicalControl::KeyboardKey("W".into()),
                                true,
                                false,
                            );
                            app.update_play_exit_control_state(&input)
                        };
                        assert!({
                            let input = app.test_device_input(
                                W_KEYBOARD_DEVICE_ID,
                                &PhysicalControl::KeyboardKey("E".into()),
                                true,
                                false,
                            );
                            app.update_play_exit_control_state(&input)
                        });
                    }
                }
                let ending = app.play.play_ending.as_ref().unwrap();
                assert_eq!(
                    ending.completion,
                    if completed == 0 {
                        PlayEndingCompletion::Select
                    } else {
                        PlayEndingCompletion::RetiredCourse
                    }
                );
                assert!(ending.fadeout_started_at.is_some());
                assert!(app.stop_play_like_escape("repeated retire"));
                assert!(!{
                    let input =
                        app.test_input(&PhysicalControl::KeyboardKey("Q".into()), true, false);
                    app.handle_quick_retry_control(&input)
                });
                assert!(
                    tx.send(PlayPreloadResult {
                        generation,
                        chart_id,
                        result: Err("late worker error".into()),
                    })
                    .is_err()
                );
                app.poll_play_preload();
                app.finish_play_ending();
                let scene = app.current_scene_kind();
                app.ensure_skin_ready(if scene == AppSceneKind::Result {
                    SkinKind::Result
                } else {
                    SkinKind::Select
                });
                app.update_window_title_for_scene(scene);
                assert!(app.play.active_course.is_none());
                assert!(app.play.pending_play_start.is_none());
                assert!(app.play.pending_course_stage_launch.is_none());
                assert!(app.play.play_preload_generation > generation);
                if completed == 0 {
                    assert_eq!(app.view_state(), AppViewState::Select);
                    assert!(app.result.finished_course.is_none());
                } else {
                    assert_result_pcm(&mut sound_processor, 0, true, sound_variant);
                    assert_eq!(app.view_state(), AppViewState::Result);
                    let result = app.result.finished_course.as_ref().unwrap();
                    assert_eq!(result.played_entries, completed);
                    assert_eq!(result.total_ex_score, completed as u32 * 2);
                    assert_eq!(result.bp, 3 - completed as u32);
                    assert_eq!(result.final_clear_type, ClearType::Failed);
                    assert!(!result.course_clear);
                    assert!(result.trophy_results.iter().all(|trophy| !trophy.achieved));
                    assert_eq!(result.entry_arranges.len(), completed);
                }
                let expected = before + i64::from(completed > 0 && mode == 0);
                assert_eq!(attempts(&app), expected);
                app.finish_play_ending();
                app.poll_play_preload();
                assert_eq!(attempts(&app), expected, "retire saves at most one attempt");
            }
        }
    }

    lr2_dead_gauge_ends_the_course_after_the_stage_result(&mut app, course_id, &definition);

    let retained = app.result.finished_course.clone().unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_file(&copy).unwrap();
    for action in [
        ResultExitAction::RetryCourseSameArrange,
        ResultExitAction::HeldCourseLanes,
        ResultExitAction::Leave,
    ] {
        app.ensure_skin_ready(SkinKind::Result);
        app.input.track_control(&ControlInputEvent::keyboard_parts(
            PhysicalKey::Code(KeyCode::KeyC),
            ElementState::Pressed,
            false,
        ));
        app.result.result_exit = Some(ResultExit {
            started_at: Instant::now() - Duration::from_secs(60),
            action,
            skip_requested: false,
            skip_final_frame_held: false,
        });
        app.advance_result_exit();
        assert_eq!(app.view_state(), AppViewState::Result);
        assert_eq!(
            app.result.finished_course.as_ref().unwrap().total_ex_score,
            retained.total_ex_score
        );
        assert!(app.result.finished_play.is_some());
        assert!(app.result.result_exit.is_none());
        assert!(app.play.active_course.is_none());
        assert!(app.play.pending_decide.is_none());
        assert!(app.smoke.left_overlay_toast.is_some());
        assert!(!app.result.result_key5_held);
        app.input.track_control(&ControlInputEvent::keyboard_parts(
            PhysicalKey::Code(KeyCode::KeyC),
            ElementState::Released,
            false,
        ));
    }

    std::fs::write(&path, "#TITLE Original\n#BPM 120\n#00011:01\n").unwrap();
    for mode in [ResultRetryMode::SameArrange, ResultRetryMode::DifferentArrange] {
        app.install_finished_course(retained.clone(), None, None, None);
        app.retry_course_with_mode(mode);
        assert_eq!(app.view_state(), AppViewState::Decide);
        assert!(app.result.finished_course.is_none());
        let course = app.play.active_course.as_ref().unwrap();
        assert_eq!(course.current_index, 0);
        assert!(course.entry_results.is_empty());
        let options = &course.entry_start_options[0];
        if mode == ResultRetryMode::SameArrange {
            assert_eq!(options.arrange_seed, retained.entry_arranges[0].seed);
        }
        assert!(options.initial_gauge_values.is_none());
        assert!(options.initial_course_combo.is_none());
        app.abort_pending_play_start();
    }

    // The final course result can follow either Play directly or a stage Result.
    for previous in [AppSceneKind::Play, AppSceneKind::Result] {
        for completed in [1, 3] {
            for variant in 0..3 {
                app.clear_finished_course();
                app.result.finished_play = None;
                app.play.active_course = Some(active_course(course_id, &definition, completed));
                app.integrations.last_scene_kind = Some(previous);
                if previous == AppSceneKind::Result {
                    app.show_course_intermediate_result();
                    let (stage, option) = if completed == 1 {
                        (CourseStageMarker::Stage1, 280)
                    } else {
                        (CourseStageMarker::Final, 289)
                    };
                    let load = app.result_lua_runtime_state(ResultSkinSlot::Normal, false, None);
                    assert_eq!(load.option_values.get(&option), Some(&true));
                    let AppSceneSnapshot::Result(snapshot) = app.scene_snapshot() else {
                        panic!("expected individual course result");
                    };
                    assert_eq!(snapshot.course_stage, Some(stage));
                }
                let mut processor = result_sound_processor(&mut app, variant);
                app.finish_active_course();
                assert_eq!(app.result_course_stage_marker(), None);
                app.ensure_skin_ready(SkinKind::Result);
                app.update_window_title_for_scene(AppSceneKind::Result);
                assert_result_pcm(&mut processor, 0, completed < 3, variant);
                app.update_window_title_for_scene(AppSceneKind::Result);
                assert_result_pcm(&mut processor, 1, completed < 3, variant);
            }
        }
    }
}

/// Called from the retirement test: a process has only one event loop.
fn lr2_dead_gauge_ends_the_course_after_the_stage_result(
    app: &mut WinitApp,
    course_id: i64,
    definition: &CourseDefinition,
) {
    let retained = app.result.finished_course.clone();
    let retained_play = app.result.finished_play.clone();
    let chart_id = definition.entries[0].chart_id.unwrap();
    let mut finished = debug_boot_finished_play_session();
    finished.result.clear_type = ClearType::FullCombo;
    finished.lr2_course_hp_dead = true;
    app.clear_finished_course();
    app.result.finished_play = None;
    app.play.pending_course_stage_launch = None;
    app.play.active_course = Some(active_course(course_id, definition, 0));
    app.play.last_started_chart_id = Some(chart_id);

    // The course is settled at the last judgement, as for a Failed stage.
    app.prepare_terminal_course_finish(chart_id, &finished);
    assert!(app.result.prepared_course_finish.is_some());
    app.advance_course_after_finish(finished);

    assert!(app.is_course_intermediate_result());
    assert!(app.play.pending_course_stage_launch.is_none());
    assert_eq!(app.course_intermediate_exit_action(), ResultExitAction::FinishCourse);
    app.start_next_course_chart();
    assert!(app.play.pending_course_stage_launch.is_none());
    app.finish_course_after_intermediate_result();
    let result = app.result.finished_course.as_ref().unwrap();
    assert_eq!((result.played_entries, result.final_clear_type), (1, ClearType::Failed));

    app.clear_finished_course();
    app.result.finished_play = retained_play;
    app.result.finished_course = retained;
}
