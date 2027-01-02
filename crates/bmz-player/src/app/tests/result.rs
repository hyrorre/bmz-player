use super::*;

#[cfg(any(target_os = "windows", target_os = "linux"))]
#[path = "result_app.rs"]
mod result_app;

#[cfg(any(target_os = "windows", target_os = "linux"))]
#[path = "result_held_retry.rs"]
mod held_retry;

#[test]
fn result_video_export_does_not_switch_to_another_copy_of_the_chart() {
    use crate::ui::chart_tools::{VideoExportPanel, VideoExportTarget};

    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (boot, path, copy) = super::boot_chart::registered_charts(&data);
    let db = &boot.library_db;
    let id = db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let mut play = debug_boot_finished_play_session();
    play.chart_path = Some(crate::chart_source::ChartLocator::parse(&path).unwrap().to_path_buf());
    play.result.chart_sha256 = db.chart_sha256_by_chart_id(id).unwrap().unwrap();
    play.stored.pending_replay = Some(Arc::new(crate::storage::replay::ReplayFile::new(
        play.result.chart_sha256,
        play.stored.played_at,
        None,
        play.arrange,
        Some(7),
        None,
        vec![],
    )));
    std::fs::write(&path, "#TITLE Replaced\n#BPM 120\n#00012:01\n").unwrap();
    assert_eq!(
        db.verified_chart_source(id).unwrap().path.canonicalize().unwrap(),
        copy.canonicalize().unwrap()
    );

    let (tx, rx) = std::sync::mpsc::channel();
    let mut panel = VideoExportPanel::new(move || tx.send(()).unwrap());
    let target =
        VideoExportTarget::Result { play: &play, chart_id: Some(id), table: "", ready: true };
    panel.start(target, &boot.app_paths, &boot.profile_config, false).unwrap();
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let error = panel.poll(Localizer::new(crate::i18n::AppLocale::En)).unwrap();
    assert!(error.contains("original location"), "{error}");
}

#[test]
fn result_video_export_only_pauses_the_current_auto_exit_deadline() {
    let mut pause = ResultAutoExitPause::default();
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    assert_eq!(pause.elapsed(start, at(3), true).as_secs(), 3);
    assert_eq!(pause.elapsed(start, at(10), true).as_secs(), 3);
    assert_eq!(pause.elapsed(start, at(12), false).as_secs(), 3);
    assert_eq!(pause.elapsed(start, at(14), true).as_secs(), 5);
    assert_eq!(pause.elapsed(at(15), at(16), false).as_secs(), 1);
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates an isolated Winit event loop and hidden window; run alone"]
fn result_mouse_route_delivers_lua_buttons_and_preserves_left_only_controls() {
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
    let window = event_loop
        .create_window(
            Window::default_attributes()
                .with_visible(false)
                .with_inner_size(PhysicalSize::new(200, 200)),
        )
        .unwrap();
    app.window = Some(Arc::new(window));
    app.viewer_mode = false;
    app.viewer_waiting = false;
    app.result.finished_play = Some(debug_boot_finished_play_session());
    app.result.result_scene_started_at = Instant::now() - Duration::from_secs(2);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("result.lua");
    std::fs::write(
        &path,
        r#"
        local count,last=0,'none'
        return {type=7,w=100,h=100,input=0,
            image={
                {id='lua',src=0,x=0,y=0,w=1,h=1,click=0,
                    act=function(a,b) count=count+1; last=a..':'..b end},
                {id='builtin',src=0,x=0,y=0,w=1,h=1,act=-20000}},
            runtimeFlag={{id=20123,initial=false}},
            runtimeEvent={{id=-20000,toggleFlags={20123}}},
            slider={{id='scroll',src=0,x=0,y=0,w=10,h=5,
                angle=2,range=20,type=8,changeable=true}},
            text={{id='last',size=10,value=function() return 'CLICK '..count..':'..last end},
                {id='flag',size=10,constantText='BUILTIN'}},
            destination={
                {id='lua',dst={{x=0,y=0,w=40,h=40}}},
                {id='builtin',dst={{x=50,y=0,w=40,h=40}}},
                {id='scroll',dst={{x=0,y=70,w=10,h=5}}},
                {id='last',dst={{x=0,y=90,w=80,h=10}}},
                {id='flag',draw='runtime_flag(20123)',dst={{x=50,y=70,w=40,h=10}}}}}
    "#,
    )
    .unwrap();
    let loaded = bmz_skin::load_lua_skin_with_runtime_state(
        &path,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &bmz_skin::LuaLoadRuntimeState::default(),
    )
    .unwrap();
    crate::skin_loader::set_decoded_skin_context(
        &mut app.renderer,
        SkinKind::Result,
        default_skin_manifest(),
        loaded.document,
        loaded.lua_runtime,
        vec![],
        false,
    );
    fn draw(app: &mut WinitApp) -> Vec<String> {
        let scene = app.scene_snapshot();
        app.renderer.prepare_scene(scene);
        app.renderer
            .last_plan()
            .unwrap()
            .commands
            .iter()
            .filter_map(|command| match command {
                bmz_render::plan::DrawCommand::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }
    fn press(app: &mut WinitApp, button: MouseButton, x: f64, y: f64) {
        let size = app.window.as_ref().unwrap().inner_size();
        app.ui.last_cursor_position =
            Some(PhysicalPosition::new(x * f64::from(size.width), y * f64::from(size.height)));
        app.route_mouse_input(ElementState::Pressed, button);
    }
    assert!(draw(&mut app).iter().any(|s| s == "CLICK 0:none"));
    for (button, expected) in [
        (MouseButton::Right, "CLICK 1:-1:0"),
        (MouseButton::Left, "CLICK 2:1:0"),
        (MouseButton::Middle, "CLICK 3:1:0"),
    ] {
        press(&mut app, button, 0.1, 0.9);
        assert!(draw(&mut app).iter().any(|s| s == expected), "{button:?}");
    }
    press(&mut app, MouseButton::Right, 0.7, 0.9);
    assert!(!draw(&mut app).iter().any(|s| s == "BUILTIN"));
    press(&mut app, MouseButton::Left, 0.7, 0.9);
    assert!(draw(&mut app).iter().any(|s| s == "BUILTIN"));
    press(&mut app, MouseButton::Right, 0.05, 0.4);
    assert_eq!(app.select.slider_drag, SkinSliderDrag::Idle);
    press(&mut app, MouseButton::Left, 0.05, 0.4);
    assert!(matches!(app.select.slider_drag, SkinSliderDrag::Result(hit) if hit.slider_type == 8));
    app.result.result_exit = Some(ResultExit {
        started_at: Instant::now(),
        action: ResultExitAction::Leave,
        skip_requested: false,
        skip_final_frame_held: false,
    });
    press(&mut app, MouseButton::Right, 0.1, 0.9);
    assert!(draw(&mut app).iter().any(|s| s == "CLICK 3:1:0"), "fadeout blocks new acts");
}

#[test]
fn explicit_enter_replaces_plain_result_se_but_coexists_with_loop() {
    use crate::system_sound::SoundType::*;
    let available = |s| [ResultEnterClear, ResultBgmClear, ResultClear].contains(&s);
    assert_eq!(
        result_entry_sounds(ClearType::Normal, 0, 0, available, |_| false),
        vec![ResultEnterClear]
    );
    assert_eq!(
        result_entry_sounds(ClearType::Normal, 0, 0, available, |s| s == ResultBgmClear),
        vec![ResultEnterClear, ResultBgmClear]
    );
    assert_eq!(
        result_entry_sounds(
            ClearType::Normal,
            0,
            0,
            |s| [ResultBgmClear, ResultClear].contains(&s),
            |_| false
        ),
        vec![ResultBgmClear]
    );
}

#[test]
fn explicit_result_enter_and_bgm_have_independent_rank_fallbacks() {
    use crate::system_sound::SoundType::*;
    for (score, enter, bgm) in [
        (800, ResultEnterAAA, ResultBgmAAA),
        (700, ResultEnterAA, ResultBgmAA),
        (600, ResultEnterA, ResultBgmA),
    ] {
        let sounds = |available: &[crate::system_sound::SoundType]| {
            result_entry_sounds(
                ClearType::Normal,
                score,
                450,
                |s| available.contains(&s),
                |s| s.is_result_bgm(),
            )
        };
        assert_eq!(sounds(&[enter, bgm, ResultClear]), vec![enter, bgm]);
        assert_eq!(sounds(&[enter, ResultBgmClear]), vec![enter, ResultBgmClear]);
        assert_eq!(sounds(&[ResultEnterClear, bgm]), vec![ResultEnterClear, bgm]);
        assert_eq!(sounds(&[enter, ResultClear]), vec![enter]);
        assert_eq!(sounds(&[ResultBgmClear, ResultClear]), vec![ResultBgmClear]);
        assert_eq!(sounds(&[ResultClear]), vec![ResultClear]);
    }
    assert_eq!(
        result_entry_sounds(
            ClearType::Normal,
            800,
            450,
            |s| { [ResultEnterAA, ResultBgmAA, ResultEnterClear, ResultBgmClear].contains(&s) },
            |s| s.is_result_bgm()
        ),
        vec![ResultEnterClear, ResultBgmClear]
    );
    assert_eq!(
        result_entry_sounds(ClearType::Failed, 900, 450, |_| true, |s| s.is_result_bgm()),
        vec![ResultEnterFail, ResultBgmFail]
    );
}

#[test]
fn course_entry_keeps_legacy_fallback_and_uses_only_course_bgm() {
    use crate::system_sound::SoundType::*;
    for (clear, enter, legacy, bgm, fallback) in [
        (ClearType::Normal, CourseEnterClear, CourseClear, CourseBgmClear, ResultClear),
        (ClearType::Failed, CourseEnterFail, CourseFail, CourseBgmFail, ResultFail),
    ] {
        let sounds = |available: &[crate::system_sound::SoundType]| {
            course_result_entry_sounds(clear, |s| available.contains(&s))
        };
        assert_eq!(sounds(&[enter, legacy, bgm, fallback]), vec![enter, bgm]);
        assert_eq!(sounds(&[legacy, bgm]), vec![legacy, bgm]);
        assert_eq!(sounds(&[fallback, bgm]), vec![fallback, bgm]);
        assert_eq!(sounds(&[ResultBgmClear, ResultEnterClear]), vec![fallback]);
    }
    for enter in crate::system_sound::SoundType::RESULT_ENTERS {
        assert!(result_exit_system_sounds().contains(&enter));
    }
}

#[test]
fn system_sound_volume_uses_bgm_or_se_profile_volume_by_decoded_role() {
    // 音種ごとのBGM/SE区分はSystemSoundManagerのデコード結果で決まり、
    // system_sound_managerのテストで検証する。ここではprofile音量への対応だけを確認する。
    let mut mix = ProfileConfig::new_default("default", "Default", 1).audio_mix;
    mix.master_volume = 50;
    mix.system_se_volume = 80;
    mix.system_bgm_volume = 20;
    assert_eq!(system_sound_volume_from_mix(&mix, false), 0.4);
    assert_eq!(system_sound_volume_from_mix(&mix, true), 0.1);
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn system_sound_normalization_poll_preserves_set_load_and_rejects_stale_results() {
    use crate::bootstrap::profile_tests::ProfileTestDir;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let boot = data.boot();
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
    app.viewer_mode = true;
    app.viewer_waiting = true;
    app.play.last_play_snapshot = Some(Default::default());
    assert_eq!(app.current_scene_kind(), AppSceneKind::Play);

    let engine =
        bmz_audio::command::AudioEngineHandle::new(bmz_audio::engine::AudioEngine::new(48_000));
    app.audio.system_sound = Some(crate::system_sound_manager::SystemSoundManager::with_id_map(
        engine.clone(),
        Default::default(),
    ));
    let normalization_result = || {
        crate::system_sound_manager::SystemSoundManager::prepare_normalization_for_paths(
            &Default::default(),
            48_000,
            None,
        )
    };
    let (tx, rx) = std::sync::mpsc::channel();
    app.audio.system_sound_normalization_generation = 3;
    tx.send(SystemSoundLoadWorkerResult { generation: 3, prepared: normalization_result() })
        .unwrap();
    app.audio.pending_system_sound_normalization =
        Some(PendingSystemSoundLoad { generation: 3, started_at: Instant::now(), finished: rx });

    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(SystemSoundLoadWorkerResult {
        generation: 7,
        prepared: crate::system_sound_manager::SystemSoundManager::prepare(
            &crate::system_sound::SoundSetSelection::default(),
            false,
            48_000,
            None,
        ),
    })
    .unwrap();
    app.audio.system_sound_generation = 7;
    app.audio.pending_system_sound =
        Some(PendingSystemSoundLoad { generation: 7, started_at: Instant::now(), finished: rx });

    assert!(!app.audio.system_sound.as_ref().unwrap().normalization_analysis_enabled());
    app.poll_system_sound_load();
    assert!(app.audio.system_sound.as_ref().unwrap().normalization_analysis_enabled());
    assert!(app.audio.pending_system_sound.is_some());
    assert!(app.audio.pending_system_sound_normalization.is_none());

    app.play.last_play_snapshot = None;
    app.viewer_mode = false;
    app.audio.system_sound = Some(crate::system_sound_manager::SystemSoundManager::with_id_map(
        engine.clone(),
        Default::default(),
    ));
    app.result.finished_course = Some(crate::screens::course_session::CourseResultSummary {
        folder_ir_disabled: false,
        course_id: 1,
        course_score_id: None,
        course_played_at: None,
        ln_policy_setting: crate::ln_policy::LnPolicySetting::ForceLn,
        ln_policy: crate::ln_policy::LnScorePolicy::ForceLn,
        rule_mode: bmz_gameplay::rule::RuleMode::Beatoraja,
        title: "test".into(),
        kind: bmz_core::course::CourseKind::Dan,
        course_titles: Default::default(),
        stage_charts: Vec::new(),
        entry_summaries: Vec::new(),
        entry_arranges: Vec::new(),
        stage_replays: Vec::new(),
        total_ex_score: 0,
        max_ex_score: 0,
        total_notes: 0,
        course_ln_mode: None,
        bp: 0,
        final_clear_type: bmz_core::clear::ClearType::NoPlay,
        final_gauge_type: bmz_core::clear::GaugeType::Normal,
        final_gauge_value: 0.0,
        course_max_combo: 0,
        judge_counts: Default::default(),
        trophy_results: Vec::new(),
        course_clear: false,
        course_failed: false,
        total_entries: 0,
        played_entries: 0,
        replay_slots: [false; 4],
        saved_replay_slots: [false; 4],
        best_score: None,
        previous_best_score: None,
        ir_ineligible: Vec::new(),
    });
    assert_eq!(app.current_scene_kind(), AppSceneKind::Result);
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(SystemSoundLoadWorkerResult { generation: 4, prepared: normalization_result() })
        .unwrap();
    app.audio.system_sound_normalization_generation = 4;
    app.audio.pending_system_sound_normalization =
        Some(PendingSystemSoundLoad { generation: 4, started_at: Instant::now(), finished: rx });
    assert!(!app.audio.system_sound.as_ref().unwrap().normalization_analysis_enabled());
    app.poll_system_sound_load();
    assert!(app.audio.system_sound.as_ref().unwrap().normalization_analysis_enabled());
    assert!(app.audio.pending_system_sound.is_some());

    app.audio.system_sound = Some(crate::system_sound_manager::SystemSoundManager::with_id_map(
        engine,
        Default::default(),
    ));
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(SystemSoundLoadWorkerResult { generation: 5, prepared: normalization_result() })
        .unwrap();
    app.audio.system_sound_normalization_generation = 6;
    app.audio.pending_system_sound_normalization =
        Some(PendingSystemSoundLoad { generation: 5, started_at: Instant::now(), finished: rx });
    app.poll_system_sound_load();
    assert!(!app.audio.system_sound.as_ref().unwrap().normalization_analysis_enabled());
    assert!(app.audio.pending_system_sound_normalization.is_none());

    app.audio.pending_system_sound = None;
    app.audio.system_sound = None;
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(SystemSoundLoadWorkerResult { generation: 7, prepared: normalization_result() })
        .unwrap();
    app.audio.system_sound_normalization_generation = 7;
    app.audio.pending_system_sound_normalization =
        Some(PendingSystemSoundLoad { generation: 7, started_at: Instant::now(), finished: rx });
    app.poll_system_sound_load();
    assert!(app.audio.system_sound.is_none());
    assert!(app.audio.pending_system_sound.is_none());
    assert!(app.audio.pending_system_sound_normalization.is_none());
}

#[test]
fn result_load_numbers_follow_ir_ranking_updates() {
    let mut runtime = bmz_skin::LuaLoadRuntimeState::default();
    apply_result_ir_lua_load_numbers(&mut runtime, Default::default());
    assert_eq!(runtime.number_values[&380], i32::MIN);
    let mut ir = bmz_render::scene::ResultIrSnapshot::default();
    ir.entries[0].ex_score = Some(2849);
    ir.entries[0].rank = Some(1);
    apply_result_ir_lua_load_numbers(&mut runtime, ir);
    assert_eq!(runtime.number_values[&380], 2849);
    assert_eq!(runtime.number_values[&390], 1);
    apply_result_ir_lua_load_numbers(&mut runtime, Default::default());
    assert_eq!(runtime.number_values[&380], i32::MIN);
}
use crate::app::result_flow_ending::{
    FinishedPlayAction, finished_play_action, play_ending_completion,
    play_ending_waits_for_exit_hold,
};
use crate::app::result_flow_timing::{
    play_fadeout_duration_for_skin, practice_play_fadeout_duration_for_skin,
};

#[test]
fn replay_slot_digits_accept_top_row_and_numpad() {
    for (normal, numpad, expected) in [
        (KeyCode::Digit1, KeyCode::Numpad1, 0),
        (KeyCode::Digit2, KeyCode::Numpad2, 1),
        (KeyCode::Digit3, KeyCode::Numpad3, 2),
        (KeyCode::Digit4, KeyCode::Numpad4, 3),
    ] {
        let keys = default_select_keys();
        for code in [normal, numpad] {
            let control = physical_key_to_control(PhysicalKey::Code(code)).unwrap();
            assert_eq!(digit_to_replay_slot(&resolve_physical(&keys, &control)), Some(expected));
        }
    }
}

#[test]
fn result_skin_signature_changes_when_only_offset_changes() {
    let mut skin = crate::config::profile_config::SkinConfig::default();
    let before = result_skin_signature_for_config(
        &skin,
        ResultSkinSlot::Normal,
        bmz_skin::LuaLoadRuntimeState::default(),
    );
    skin.result_offsets.push(SkinOffsetConfig {
        name: Some("Mascot".to_string()),
        id: 90,
        x: 12,
        ..Default::default()
    });
    let after = result_skin_signature_for_config(
        &skin,
        ResultSkinSlot::Normal,
        bmz_skin::LuaLoadRuntimeState::default(),
    );

    assert_ne!(before, after);
    assert_eq!(after.4.offset_values["Mascot"].x, 12);
    assert_eq!(after.4.offset_id_values[&90].x, 12);
}

#[test]
fn finished_play_action_distinguishes_viewer_wait_and_explicit_exit() {
    assert_eq!(finished_play_action(true, false, false), FinishedPlayAction::ViewerWait);
    assert_eq!(finished_play_action(true, true, false), FinishedPlayAction::Exit);
    assert_eq!(finished_play_action(false, true, false), FinishedPlayAction::Exit);
    assert_eq!(finished_play_action(false, false, false), FinishedPlayAction::ShowResult);
    assert_eq!(finished_play_action(true, true, true), FinishedPlayAction::ShowResult);
}

#[test]
fn viewer_play_ending_freezes_play_instead_of_starting_result_fade() {
    assert_eq!(play_ending_completion(true, false, false), PlayEndingCompletion::ViewerWait);
    assert_eq!(play_ending_completion(true, true, false), PlayEndingCompletion::Result);
    assert_eq!(play_ending_completion(false, false, false), PlayEndingCompletion::Result);
}

#[test]
fn fallback_result_scene_uses_nonzero_duration() {
    assert_eq!(result_input_duration_for_document(None), Duration::ZERO);
    assert_eq!(result_scene_duration_for_document(None), FALLBACK_RESULT_SCENE_DURATION);
}

#[test]
fn play_fadeout_duration_uses_skin_timer_or_black_fallback() {
    assert_eq!(
        play_fadeout_duration_for_skin(0, 0),
        Duration::from_millis(bmz_render::snapshot::DEFAULT_PLAY_FADEOUT_DURATION_MS as u64)
    );
    assert_eq!(play_fadeout_duration_for_skin(300, 0), Duration::from_millis(300));
    assert_eq!(play_fadeout_duration_for_skin(300, 700), Duration::from_millis(700));
}

#[test]
fn practice_fadeout_duration_uses_only_the_skin_header() {
    assert_eq!(practice_play_fadeout_duration_for_skin(0), Duration::ZERO);
    assert_eq!(practice_play_fadeout_duration_for_skin(300), Duration::from_millis(300));
    assert_eq!(practice_play_fadeout_duration_for_skin(-1), Duration::ZERO);
}

#[test]
fn result_scene_duration_respects_skin_document() {
    let document: SkinDocument =
        serde_json::from_str(r#"{ "type": 7, "input": 1500, "scene": 2345 }"#).unwrap();

    assert_eq!(result_input_duration_for_document(Some(&document)), Duration::from_millis(1500));
    assert_eq!(result_scene_duration_for_document(Some(&document)), Duration::from_millis(2345));
}

#[test]
fn normal_result_scene_zero_disables_auto_leave() {
    let document: SkinDocument =
        serde_json::from_str(r#"{ "type": 7, "input": 1500, "scene": 0 }"#).unwrap();

    assert_eq!(result_auto_exit_duration_for_document(Some(&document), false, false), None);
}

#[test]
fn result_auto_exit_uses_scene_when_positive() {
    let document: SkinDocument = serde_json::from_str(r#"{ "type": 7, "scene": 2345 }"#).unwrap();

    assert_eq!(
        result_auto_exit_duration_for_document(Some(&document), false, false),
        Some(Duration::from_millis(2345))
    );
}

#[test]
fn pre_play_abort_starts_fadeout_and_returns_to_select_without_result() {
    let started_at = Instant::now();
    let ending = pre_play_abort_ending(started_at, false);

    assert_eq!(ending.started_at, started_at);
    assert!(!ending.failed);
    assert!(ending.pre_start_abort);
    assert_eq!(ending.completion, PlayEndingCompletion::Select);
    assert!(ending.music_end_started_at.is_none());
    assert!(ending.finished.is_none());
    assert_eq!(ending.fadeout_started_at, Some(started_at));
    assert_eq!(ending.completion_remaining_ms, 0);
}

#[test]
fn pre_play_abort_preserves_completed_course_stages_for_result() {
    let started_at = Instant::now();
    let ending = pre_play_abort_ending(started_at, true);

    assert_eq!(ending.completion, PlayEndingCompletion::RetiredCourse);
    assert!(!ending.failed);
    assert!(ending.pre_start_abort);
    assert!(ending.finished.is_none());
    assert!(ending.music_end_started_at.is_none());
    assert_eq!(ending.fadeout_started_at, Some(started_at));
}

#[test]
fn viewer_app_exit_uses_the_pre_ready_fade_route() {
    let started_at = Instant::now();
    let ending = viewer_exit_ending(started_at);

    assert_eq!(ending.started_at, started_at);
    assert_eq!(ending.completion, PlayEndingCompletion::ViewerExit);
    assert_eq!(ending.fadeout_started_at, Some(started_at));
    assert!(ending.music_end_started_at.is_none());
    assert!(ending.finished.is_none());
    assert!(!ending.failed);
}

#[test]
fn requested_play_finish_starts_fadeout_with_completion_time_remaining() {
    let started_at = Instant::now();
    for (failed, requested, expected_fadeout) in
        [(false, true, Some(started_at)), (false, false, None), (true, true, None)]
    {
        let ending = PlayEndingTransition {
            completion_remaining_ms: 5000,
            ..result_play_ending(started_at, failed, requested, PlayEndingCompletion::Result)
        };
        assert_eq!(ending.fadeout_started_at, expected_fadeout);
        assert_eq!(ending.music_end_started_at, (!failed).then_some(started_at));
        assert_eq!(ending.failed, failed);
    }
}

#[test]
fn replay_ending_at_its_recorded_exit_waits_for_e1_or_e2_to_fade() {
    let started_at = Instant::now();
    // The replay ended without a finish request from the UI.
    let mut ending = result_play_ending(started_at, false, false, PlayEndingCompletion::Result);
    assert_eq!(ending.fadeout_started_at, None);
    let pressed_at = started_at + Duration::from_millis(400);
    assert_eq!(ending.request_fadeout(pressed_at), Some(true));
    assert_eq!(ending.fadeout_started_at, Some(pressed_at));
    // A started fade is not restarted.
    assert_eq!(ending.request_fadeout(pressed_at + Duration::from_millis(100)), Some(false));
    assert_eq!(ending.fadeout_started_at, Some(pressed_at));

    let mut failed = result_play_ending(started_at, true, false, PlayEndingCompletion::Result);
    assert_eq!(failed.request_fadeout(pressed_at), None);
    assert_eq!(failed.fadeout_started_at, None);
}

#[test]
fn practice_endings_match_beatoraja_timer_routes() {
    let started_at = Instant::now();

    let natural = practice_natural_finish_ending(started_at);
    assert_eq!(natural.completion, PlayEndingCompletion::PracticeConfig);
    assert_eq!(natural.music_end_started_at, Some(started_at));
    assert!(natural.fadeout_started_at.is_none());
    assert!(!natural.failed);

    let requested = practice_requested_finish_ending(started_at);
    assert_eq!(requested.completion, PlayEndingCompletion::PracticeConfig);
    assert!(requested.music_end_started_at.is_none());
    assert_eq!(requested.fadeout_started_at, Some(started_at));
    assert!(!requested.failed);

    let failed = practice_failed_ending(started_at);
    assert_eq!(failed.completion, PlayEndingCompletion::PracticeConfig);
    assert!(failed.music_end_started_at.is_none());
    assert!(failed.fadeout_started_at.is_none());
    assert!(failed.failed);

    let leave = practice_leave_ending(started_at);
    assert_eq!(leave.completion, PlayEndingCompletion::PracticeLeave);
    assert!(leave.music_end_started_at.is_none());
    assert_eq!(leave.fadeout_started_at, Some(started_at));
    assert!(!leave.failed);
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "requires a Windows audio output and its own Winit event loop"]
fn saved_result_updates_select_lamps_before_the_list_worker_finishes() {
    use crate::bootstrap::profile_tests::ProfileTestDir;
    use crate::storage::score_db::{ScoreRecord, ScoreRecordMetadata};
    use bmz_core::input::InputDeviceKind;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let (mut boot, path, copy) = super::boot_chart::registered_charts(&data);
    boot.app_config.input.gamepad_enabled = false;
    for chart in [&path, &copy] {
        std::fs::write(chart, "#TITLE Original\n#DIFFICULTY 3\n#BPM 120\n#00011:01\n").unwrap();
    }
    std::fs::write(path.with_file_name("other.bms"), "#TITLE Z Other\n#BPM 120\n#00012:01\n")
        .unwrap();
    crate::storage::scan::scan_song_roots(
        &mut boot.library_db,
        &boot.app_config.songs.roots,
        &boot.app_config.scan,
        2,
        false,
    )
    .unwrap();
    let active_roots = enabled_root_paths(&boot.app_config);
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let sha = boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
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
    app.select.select_sort = SelectSort::Clear;
    app.select.select_folder_summaries = SelectFolderSummaryRuntime::new(
        app.boot.app_paths.library_db.clone(),
        app.boot.profile_paths.score_db.clone(),
        &app.select.folder_stack,
        app.boot.profile_config.play.ln_mode_policy,
        app.boot.profile_config.play.rule_mode,
    )
    .unwrap();
    crate::skin_loader::set_decoded_skin_context(
        &mut app.renderer,
        SkinKind::Select,
        default_skin_manifest(),
        serde_json::from_value(serde_json::json!({
            "type": 0,
            "graph": [{"id": "lamps", "distribution": "currentFolderLamp"}]
        }))
        .unwrap(),
        None,
        vec![],
        false,
    );
    let wait_for_lamps = |app: &mut WinitApp, lamp: ClearType, count| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.select.select_folder_summaries.refresh(
                &mut app.select.select_items,
                &[],
                app.boot.profile_config.play.ln_mode_policy,
                app.boot.profile_config.play.rule_mode,
                &active_roots,
                None,
            );
            let counts = app.select_snapshot().current_folder_lamp_counts;
            if counts.is_some_and(|counts| counts[lamp as usize] == count) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "select folder summary did not reach {count} for {lamp:?}: {counts:?}"
            );
            thread::sleep(Duration::from_millis(1));
        }
    };
    assert!(app.change_select_list(SelectListAction::Enter(active_roots[0].clone())));
    finish_select_list_load(&mut app);
    app.select.selected_index = app
        .select
        .select_items
        .iter()
        .position(|item| matches!(item, SelectItem::Chart(row) if row.score_sha256() == Some(sha)))
        .unwrap();
    let initial_index = app.select.selected_index;
    let selected_key = select_item_key(&app.select.select_items[initial_index]);
    let score_key = app
        .selected_chart_row()
        .unwrap()
        .score_key(
            app.boot.profile_config.play.ln_mode_policy,
            app.boot.profile_config.play.rule_mode,
        )
        .unwrap();
    app.refresh_visible_select_folder_summaries();
    app.select.replay_slot_cache.replace(None);
    *app.select.details.get_mut() = Default::default();
    // Shadow only this connection's table to simulate a failed action read.
    app.boot
        .score_db
        .conn()
        .execute_batch("CREATE TEMP TABLE replay_slots (unavailable INTEGER)")
        .unwrap();
    assert_eq!(app.selected_chart_replay_slots(), [false; 4]);
    assert!(app.select.replay_slot_cache.borrow().is_none());
    app.boot.score_db.conn().execute_batch("DROP TABLE temp.replay_slots").unwrap();
    let _ = app.select_battle_choices();
    assert!(app.select.replay_slot_cache.borrow().is_none());
    let _ = app.select_snapshot();
    assert!(
        app.select.replay_slot_cache.borrow().is_none(),
        "the first snapshot must not read replay slots synchronously"
    );
    // The list contains both copies, and the folder distribution counts their score key once.
    wait_for_lamps(&mut app, ClearType::NoPlay, 2);
    let start = Instant::now();
    let before = loop {
        if let Some(value) = app.select_chart_details().difficulties {
            break value;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(before[2].clear_index, 0);

    let mut finished = debug_boot_finished_play_session();
    finished.result.chart_sha256 = sha;
    finished.result.clear_type = ClearType::LightAssistEasy;
    finished.ln_policy = score_key.ln_policy;
    finished.double_option = score_key.double_option;
    finished.rule_mode = score_key.rule_mode;
    finished.summary.last_played_at = Some(123);
    let record = ScoreRecord::from_play_result(
        &finished.result,
        ScoreRecordMetadata::new(
            score_key.ln_policy,
            score_key.double_option,
            123,
            None,
            "Normal",
            "AssistEasy",
            score_key.rule_mode.as_str(),
            0,
            InputDeviceKind::Keyboard,
            "",
        ),
    );
    app.boot.score_db.update_score_clear_only(&record).unwrap();
    finished.saved_best_score =
        app.boot.score_db.best_scores_for_charts(&[score_key]).unwrap().pop().map(Arc::new);

    app.apply_saved_score_to_select(&finished);
    assert!(app.selected_chart_row().unwrap().best_score.is_none());
    finished.score_data_changed = true;
    let mut other_rule = finished.clone();
    other_rule.rule_mode = bmz_gameplay::rule::RuleMode::Dx;
    Arc::make_mut(other_rule.saved_best_score.as_mut().unwrap()).clear_type = "Hard".into();

    let prepared = crate::screens::play_start::prepare_play_session_for_chart_with_winit_input(
        &app.boot.library_db,
        &app.boot.app_config,
        &app.boot.profile_config,
        chart_id,
        Default::default(),
    )
    .unwrap();
    let audio = AudioRuntime::open(&app.boot.app_config.audio).unwrap();
    let started = open_prepared_winit_play_session(&app.boot.score_db, &audio, prepared).unwrap();
    app.play.active_play = Some(started);
    app.play.last_started_chart_id = Some(chart_id);
    app.play.play_ending = Some(PlayEndingTransition {
        finished: Some(finished),
        ..result_play_ending(Instant::now(), false, false, PlayEndingCompletion::Result)
    });
    app.finish_play_ending();
    assert_eq!(app.view_state(), AppViewState::Result);
    wait_for_lamps(&mut app, ClearType::LightAssistEasy, 1);
    app.leave_result();
    assert_eq!(app.view_state(), AppViewState::Select);
    assert!(app.select.list_loader.loading());
    let first = app.select_snapshot();
    let after = app.select_chart_details().difficulties.unwrap();
    assert_eq!(after[2].clear_index, ClearType::LightAssistEasy as i64);
    assert_eq!(after[2].charts, before[2].charts);
    assert_eq!(first.selected_index as usize, initial_index);
    // A short list wraps through the visible bars several times.
    let updated_rows: std::collections::HashSet<_> = first
        .rows
        .iter()
        .filter(|row| row.clear_type == "LightAssistEasy")
        .map(|row| row.index)
        .collect();
    assert_eq!(
        updated_rows.len(),
        2,
        "both copies must show the saved lamp before polling the list worker"
    );
    assert_eq!(first.current_folder_lamp_counts.unwrap()[ClearType::LightAssistEasy as usize], 1);
    assert_eq!(app.selected_chart_row().unwrap().last_played_at, Some(123));

    finish_select_list_load(&mut app);
    assert!(app.select.selected_index > initial_index, "CLEAR sort should move the chart");
    assert_eq!(select_item_key(&app.select.select_items[app.select.selected_index]), selected_key);
    let selected = app.selected_chart_row().unwrap();
    assert_eq!(selected.score_sha256(), Some(sha));
    assert_eq!(selected.best_score.as_ref().unwrap().clear_type, "LightAssistEasy");
    assert_eq!(app.select_snapshot().current_folder_lamp_counts, first.current_folder_lamp_counts);
    app.apply_saved_score_to_select(&other_rule);
    assert_eq!(
        app.selected_chart_row().unwrap().best_score.as_ref().unwrap().clear_type,
        "LightAssistEasy"
    );
}

#[test]
fn debug_boot_result_summary_has_stat_graph_data() {
    let finished = debug_boot_finished_play_session();
    let summary = &finished.summary;

    assert_eq!(summary.title, "Debug Result Boot [ANOTHER]");
    assert_eq!(summary.skin_attempt.keys.rule_key_mode(), bmz_core::key_mode::RuleKeyMode::K7);
    assert!(summary.ex_score > 0);
    assert!(!summary.graph.gauge_points.is_empty());
    assert!(!summary.graph.judge_graph_buckets.is_empty());
    assert!(!summary.graph.early_late_graph_buckets.is_empty());
    assert!(!summary.graph.timing_points.is_empty());
    assert!(summary.graph.timing_distribution.total() > 0);
}

#[test]
fn result_lua_runtime_values_cover_load_time_result_decisions() {
    let mut summary = debug_boot_result_summary();
    let graph = Arc::make_mut(&mut summary.graph);
    graph.timing_distribution = bmz_render::snapshot::ResultTimingDistribution::new(150);
    graph.timing_distribution.add(-13);
    graph.timing_distribution.add(-12);

    let values = result_lua_runtime_number_values_for_summary(&summary, false);

    assert_eq!(values.get(&150), Some(&760));
    assert_eq!(values.get(&170), Some(&760));
    assert_eq!(values.get(&171), Some(&(summary.ex_score as i32)));
    assert_eq!(values.get(&121), Some(&1_056));
    assert_eq!(values.get(&151), Some(&1_056));
    assert_eq!(values.get(&152), Some(&((summary.ex_score as i32).saturating_sub(760))));
    let target_diff = (summary.ex_score as i32).saturating_sub(1_056);
    for ref_id in [108, 128, 153] {
        assert_eq!(values.get(&ref_id), Some(&target_diff), "ref={ref_id}");
    }
    assert_eq!(values.get(&370), Some(&(ClearType::Failed as i32)));
    assert_eq!(values.get(&371), Some(&(ClearType::Normal as i32)));
    assert_eq!(values.get(&374), Some(&-12));
    assert_eq!(values.get(&375), Some(&-50));
    assert_eq!(values.get(&410), Some(&128));
    assert_eq!(values.get(&422), Some(&2));
    assert_eq!(values.get(&423), Some(&46));
    assert_eq!(values.get(&424), Some(&104));

    summary.target_ex_score = None;
    let values = result_lua_runtime_number_values_for_summary(&summary, false);
    for ref_id in [108, 128, 153] {
        assert!(!values.contains_key(&ref_id), "ref={ref_id}");
    }
}

#[test]
fn result_lua_options_follow_the_rule_and_lane_scores_follow_the_input() {
    use bmz_core::key_mode::{KeyTransformation, PlayKeyModes, SourceKeyMode};
    use bmz_render::scene::ResultLaneScore;
    use bmz_render::skin::SkinLaneValue;
    use bmz_render::snapshot::SkinAttemptState;

    for (change, option, last, unused) in [
        (
            KeyTransformation::SevenToNine { keep_seven_key_rules: true },
            160,
            Lane::Key9,
            Lane::Scratch,
        ),
        (
            KeyTransformation::SevenToNine { keep_seven_key_rules: false },
            164,
            Lane::Key9,
            Lane::Scratch,
        ),
        (KeyTransformation::OpponentBattle, 160, Lane::Key7, Lane::Key8),
    ] {
        let modes = PlayKeyModes::try_new(SourceKeyMode::K7, change).unwrap();
        let mut lanes = [None; bmz_core::lane::LANE_COUNT];
        lanes[last.index()] =
            Some(ResultLaneScore { notes: 1, ex_score: 2, bp: 0, auto_scratch: false });
        let runtime = lua_runtime_state_for_result(
            false,
            None,
            true,
            false,
            SkinAttemptState::resolved(modes).keys,
            BTreeMap::new(),
            lanes,
            "Player",
        );
        assert!(runtime.option_values[&option]);
        assert_eq!(runtime.number_values[&SkinLaneValue::Notes.id(last)], 1);
        assert_eq!(runtime.text_values[&SkinLaneValue::Rank.id(last)], "AAA");
        assert_eq!(runtime.number_values[&SkinLaneValue::Rank.id(unused)], i32::MIN);
        assert!(!runtime.text_values.contains_key(&SkinLaneValue::Rank.id(unused)));
    }
}

#[test]
fn result_lua_load_selects_lane_assets_from_the_finished_score() {
    use bmz_render::scene::ResultLaneScore;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lane-result.lua");
    std::fs::write(
        &path,
        r#"
        if not skin_config then return {type=7} end
        local state = require("main_state")
        local missing = -2147483648
        local notes = state.number("bmz_lane_notes_key1")
        local rank = state.text("bmz_lane_rank_key1")
        local rate = state.text("bmz_lane_ex_rate_key1")
        local bp = state.number("bmz_lane_bp_key1")
        assert(state.number("bmz_lane_notes_key14") == missing)
        if notes == missing then
            assert(rank == "" and rate == "" and bp == missing)
            return {type=7}
        end
        assert(notes == 3 and state.number("bmz_lane_rank_key1") == 2 and bp == 1)
        assert(state.text("bmz_lane_rank_scratch") == "AUTO")
        assert(state.text("bmz_lane_ex_rate_scratch") == "")
        assert(state.number("bmz_lane_bp_scratch") == missing)
        assert(state.number("bmz_lane_notes_key2") == 0 and state.number("bmz_lane_bp_key2") == 0)
        return {type=7, image={{id=rank .. " " .. rate}}}
    "#,
    )
    .unwrap();
    let mut scores = [None; LANE_COUNT];
    scores[Lane::Key1.index()] =
        Some(ResultLaneScore { notes: 3, ex_score: 5, bp: 1, auto_scratch: false });
    scores[Lane::Key2.index()] =
        Some(ResultLaneScore { notes: 0, ex_score: 0, bp: 0, auto_scratch: false });
    scores[Lane::Scratch.index()] =
        Some(ResultLaneScore { notes: 0, ex_score: 0, bp: 0, auto_scratch: true });
    for (lanes, expected) in
        [([None; bmz_core::lane::LANE_COUNT], None), (scores, Some("AA 83.3%"))]
    {
        let runtime = lua_runtime_state_for_result(
            false,
            None,
            true,
            false,
            bmz_render::snapshot::SkinKeyState::Unknown,
            BTreeMap::new(),
            lanes,
            "Player",
        );
        let loaded = bmz_skin::load_lua_skin_with_runtime_state(
            &path,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &runtime,
        )
        .unwrap();
        assert_eq!(loaded.document.image.first().map(|image| image.id.as_str()), expected);
    }
}

#[test]
fn result_lua_uses_recorded_breaks_before_drawing_even_with_empty_poor() {
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    std::fs::create_dir_all(&data.paths.data_dir).unwrap();
    let skin_path = data.paths.data_dir.join("result.LUASKIN");
    std::fs::write(
        &skin_path,
        r#"
        local state = require("main_state")
        return {type = 7, value = {{id = "breaks", ref = 427, y = state.number(427)}}}
        "#,
    )
    .unwrap();
    let mut summary = debug_boot_result_summary();
    summary.judge_counts.bad = 5;
    summary.judge_counts.poor = 6;
    summary.judge_counts.empty_poor = 7;
    for (clear, cb) in [(ClearType::Normal, 11), (ClearType::Failed, 80)] {
        summary.clear_type = clear;
        summary.cb = cb;
        summary.bp = cb + 7;
        let values = result_lua_runtime_number_values_for_summary(&summary, false);
        for (id, expected) in [
            (76, summary.bp),
            (177, summary.bp),
            (83, 5),
            (114, 6),
            (420, 7),
            (425, cb),
            (426, 13),
            (427, cb),
        ] {
            assert_eq!(values[&id], expected as i32, "ref={id}");
        }
        let runtime = bmz_skin::LuaLoadRuntimeState { number_values: values, ..Default::default() };
        let decoded = crate::skin_loader::decode_beatoraja_skin_with_options_and_runtime_state(
            &skin_path,
            SkinKind::Result,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &runtime,
        )
        .unwrap();
        assert_eq!(decoded.document.value[0].y, cb as i32);
        let mut changed = runtime.number_values;
        changed.insert(427, 0);
        assert!(decoded.load_dependencies.numbers_changed(&changed));
    }
}

#[test]
fn result_judge_numbers_follow_autoplay_and_saturate_large_counts() {
    let mut summary = debug_boot_result_summary();
    summary.fast_slow_counts.fast_pgreat = 8;
    summary.fast_slow_counts.slow_pgreat = 9;
    let autoplay = result_lua_runtime_number_values_for_summary(&summary, true);
    assert_eq!((autoplay[&410], autoplay[&411]), (0, 0));
    summary.fast_slow_counts.fast_great = u32::MAX;
    summary.fast_slow_counts.slow_good = u32::MAX;
    summary.judge_counts.bad = u32::MAX;
    summary.judge_counts.poor = u32::MAX;
    summary.judge_counts.empty_poor = 1;
    let values = result_lua_runtime_number_values_for_summary(&summary, false);
    assert_eq!((values[&410], values[&411]), (8, 9));
    for id in [113, 114, 423, 424, 426] {
        assert_eq!(values[&id], i32::MAX, "ref={id}");
    }
}

#[test]
fn result_lua_next_rank_matches_rendering_before_skin_load() {
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    std::fs::create_dir_all(&data.paths.data_dir).unwrap();
    let skin_path = data.paths.data_dir.join("result.luaskin");
    std::fs::write(
        &skin_path,
        r#"
        local state = require("main_state")
        return {type = 7, value = {{id = "rank_diff", ref = 154,
            y = state.number(154) == 0 and 165 or 292}}}
        "#,
    )
    .unwrap();
    let mut summary = debug_boot_result_summary();
    summary.total_notes = 1552;
    // Legacy Result skins use ref 154 == 0 to choose their MAX sheet at load time.
    for (score, expected) in [(2969, 135), (3104, 0), (2759, 1), (2760, 344)] {
        summary.ex_score = score;
        let values = result_lua_runtime_number_values_for_summary(&summary, false);
        assert_eq!(values.get(&154), Some(&expected), "EX SCORE {score}");
        let state = bmz_render::skin::SkinDrawState {
            ex_score: score,
            total_notes: summary.total_notes,
            ..Default::default()
        };
        assert_eq!(i64::from(values[&154]), bmz_render::skin::lua_main_state_number(154, &state));
        let runtime = lua_runtime_state_for_result(
            false,
            None,
            true,
            false,
            summary.skin_attempt.keys,
            values,
            [None; bmz_core::lane::LANE_COUNT],
            "test",
        );
        assert_eq!(runtime.number_values.get(&154), Some(&expected));
        let decoded = crate::skin_loader::decode_beatoraja_skin_with_options_and_runtime_state(
            &skin_path,
            SkinKind::Result,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &runtime,
        )
        .expect("decode ref 154 Result fixture with summary");
        let value = decoded
            .document
            .value
            .iter()
            .find(|value| value.id == "rank_diff")
            .expect("next-rank number");
        assert_eq!(value.y, if expected == 0 { 165 } else { 292 }, "EX SCORE {score}");
        assert_eq!(value.ref_id, 154);
    }
}

#[test]
fn first_play_result_lua_values_match_beatoraja_missing_score_sentinels() {
    let mut summary = debug_boot_result_summary();
    summary.previous_best_ex_score = None;
    summary.previous_best_bp = None;

    let values = result_lua_runtime_number_values_for_summary(&summary, false);
    assert_eq!(values.get(&150), Some(&0));
    assert_eq!(values.get(&170), Some(&0));
    assert_eq!(values.get(&176), Some(&i32::MIN));
    assert_eq!(values.get(&178), Some(&i32::MIN));

    let mut runtime_state = bmz_skin::LuaLoadRuntimeState::default();
    apply_result_summary_lua_load_state(&mut runtime_state, &summary, "", "", "");
    assert_eq!(
        runtime_state.option_values.get(&bmz_render::skin::SKIN_OPTION_BMZ_FIRST_PLAY),
        Some(&true)
    );
    assert_eq!(runtime_state.option_values.get(&327), Some(&true));
    assert!((320..327).all(|option| runtime_state.option_values.get(&option) == Some(&false)));

    summary.previous_best_ex_score = Some(0);
    apply_result_summary_lua_load_state(&mut runtime_state, &summary, "", "", "");
    assert_eq!(
        runtime_state.option_values.get(&bmz_render::skin::SKIN_OPTION_BMZ_FIRST_PLAY),
        Some(&false)
    );
    assert_eq!(runtime_state.option_values.get(&327), Some(&true));
}

#[test]
fn comparison_lua_options_never_report_a_record_or_first_play() {
    let mut summary = debug_boot_result_summary();
    summary.skin_attempt.display_rule_index = Some(1);
    for previous in [None, Some(0), Some(summary.ex_score)] {
        summary.previous_best_ex_score = previous;
        summary.previous_best_max_combo = previous;
        summary.previous_best_bp = previous;
        let mut state = bmz_skin::LuaLoadRuntimeState::default();
        apply_result_summary_lua_load_state(&mut state, &summary, "", "", "");
        for id in [
            330,
            331,
            332,
            335,
            1330,
            1331,
            1332,
            1335,
            bmz_render::skin::SKIN_OPTION_BMZ_FIRST_PLAY,
        ] {
            assert_eq!(state.option_values.get(&id), Some(&false), "{previous:?}, option {id}");
        }
    }
}

#[test]
fn result_load_rank_conditions_follow_finished_score_boundaries() {
    let mut summary = debug_boot_result_summary();
    summary.total_notes = 450;
    summary.previous_best_ex_score = Some(700);
    summary.target_ex_score = Some(900);
    let mut runtime = bmz_skin::LuaLoadRuntimeState::default();
    for (score, rank) in [
        (900, 300),
        (800, 300),
        (799, 301),
        (700, 301),
        (699, 302),
        (600, 302),
        (599, 303),
        (500, 303),
        (499, 304),
        (400, 304),
        (399, 305),
        (300, 305),
        (299, 306),
        (200, 306),
        (199, 307),
        (1, 307),
        (0, 307),
    ] {
        summary.ex_score = score;
        apply_result_summary_lua_load_state(&mut runtime, &summary, "", "", "");
        for option in 300..=307 {
            assert_eq!(runtime.option_values[&option], option == rank, "EX SCORE {score}");
        }
        assert_eq!(runtime.option_values[&308], score == 0);
        assert!(runtime.option_values[&321], "previous best is independent");
        assert!(
            (310..=318).all(|option| !runtime.option_values.get(&option).copied().unwrap_or(false))
        );
    }
    summary.total_notes = 0;
    apply_result_summary_lua_load_state(&mut runtime, &summary, "", "", "");
    assert!((300..=308).all(|option| !runtime.option_values[&option]));
}

#[test]
fn result_lr2_rank_asset_branches_use_app_summary_before_flip() {
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    std::fs::create_dir_all(&data.paths.data_dir).unwrap();
    let path = data.paths.data_dir.join("rank.lr2skin");
    std::fs::write(
        &path,
        "#INFORMATION,7,test,test\n#FLIPRESULT\n\
         #IF,300\n#IMAGE,aaa.png\n#ELSEIF,301\n#IMAGE,aa.png\n\
         #ELSE\n#IMAGE,other.png\n#ENDIF\n#IF,310\n#IMAGE,opponent.png\n#ENDIF\n",
    )
    .unwrap();
    let mut summary = debug_boot_result_summary();
    summary.total_notes = 450;
    summary.target_ex_score = Some(900);
    let mut runtime = bmz_skin::LuaLoadRuntimeState::default();
    for (score, expected) in [(800, "aaa.png"), (799, "aa.png"), (100, "other.png")] {
        summary.ex_score = score;
        apply_result_summary_lua_load_state(&mut runtime, &summary, "", "", "");
        let loaded = bmz_skin::load_lr2_csv_skin_with_runtime_state(
            &path,
            bmz_skin::SkinKind::Result,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &runtime,
        )
        .unwrap();
        assert_eq!(loaded.document.source.len(), 1);
        assert_eq!(loaded.document.source[0].path, expected);
        assert!(loaded.document.lr2_result.as_ref().unwrap().flip);
    }
}

#[test]
fn result_lr2_red_belt_selects_rank_assets_when_available() {
    let root = std::env::var_os("BMZ_TEST_LR2_SKIN_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/skins"));
    let path = root.join("RED_BELT/Result/result.lr2skin");
    if !path.is_file() {
        eprintln!("SKIP missing {}", path.display());
        return;
    }
    let mut summary = debug_boot_result_summary();
    summary.total_notes = 450;
    let mut runtime = lua_runtime_state_for_result(
        false,
        None,
        true,
        false,
        bmz_render::snapshot::SkinKeyState::Unknown,
        BTreeMap::new(),
        [None; bmz_core::lane::LANE_COUNT],
        "test",
    );
    for (score, rank) in [(800, "AAA"), (700, "AA")] {
        summary.ex_score = score;
        apply_result_summary_lua_load_state(&mut runtime, &summary, "", "", "");
        let loaded = bmz_skin::load_lr2_csv_skin_with_runtime_state(
            &path,
            bmz_skin::SkinKind::Result,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &runtime,
        )
        .unwrap();
        let path = &loaded.document.source.iter().find(|source| source.id == "2").unwrap().path;
        assert!(path.contains(&format!("/Result/{rank}/")), "{rank}: {path}");
        eprintln!("RED_BELT {rank}: {path}");
    }
}

#[test]
fn result_load_state_selects_normal_lr2_bga_layout_includes() {
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    std::fs::create_dir_all(&data.paths.data_dir).unwrap();
    let skin_path = data.paths.data_dir.join("result.lr2skin");
    std::fs::write(
        &skin_path,
        "#INFORMATION,7,test,test\n#IF,30\n#INCLUDE,normal.csv\n#ENDIF\n\
         #IF,31\n#INCLUDE,extend.csv\n#ENDIF\n",
    )
    .unwrap();
    std::fs::write(
        data.paths.data_dir.join("normal.csv"),
        "#IMAGE,normal.png\n#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0\n\
         #DST_IMAGE,0,0,0,0,10,10\n",
    )
    .unwrap();
    // Exercise both startup preload and a finished attempt, including DP.
    for key_mode in [KeyMode::K7, KeyMode::K14] {
        let mut runtime = lua_runtime_state_for_result(
            false,
            None,
            true,
            false,
            bmz_render::snapshot::SkinAttemptState::resolved(
                bmz_core::key_mode::PlayKeyModes::from_import(key_mode),
            )
            .keys,
            BTreeMap::new(),
            [None; bmz_core::lane::LANE_COUNT],
            "test",
        );
        for finished in [false, true] {
            if finished {
                let mut summary = debug_boot_result_summary();
                summary.skin_attempt = bmz_render::snapshot::SkinAttemptState::resolved(
                    bmz_core::key_mode::PlayKeyModes::from_import(key_mode),
                );
                apply_result_summary_lua_load_state(&mut runtime, &summary, "", "", "");
            }
            let loaded = bmz_skin::load_lr2_csv_skin_with_runtime_state(
                &skin_path,
                bmz_skin::SkinKind::Result,
                &BTreeMap::new(),
                &BTreeMap::new(),
                &runtime,
            )
            .unwrap();
            assert_eq!(loaded.document.destination.len(), 1);
            assert_eq!(loaded.document.source[0].path, "normal.png");
            assert_eq!(loaded.dependencies.option_values.get(&30), Some(&true));
            assert_eq!(loaded.dependencies.option_values.get(&31), Some(&false));
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        }
    }
}

#[test]
fn result_lr2_3r_loads_with_app_state_when_available() {
    let root = installed_lr2_test_root();
    let path = root.join("3R/Result/result.lr2skin");
    if !path.is_file() {
        eprintln!("SKIP missing {}", path.display());
        return;
    }
    let runtime = lua_runtime_state_for_result(
        false,
        None,
        true,
        false,
        bmz_render::snapshot::SkinKeyState::Unknown,
        BTreeMap::new(),
        [None; bmz_core::lane::LANE_COUNT],
        "test",
    );
    let decoded = crate::skin_loader::decode_beatoraja_skin_request(
        crate::skin_loader::BeatorajaSkinDecodeRequest {
            skin_path: &path,
            kind: SkinKind::Result,
            options: &BTreeMap::new(),
            files: &BTreeMap::new(),
            runtime_state: &runtime,
            library_roots: &[root],
            pinned_sources: None,
            document_cache: None,
            source_cache: None,
            texture_cache: None,
            font_cache: None,
            installed_fonts: None,
        },
    )
    .unwrap();
    assert!(decoded.document.destination.len() > 10);
    assert!(decoded.sources.iter().any(|source| source.source_id == "0"));
    eprintln!(
        "3R Result: {} destinations, {} decoded sources",
        decoded.document.destination.len(),
        decoded.sources.len()
    );
}

#[test]
fn result_lua_runtime_state_exposes_scene_options() {
    let online = lua_runtime_state_for_result(
        false,
        Some("BMZ IR"),
        true,
        true,
        bmz_render::snapshot::SkinKeyState::Unknown,
        BTreeMap::new(),
        [None; bmz_core::lane::LANE_COUNT],
        "Player",
    );
    assert_eq!(online.option_values.get(&50), Some(&false));
    assert_eq!(online.option_values.get(&51), Some(&true));
    assert_eq!(online.option_values.get(&60), Some(&false));
    assert_eq!(online.option_values.get(&61), Some(&true));
    assert_eq!(online.option_values.get(&32), Some(&false));
    assert_eq!(online.option_values.get(&33), Some(&true));
    assert_eq!(online.option_values.get(&90), Some(&true));
    assert_eq!(online.option_values.get(&91), Some(&false));
    assert_eq!(online.option_values.get(&160), Some(&true));
    assert_eq!(online.option_values.get(&161), Some(&false));
    assert_eq!(online.text_values.get(&1020).map(String::as_str), Some("BMZ IR"));

    let offline = lua_runtime_state_for_result(
        false,
        None,
        false,
        false,
        bmz_render::snapshot::SkinAttemptState::resolved(
            bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K5),
        )
        .keys,
        BTreeMap::new(),
        [None; bmz_core::lane::LANE_COUNT],
        "Player",
    );
    assert_eq!(offline.option_values.get(&50), Some(&true));
    assert_eq!(offline.option_values.get(&51), Some(&false));
    assert_eq!(offline.option_values.get(&60), Some(&true));
    assert_eq!(offline.option_values.get(&61), Some(&false));
    assert_eq!(offline.option_values.get(&32), Some(&true));
    assert_eq!(offline.option_values.get(&33), Some(&false));
    assert_eq!(offline.option_values.get(&160), Some(&false));
    assert_eq!(offline.option_values.get(&161), Some(&true));
    assert_eq!(offline.text_values.get(&1020).map(String::as_str), Some(""));
}

#[test]
fn result_ir_skin_name_uses_primary_provider_instead_of_registration_order() {
    use crate::config::profile_config::{
        IrConfig, IrProviderConfig, IrProviderRoleConfig, IrSendPolicyConfig,
    };

    let provider = |provider: &str, provider_key: &str, role| IrProviderConfig {
        provider: provider.to_string(),
        provider_key: provider_key.to_string(),
        base_url: "https://example.test/".to_string(),
        enabled: true,
        account_display_name: String::new(),
        account_id: String::new(),
        send_policy: IrSendPolicyConfig::default(),
        role,
        last_login_at: None,
        last_success_at: None,
    };
    let ir = IrConfig {
        primary_provider: "rian-ir".to_string(),
        providers: vec![
            provider("bmz", "bmz", IrProviderRoleConfig::SubmitOnly),
            provider("rian-ir", "rian-ir", IrProviderRoleConfig::Primary),
        ],
        ..IrConfig::default()
    };

    assert_eq!(result_ir_skin_name(&ir), Some("rianIR"));
}

#[test]
fn result_judge_rank_options_match_beatoraja_ranges() {
    for (rank, expected) in [
        (Some(0), Some(180)),
        (Some(34), Some(180)),
        (Some(1), Some(181)),
        (Some(59), Some(181)),
        (Some(2), Some(182)),
        (Some(84), Some(182)),
        (Some(3), Some(183)),
        (Some(109), Some(183)),
        (Some(4), Some(184)),
        (Some(110), Some(184)),
        (None, None),
    ] {
        let mut state = bmz_skin::LuaLoadRuntimeState::default();
        apply_decide_chart_lua_load_state(
            &mut state,
            &RenderSnapshot { judge_rank: rank, ..Default::default() },
        );
        assert_eq!(state.number_values[&400], rank.unwrap_or(i32::MIN));
        for op in 180..=184 {
            assert_eq!(state.option_values[&op], Some(op) == expected, "rank {rank:?}");
        }
    }
    assert_eq!(bmz_render::chart_graph::judge_rank_option_id(Some(9)), None);
}

#[test]
fn skin_video_source_runtime_visibility_follows_result_rank_op() {
    use bmz_render::skin::SkinDrawState;

    // ランク別 BG を op で出し分けるリザルトスキン構成 (Starseeker 相当)。
    let document: SkinDocument = serde_json::from_str(
            r#"
            {
                "type": 7,
                "source": [
                    { "id": "BG_A", "path": "BG/A/a.mp4" },
                    { "id": "BG_AAA", "path": "BG/AAA/aaa.mp4" }
                ],
                "image": [
                    { "id": "BG_A", "src": "BG_A", "x": 0, "y": 0, "w": 10, "h": 10 },
                    { "id": "BG_AAA", "src": "BG_AAA", "x": 0, "y": 0, "w": 10, "h": 10 }
                ],
                "destination": [
                    { "id": "BG_A", "op": [90, 302], "dst": [{ "x": 0, "y": 0, "w": 10, "h": 10 }] },
                    { "id": "BG_AAA", "op": [90, 300], "dst": [{ "x": 0, "y": 0, "w": 10, "h": 10 }] }
                ]
            }
            "#,
        )
        .unwrap();

    let make_source = |source_id: &str| {
        let gating = skin_video_source_gating(&document, source_id);
        ActiveSkinVideoSource {
            texture: SkinTextureId(0),
            path: PathBuf::new(),
            decoder: None,
            last_pts: None,
            loop_start_us: 0,
            options: Default::default(),
            poster: None,
            active: gating.active,
            gating_op_sets: gating.op_sets,
            enabled_options: document.enabled_options(),
            result_ranktime_ms: document.ranktime,
            failed: false,
        }
    };
    let bg_a = make_source("BG_A");
    let bg_aaa = make_source("BG_AAA");

    // ex_score / total_notes でランクが決まる。9/9 = AAA, 6/9 = A 付近。
    let aaa_state = SkinDrawState {
        result_failed: Some(false),
        ex_score: 18,
        total_notes: 9,
        ..SkinDrawState::default()
    };
    assert!(skin_video_source_runtime_visible(&bg_aaa, &aaa_state));
    assert!(!skin_video_source_runtime_visible(&bg_a, &aaa_state));

    // 13/18 = 72.2% は rank index 2 (= A), op 302 に対応する。
    let a_state = SkinDrawState {
        result_failed: Some(false),
        ex_score: 13,
        total_notes: 9,
        ..SkinDrawState::default()
    };
    assert!(skin_video_source_runtime_visible(&bg_a, &a_state));
    assert!(!skin_video_source_runtime_visible(&bg_aaa, &a_state));
}

#[test]
fn result_action_accepts_retry_and_leave_keys() {
    assert_eq!(
        result_action(PhysicalKey::Code(KeyCode::KeyR), ElementState::Pressed, false),
        Some(ResultAction::Retry)
    );
    assert_eq!(
        result_action(PhysicalKey::Code(KeyCode::Enter), ElementState::Pressed, false),
        Some(ResultAction::Leave)
    );
    assert_eq!(
        result_action(PhysicalKey::Code(KeyCode::Escape), ElementState::Pressed, false),
        Some(ResultAction::Leave)
    );
}

#[test]
fn result_action_rejects_releases_repeats_and_other_keys() {
    assert_eq!(
        result_action(PhysicalKey::Code(KeyCode::KeyR), ElementState::Released, false),
        None
    );
    assert_eq!(
        result_action(PhysicalKey::Code(KeyCode::Escape), ElementState::Pressed, true),
        None
    );
    assert_eq!(
        result_action(PhysicalKey::Code(KeyCode::Space), ElementState::Pressed, false),
        None
    );
}

#[test]
fn result_exit_skip_waits_for_animation_and_holds_final_frame_once() {
    let animation_duration = Duration::from_millis(1_000);
    let fadeout = Duration::from_millis(3_000);

    assert!(!result_exit_transition_ready(
        Duration::from_millis(999),
        fadeout,
        animation_duration,
        true,
        false,
    ));
    assert!(!result_exit_transition_ready(
        animation_duration,
        fadeout,
        animation_duration,
        true,
        false,
    ));
    assert!(result_exit_transition_ready(
        animation_duration,
        fadeout,
        animation_duration,
        true,
        true,
    ));
}

#[test]
fn result_exit_without_skip_still_waits_for_skin_fadeout() {
    let fadeout = Duration::from_millis(3_000);
    let animation_duration = Duration::from_millis(1_000);

    assert!(!result_exit_transition_ready(
        animation_duration,
        fadeout,
        animation_duration,
        false,
        false,
    ));
    assert!(result_exit_transition_ready(fadeout, fadeout, animation_duration, false, false,));
}

#[test]
fn lane_skips_result_exit_matches_1p_and_2p_requested_keys() {
    for lane in [
        Lane::Key1,
        Lane::Key3,
        Lane::Key5,
        Lane::Key7,
        Lane::Key8,
        Lane::Key10,
        Lane::Key12,
        Lane::Key14,
    ] {
        assert!(lane_skips_result_exit(lane), "{lane:?} should skip");
    }
    for lane in [
        Lane::Scratch,
        Lane::Key2,
        Lane::Key4,
        Lane::Key6,
        Lane::Key9,
        Lane::Key11,
        Lane::Key13,
        Lane::Scratch2,
    ] {
        assert!(!lane_skips_result_exit(lane), "{lane:?} should not skip");
    }
}

#[test]
fn result_exit_lanes_match_requested_mapping() {
    for lane in [Lane::Key1, Lane::Key3, Lane::Key5, Lane::Key7] {
        assert!(lane_starts_result_exit(lane), "{lane:?} should start result exit");
    }
    for lane in [Lane::Scratch, Lane::Key2, Lane::Key4, Lane::Key6] {
        assert!(!lane_starts_result_exit(lane), "{lane:?} should not start result exit");
    }
}

#[test]
fn result_gauge_graph_cycle_matches_beatoraja_order() {
    assert_eq!(cycle_result_gauge_graph_type(GaugeType::Normal as i32), GaugeType::Hard as i32);
    assert_eq!(cycle_result_gauge_graph_type(GaugeType::Hard as i32), GaugeType::ExHard as i32);
    assert_eq!(
        cycle_result_gauge_graph_type(GaugeType::Hazard as i32),
        GaugeType::AssistEasy as i32
    );
    assert_eq!(cycle_result_gauge_graph_type(GaugeType::Class as i32), GaugeType::ExClass as i32);
    assert_eq!(
        cycle_result_gauge_graph_type(GaugeType::ExHardClass as i32),
        GaugeType::Class as i32
    );
}

#[test]
fn result_gauge_graph_cycle_skips_gauges_the_course_did_not_record() {
    let points = |kinds: &[GaugeType]| {
        kinds
            .iter()
            .map(|&kind| bmz_render::snapshot::ResultGaugeGraphPoint {
                gauge_type: kind as i32,
                ..Default::default()
            })
            .collect::<Vec<_>>()
    };
    let next = |current: GaugeType, kinds: &[GaugeType]| {
        cycle_recorded_result_gauge_graph_type(current as i32, &points(kinds))
    };
    use GaugeType::{AssistEasy, Class, Easy, ExClass, ExHard, ExHardClass, Hard, Hazard, Normal};
    let grade = [Normal, Hard, Hazard];
    assert_eq!(next(Normal, &grade), Hard as i32);
    assert_eq!(next(Hard, &grade), Hazard as i32);
    assert_eq!(next(Hazard, &grade), Normal as i32);
    let other = [Easy, Normal, Hard, Hazard];
    assert_eq!(next(Hazard, &other), Easy as i32);
    assert_eq!(next(Easy, &other), Normal as i32);
    // From a gauge that was not recorded.
    assert_eq!(next(ExHard, &grade), Hazard as i32);
    assert_eq!(next(Class, &grade), Normal as i32);
    // Single songs and the class gauges of other rules cycle as before.
    let single = [AssistEasy, Easy, Normal, Hard, ExHard, Hazard];
    assert_eq!(next(Hard, &single), ExHard as i32);
    assert_eq!(next(ExHardClass, &[Class, ExClass, ExHardClass]), Class as i32);
    assert_eq!(next(Hard, &[]), ExHard as i32);
}

#[test]
fn result_skin_event_90_toggles_favorite_without_invisible_state() {
    assert_eq!(result_skin_click_action(345), Some(ResultSkinClickAction::ChangeScoringRule));
    assert_eq!(result_skin_click_action(89), Some(ResultSkinClickAction::ToggleFavoriteSong));
    assert_eq!(result_skin_click_action(90), Some(ResultSkinClickAction::ToggleFavoriteChart));
    assert_eq!(
        result_skin_click_action(SKIN_EVENT_DAILY_STATISTICS_RESET),
        Some(ResultSkinClickAction::ResetDailyStatistics)
    );
    assert_eq!(
        result_skin_click_action(SKIN_EVENT_RESULT_PANEL_IR),
        Some(ResultSkinClickAction::SetPanel(1))
    );
    assert_eq!(
        result_skin_click_action(SKIN_EVENT_IR_SCOPE_GLOBAL),
        Some(ResultSkinClickAction::SelectIrScope(
            crate::screens::result_ir::ResultRankingTab::Global
        ))
    );
    assert_eq!(
        result_skin_click_action(SKIN_EVENT_IR_SCOPE_RIVAL),
        Some(ResultSkinClickAction::SelectIrScope(
            crate::screens::result_ir::ResultRankingTab::SelfAndRivals
        ))
    );
    assert_eq!(
        result_skin_click_action(SKIN_EVENT_IR_SCOPE_TOGGLE),
        Some(ResultSkinClickAction::ToggleIrScope)
    );
    assert_eq!(result_skin_click_action(91), None);
}

#[test]
fn result_skin_replay_events_map_all_four_slots() {
    assert_eq!(result_skin_click_action(19), Some(ResultSkinClickAction::SaveReplay(0)));
    assert_eq!(result_skin_click_action(316), Some(ResultSkinClickAction::SaveReplay(1)));
    assert_eq!(result_skin_click_action(317), Some(ResultSkinClickAction::SaveReplay(2)));
    assert_eq!(result_skin_click_action(318), Some(ResultSkinClickAction::SaveReplay(3)));
    assert_eq!(result_skin_click_action(319), None);
}

#[test]
fn result_panel_toggle_requires_supported_skin_and_ir() {
    assert_eq!(toggled_result_panel(1, true, true), Some(2));
    assert_eq!(toggled_result_panel(2, true, true), Some(1));
    assert_eq!(toggled_result_panel(0, true, true), None);
    assert_eq!(toggled_result_panel(1, false, true), None);
    assert_eq!(toggled_result_panel(1, true, false), None);
}

#[test]
fn native_result_panel_input_modes() {
    use bmz_render::skin::{ResultPanelArrows, ResultPanelConfig};
    for kind in [7, 15] {
        let document: SkinDocument =
            serde_json::from_value(serde_json::json!({"type":kind, "resultPanel":{}})).unwrap();
        assert!(result_panel_supported(&document));
        let config = document.result_panel.unwrap();
        assert_eq!(config, ResultPanelConfig::default());
        let e2 = resolve_named(&default_select_keys(), "Button10");
        assert_eq!(result_panel_action(&e2, config), Some(ResultSkinClickAction::TogglePanel));
        assert_eq!(
            result_panel_action(
                &e2,
                ResultPanelConfig { toggle: bmz_render::skin::ResultPanelToggle::None, ..config }
            ),
            None
        );
        assert_eq!(resolved_result_panel(0, config, true), 2);
        let ranking =
            ResultPanelConfig { default: bmz_render::skin::ResultPanelDefault::Ranking, ..config };
        assert_eq!(resolved_result_panel(0, ranking, true), 1);
        assert_eq!(resolved_result_panel(0, ranking, false), 2);
        let offline = resolved_result_panel(1, ranking, false);
        assert_eq!(offline, 2);
        assert_eq!(resolved_result_panel(offline, ranking, true), 2);
        for (key, panel) in [("ArrowLeft", 2), ("ArrowRight", 1)] {
            let key = resolve_named(&default_select_keys(), key);
            assert_eq!(
                result_panel_action(&key, config),
                Some(ResultSkinClickAction::SetPanel(panel))
            );
            assert_eq!(
                result_panel_action(
                    &key,
                    ResultPanelConfig { arrows: ResultPanelArrows::Toggle, ..config }
                ),
                Some(ResultSkinClickAction::TogglePanel)
            );
            assert_eq!(
                result_panel_action(
                    &key,
                    ResultPanelConfig { arrows: ResultPanelArrows::None, ..config }
                ),
                None
            );
        }
    }
}

#[test]
fn result_panel_arrow_keys_match_luxe_flat_direction() {
    assert_eq!(
        result_panel_for_control(&resolve_named(&default_select_keys(), "ArrowLeft")),
        Some(2)
    );
    assert_eq!(
        result_panel_for_control(&resolve_named(&default_select_keys(), "ArrowRight")),
        Some(1)
    );
    assert_eq!(result_panel_for_control(&resolve_named(&default_select_keys(), "ArrowUp")), None);
}

#[test]
fn result_panel_support_requires_default_and_compiled_or_lua_draw_gate() {
    let document: SkinDocument = serde_json::from_value(serde_json::json!({
        "type": 7,
        "resultPanelDefault": 2,
        "destination": [{
            "id": "panel",
            "draw": "result_panel(2)",
            "dst": [{"x": 0, "y": 0, "w": 1, "h": 1}]
        }]
    }))
    .unwrap();
    assert!(result_panel_supported(&document));

    let mut compat = document.clone();
    let DestinationListEntry::Single(destination) = &mut compat.destination[0] else {
        panic!("single destination");
    };
    destination.draw = "bmz:lua_draw_callback:0".into();
    assert!(result_panel_supported(&compat));
    compat.result_panel_default = None;
    assert!(!result_panel_supported(&compat));

    let without_gate: SkinDocument = serde_json::from_value(serde_json::json!({
        "type": 7,
        "resultPanelDefault": 2,
        "destination": []
    }))
    .unwrap();
    assert!(!result_panel_supported(&without_gate));
}

#[test]
fn result_ir_scroll_supports_panel_and_always_visible_skins() {
    let always_visible: SkinDocument = serde_json::from_value(serde_json::json!({
        "type": 7,
        "slider": [{"id": "ir", "type": 8}]
    }))
    .unwrap();
    assert!(result_ir_scroll_supported(&always_visible, 0));

    let panel: SkinDocument = serde_json::from_value(serde_json::json!({
        "type": 7,
        "resultPanelDefault": 2,
        "slider": [{"id": "ir", "type": 8}],
        "destination": [{
            "id": "ir",
            "draw": "result_panel(1)",
            "dst": [{"x": 0, "y": 0, "w": 1, "h": 1}]
        }]
    }))
    .unwrap();
    assert!(result_ir_scroll_supported(&panel, 1));
    assert!(!result_ir_scroll_supported(&panel, 2));

    let without_slider: SkinDocument =
        serde_json::from_value(serde_json::json!({"type": 7})).unwrap();
    assert!(!result_ir_scroll_supported(&without_slider, 0));
}

#[test]
fn result_ir_scroll_controls_match_select_navigation() {
    let keys = default_select_keys();
    assert_eq!(result_ir_scroll_rows_for_control(&resolve_named(&keys, "ArrowUp")), Some(-1));
    assert_eq!(result_ir_scroll_rows_for_control(&resolve_named(&keys, "ArrowDown")), Some(1));
    assert_eq!(result_ir_scroll_rows_for_control(&resolve_named(&keys, "DPadUp")), None);
    assert_eq!(result_ir_scroll_rows_for_control(&resolve_named(&keys, "DPadDown")), None);
    assert_eq!(result_ir_scroll_rows_for_control(&resolve_named(&keys, "Axis1+")), Some(-1));
    assert_eq!(result_ir_scroll_rows_for_control(&resolve_named(&keys, "Axis1-")), Some(1));
    assert_eq!(result_ir_scroll_rows_for_control(&resolve_named(&keys, "Button1")), None);
}

#[test]
fn result_action_resolves_from_held_lanes() {
    // beatoraja 準拠: Key5 のみ → 別配置 (REPLAY_DIFFERENT)。
    assert_eq!(result_action_for_held_lanes(true, false), Some(ResultRetryMode::DifferentArrange));
    // Key7 のみ → 同配置 (REPLAY_SAME)。
    assert_eq!(result_action_for_held_lanes(false, true), Some(ResultRetryMode::SameArrange));
    // 両押し → 同配置 (ユーザー仕様)。
    assert_eq!(result_action_for_held_lanes(true, true), Some(ResultRetryMode::SameArrange));
    // どちらも非押下 → 選曲へ戻る。
    assert_eq!(result_action_for_held_lanes(false, false), None);
}

#[test]
fn result_exit_audio_gain_uses_shorter_skin_fadeout() {
    let fadeout = Duration::from_millis(600);

    assert_eq!(result_exit_audio_gain(Duration::ZERO, fadeout), 1.0);
    assert!((result_exit_audio_gain(Duration::from_millis(300), fadeout) - 0.5).abs() < 0.001);
    assert_eq!(result_exit_audio_gain(fadeout, fadeout), 0.0);
}

#[test]
fn result_exit_audio_gain_caps_long_skin_fadeout() {
    let fadeout = Duration::from_millis(3_000);

    assert!((result_exit_audio_gain(Duration::from_millis(750), fadeout) - 0.5).abs() < 0.001);
    assert_eq!(result_exit_audio_gain(RESULT_EXIT_AUDIO_FADE, fadeout), 0.0);
}

#[test]
fn result_exit_audio_gain_is_zero_for_zero_fadeout() {
    assert_eq!(result_exit_audio_gain(Duration::ZERO, Duration::ZERO), 0.0);
}

#[test]
fn result_exit_cleanup_only_targets_result_sounds() {
    use crate::system_sound::SoundType;

    let sounds = result_exit_system_sounds();

    assert!(sounds.contains(&SoundType::ResultClear));
    assert!(sounds.contains(&SoundType::ResultFail));
    assert!(sounds.contains(&SoundType::ResultA));
    assert!(sounds.contains(&SoundType::ResultAA));
    assert!(sounds.contains(&SoundType::ResultAAA));
    assert!(sounds.contains(&SoundType::ResultClose));
    assert!(sounds.contains(&SoundType::CourseClear));
    assert!(sounds.contains(&SoundType::CourseFail));
    assert!(sounds.contains(&SoundType::CourseClose));
    for bgm in SoundType::RESULT_BGMS {
        assert!(sounds.contains(&bgm));
    }
    assert!(!sounds.contains(&SoundType::Select));
    assert!(!sounds.contains(&SoundType::Decide));
    assert!(!sounds.contains(&SoundType::OptionChange));
    assert!(!sounds.contains(&SoundType::Landmine));
}

#[test]
fn result_entry_sound_uses_fail_for_failed_play() {
    use crate::system_sound::SoundType;

    assert_eq!(result_entry_sound_for_clear(ClearType::Failed), SoundType::ResultFail);
    assert_eq!(result_entry_sound_for_clear(ClearType::Normal), SoundType::ResultClear);
    assert_eq!(course_result_entry_sound_for_clear(ClearType::Failed), SoundType::CourseFail);
    assert_eq!(course_result_entry_sound_for_clear(ClearType::Normal), SoundType::CourseClear);
}

#[test]
fn result_bgm_selection_matches_display_rank_and_never_plays_clear_on_failed() {
    use crate::system_sound::SoundType;

    let available = |sound| SoundType::RESULT_BGMS.contains(&sound);
    for (score, expected) in [
        (900, SoundType::ResultBgmAAA),
        (800, SoundType::ResultBgmAAA),
        (799, SoundType::ResultBgmAA),
        (700, SoundType::ResultBgmAA),
        (699, SoundType::ResultBgmA),
        (600, SoundType::ResultBgmA),
        (599, SoundType::ResultBgmClear),
        (0, SoundType::ResultBgmClear),
    ] {
        assert_eq!(
            result_entry_sound_for_result(ClearType::Normal, score, 450, available),
            expected
        );
    }
    assert_eq!(
        result_entry_sound_for_result(ClearType::Failed, 900, 450, available),
        SoundType::ResultBgmFail
    );
    assert_eq!(
        result_entry_sound_for_result(ClearType::NoPlay, 900, 450, available),
        SoundType::ResultClear
    );
    assert_eq!(
        result_entry_sound_for_result(ClearType::Normal, 0, 0, available),
        SoundType::ResultBgmClear
    );
}

#[test]
fn missing_result_bgm_uses_generic_bgm_then_legacy_se_without_rank_downgrade() {
    use crate::system_sound::SoundType;

    let generic_and_aa =
        |sound| [SoundType::ResultBgmClear, SoundType::ResultBgmAA].contains(&sound);
    assert_eq!(
        result_entry_sound_for_result(ClearType::Normal, 900, 450, generic_and_aa),
        SoundType::ResultBgmClear
    );
    assert_eq!(
        result_entry_sound_for_result(ClearType::Failed, 900, 450, generic_and_aa),
        SoundType::ResultFail
    );
    assert_eq!(
        result_entry_sound_for_result(ClearType::Normal, 900, 450, |sound| sound
            == SoundType::ResultBgmAA),
        SoundType::ResultClear
    );
    assert_eq!(
        result_entry_sound_for_result(ClearType::Normal, 600, 450, |_| false),
        SoundType::ResultClear
    );
}

#[test]
fn applied_soundset_is_kept_after_select_and_result_bgms_stop_on_every_scene_entry() {
    use crate::system_sound::SoundType;

    for scene in
        [AppSceneKind::Select, AppSceneKind::Decide, AppSceneKind::Play, AppSceneKind::Result]
    {
        assert!(should_apply_system_sound_load(scene, false));
        assert_eq!(should_apply_system_sound_load(scene, true), scene == AppSceneKind::Select);
        let targets = system_bgm_stop_targets_on_scene_enter(scene);
        for sound in SoundType::RESULT_BGMS {
            assert!(targets.contains(&sound));
        }
        assert!(!targets.contains(&SoundType::Scratch));
    }
}

#[test]
fn normalization_results_apply_in_play_while_set_replacements_wait_for_select() {
    for scene in
        [AppSceneKind::Select, AppSceneKind::Decide, AppSceneKind::Play, AppSceneKind::Result]
    {
        assert!(should_apply_system_sound_result(scene, true, true));
        assert_eq!(
            should_apply_system_sound_result(scene, true, false),
            scene == AppSceneKind::Select
        );
    }
}

#[test]
fn rank_se_is_used_only_after_result_bgms_and_never_downgrades_rank() {
    use crate::system_sound::SoundType;

    for (score, se) in
        [(800, SoundType::ResultAAA), (700, SoundType::ResultAA), (600, SoundType::ResultA)]
    {
        assert_eq!(
            result_entry_sound_for_result(ClearType::Normal, score, 450, |sound| sound == se),
            se
        );
        assert_eq!(
            result_entry_sound_for_result(ClearType::Normal, score, 450, |sound| {
                sound == se || sound == SoundType::ResultBgmClear
            }),
            SoundType::ResultBgmClear
        );
        assert_eq!(
            result_entry_sound_for_result(ClearType::Failed, score, 450, |sound| sound == se),
            SoundType::ResultFail
        );
    }
    assert_eq!(
        result_entry_sound_for_result(ClearType::Normal, 800, 450, |sound| {
            [SoundType::ResultA, SoundType::ResultAA].contains(&sound)
        }),
        SoundType::ResultClear
    );
    assert_eq!(
        result_entry_sound_for_result(ClearType::Normal, 0, 0, |_| true),
        SoundType::ResultBgmClear
    );
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "requires a Windows audio output and its own Winit event loop"]
fn queued_viewer_seek_survives_natural_end_but_yields_to_exit() {
    use bmz_chart::model::{BgaAssetId, BgaAssetKind, BgaAssetRef, BgaEvent, BgaEventKind};
    use bmz_core::time::ChartTick;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut boot, path, _) = super::boot_chart::registered_charts(&data);
    boot.app_config.input.gamepad_enabled = false;
    boot.profile_config.play.bga = crate::config::profile_config::BgaModeConfig::On;
    let id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let prepared = crate::screens::play_start::prepare_play_session_for_chart_with_winit_input(
        &boot.library_db,
        &boot.app_config,
        &boot.profile_config,
        id,
        Default::default(),
    )
    .unwrap();
    let runtime = AudioRuntime::open(&boot.app_config.audio).unwrap();
    let mut started = open_prepared_winit_play_session(&boot.score_db, &runtime, prepared).unwrap();
    let late_bga = BgaAssetId(1);
    started.running.gameplay.configure_prepared(|session| {
        let chart = Arc::make_mut(&mut session.chart);
        chart.metadata.has_bga = true;
        chart.bga_assets.push(BgaAssetRef {
            id: late_bga,
            path: PathBuf::from("late.png"),
            kind: BgaAssetKind::Static,
        });
        chart.bga_events.push(BgaEvent {
            tick: ChartTick(0),
            time: TimeUs(0),
            asset: Some(late_bga),
            kind: BgaEventKind::Base,
        });
    });
    // The seek source was captured before the test added the BGA event.
    started.running.seek_chart = Arc::clone(&started.running.session.chart);
    started.running.render_snapshot_cache =
        crate::screens::play_snapshot::PlayRenderSnapshotCache::from_chart(
            &started.running.session.chart,
        );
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
    app.play.active_play = Some(started);
    let generation = |app: &WinitApp| app.play.active_play.as_ref().unwrap().input.generation();
    let wheel_back = MouseScrollDelta::LineDelta(0.0, -1.0);
    let initial_generation = generation(&app);
    let natural_end =
        || result_play_ending(Instant::now(), false, false, PlayEndingCompletion::ViewerWait);

    app.integrations.applied_obs_config.rules = Some(vec![]);
    app.notify_obs_scene(AppSceneKind::Play);
    assert!(app.route_viewer_mouse_wheel(wheel_back));
    assert_eq!(generation(&app), initial_generation);
    app.play.play_ending = Some(natural_end());
    app.advance_play_ending();
    assert!(!app.viewer_waiting);
    assert_eq!(app.integrations.last_obs_event_key, None);
    app.notify_obs_scene(AppSceneKind::Play);
    assert!(app.play.play_ending.is_none());
    let seek_generation = generation(&app);
    assert_ne!(seek_generation, initial_generation);

    app.viewer_paused = true;
    let paused_elapsed = TimeUs(1_000_000);
    let paused_ready = Some(TimeUs(750_000));
    app.viewer_paused_play_elapsed = Some(paused_elapsed);
    app.play.last_play_snapshot = Some(RenderSnapshot {
        ex_score: 42,
        ready_elapsed_time: paused_ready,
        bga_base: Some(crate::screens::play_snapshot::display_bga_frame(
            bmz_chart::model::BgaAssetId(3),
            1,
            1,
        )),
        ..Default::default()
    });
    assert!(app.route_viewer_mouse_wheel(wheel_back));
    assert!(app.apply_pending_viewer_seek(true));
    let seek_generation = generation(&app);
    assert_eq!(app.integrations.last_obs_event_key, Some(crate::obs::ObsEventKey::Play));
    let seek_time = app.play.last_play_snapshot.as_ref().unwrap().time;
    assert!(app.play.last_play_snapshot.as_ref().unwrap().bga_base.is_none());
    let displayed = crate::screens::play_snapshot::display_bga_frame(late_bga, 32, 16);
    app.play.active_play.as_mut().unwrap().running.bga_frames.insert(late_bga, displayed);
    for _ in 0..2 {
        app.consume_active_play();
        let snapshot = app.play.last_play_snapshot.as_ref().unwrap();
        assert!(app.viewer_paused);
        assert_eq!(snapshot.time, seek_time);
        assert_eq!(snapshot.play_elapsed_time, paused_elapsed);
        assert_eq!(snapshot.ready_elapsed_time, paused_ready);
        assert_eq!(snapshot.ex_score, 0);
        let bga = snapshot.bga_base.unwrap();
        assert_eq!((bga.texture_id, bga.width), (displayed.texture_id, 32.0));
    }

    assert!(app.route_viewer_mouse_wheel(wheel_back));
    app.play.play_ending = Some(natural_end());
    assert!(app.begin_viewer_exit_transition("test exit"));
    app.apply_pending_viewer_seek(true);
    assert_eq!(generation(&app), seek_generation);
    assert_eq!(app.play.play_ending.as_ref().unwrap().completion, PlayEndingCompletion::ViewerExit);

    // An external stop interrupts the exit fade before its normal end notification.
    crate::app::integrations::clear_obs_notice_log();
    app.run_viewer_command(crate::viewer_ipc::ViewerCommand::Stop);
    app.run_viewer_command(crate::viewer_ipc::ViewerCommand::Stop);
    assert_eq!(crate::app::integrations::obs_notice_log(), ["play_ended"]);
    assert!(app.viewer_waiting);
    assert!(app.play.play_ending.is_none());
    assert!(app.route_viewer_mouse_wheel(wheel_back));
    assert!(app.apply_pending_viewer_seek(true));
    assert!(!app.viewer_waiting);
    assert_eq!(app.integrations.last_obs_event_key, None);
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "requires a Windows audio output and its own Winit event loop"]
fn terminal_play_applies_pending_seek_unless_explicitly_ended_or_restart_fails() {
    use bmz_gameplay::session::{PlayEndRequest, PlayState, advance_session_frame};
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut boot, path, _) = super::boot_chart::registered_charts(&data);
    boot.profile_config.play.playback_seek_controls = true;
    boot.app_config.input.gamepad_enabled = false;
    let id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let audio = AudioRuntime::open(&boot.app_config.audio).unwrap();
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
    let start_play = |app: &mut WinitApp, replay: bool| {
        let prepared = crate::screens::play_start::prepare_play_session_for_chart_with_winit_input(
            &app.boot.library_db,
            &app.boot.app_config,
            &app.boot.profile_config,
            id,
            PlayStartOptions {
                autoplay: !replay,
                replay_player: replay.then(Default::default),
                ..Default::default()
            },
        )
        .unwrap();
        let mut started =
            open_prepared_winit_play_session(&app.boot.score_db, &audio, prepared).unwrap();
        started.running.gameplay.configure_prepared(|session| {
            let note = session.chart.lane_notes.iter().flatten().next().unwrap().time;
            session.audio_clock.pause_at(note);
            advance_session_frame(session, &mut bmz_audio::queue::ScheduledSoundQueue::new());
            assert_eq!(session.state, PlayState::Playing);
            session.audio_clock.running = true;
        });
        started.running.start_gameplay_runtime(None, 0).unwrap();
        app.play.active_play = Some(started);
        app.viewer_waiting = false;
        app.play.play_ready_sound_started_at = Some(Instant::now());
    };
    let generation = |app: &WinitApp| app.play.active_play.as_ref().unwrap().input.generation();
    let wheel_back = MouseScrollDelta::LineDelta(0.0, -1.0);
    let consume_until_seek_or_end = |app: &mut WinitApp, original| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while generation(app) == original && app.play.play_ending.is_none() {
            app.consume_active_play();
            assert!(Instant::now() < deadline, "play did not seek or end");
            std::thread::yield_now();
        }
    };
    for (viewer, skip_result, folder, replay, fail_seek) in [
        (true, false, false, false, false),
        (true, true, false, false, false),
        (false, false, false, false, false),
        (false, false, false, true, false),
        (false, false, true, false, false),
        (false, false, false, false, true),
    ] {
        app.viewer_mode = viewer;
        app.skip_result = skip_result;
        app.select.autoplay_folder =
            folder.then(|| AutoplayFolderSession { chart_ids: vec![id], next_index: 0 });
        start_play(&mut app, replay);
        let original = generation(&app);
        assert!(app.route_viewer_mouse_wheel(wheel_back));
        let active = app.play.active_play.as_mut().unwrap();
        if fail_seek {
            // The replacement batch requires at least two command slots.
            active.running.audio.engine = bmz_audio::command::AudioEngineHandle::with_capacity(
                bmz_audio::engine::AudioEngine::new(48_000),
                1,
            );
        }
        assert!(active.running.gameplay.edit(|session| {
            session.audio_clock.pause_at(TimeUs(20_000_000));
            session.audio_clock.running = true;
        }));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !matches!(
            active.running.gameplay.session.state,
            PlayState::Finished | PlayState::Failed
        ) {
            active.running.gameplay.poll();
            assert!(Instant::now() < deadline, "terminal frame was not published");
            std::thread::yield_now();
        }
        app.play.last_play_snapshot = Some(RenderSnapshot { ex_score: 123, ..Default::default() });
        app.consume_active_play();
        if fail_seek {
            assert_eq!(generation(&app), original);
            assert_eq!(
                app.play.play_ending.take().unwrap().completion,
                PlayEndingCompletion::Result
            );
            assert!(app.play.active_play.as_ref().unwrap().running.gameplay.result.is_some());
        } else {
            assert_ne!(generation(&app), original);
            assert!(app.play.play_ending.is_none());
            assert_ne!(app.play.last_play_snapshot.as_ref().unwrap().ex_score, 123);
        }
    }

    app.viewer_mode = true;
    start_play(&mut app, false);
    let original = generation(&app);
    assert!(app.route_viewer_mouse_wheel(wheel_back));
    let start = app.test_input(&PhysicalControl::KeyboardKey("Q".into()), true, false);
    assert!(app.begin_play_fadeout_after_final_notes_control(&start));
    assert!(!app.apply_pending_viewer_seek(true));
    consume_until_seek_or_end(&mut app, original);
    assert_eq!(generation(&app), original);
    assert_eq!(app.play.play_ending.as_ref().unwrap().completion, PlayEndingCompletion::ViewerWait);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.viewer_waiting {
        app.advance_play_ending();
        assert!(Instant::now() < deadline, "explicit finish did not enter wait");
        std::thread::yield_now();
    }
    assert!(app.route_viewer_mouse_wheel(wheel_back));
    assert!(app.apply_pending_viewer_seek(true));
    assert_ne!(generation(&app), original);

    app.viewer_mode = false;
    start_play(&mut app, false);
    let active = app.play.active_play.as_ref().unwrap();
    assert!(active.running.gameplay.final_notes_processed());
    assert!(active.running.gameplay.request_play_end(PlayEndRequest::ManualStop));
    let deadline = Instant::now() + Duration::from_secs(5);
    while active.running.gameplay.end_request_active() {
        assert!(Instant::now() < deadline, "manual stop was not processed");
        std::thread::yield_now();
    }
    let original = generation(&app);
    assert!(app.route_viewer_mouse_wheel(wheel_back));
    assert!(app.apply_pending_viewer_seek(true));
    assert_ne!(generation(&app), original);

    start_play(&mut app, true);
    let original = generation(&app);
    let active = app.play.active_play.as_mut().unwrap();
    assert!(!active.running.gameplay.final_notes_processed());
    assert!(active.running.gameplay.request_play_end(PlayEndRequest::ManualStop));
    let deadline = Instant::now() + Duration::from_secs(5);
    while active.running.gameplay.session.state != PlayState::Failed {
        active.running.gameplay.poll();
        assert!(Instant::now() < deadline, "manual stop was not accepted");
        std::thread::yield_now();
    }
    assert!(app.route_viewer_mouse_wheel(wheel_back));
    assert!(!app.apply_pending_viewer_seek(true));
    assert_eq!(generation(&app), original);

    app.viewer_mode = true;
    start_play(&mut app, false);
    app.play.active_play.as_mut().unwrap().running.audio.engine =
        bmz_audio::command::AudioEngineHandle::with_capacity(
            bmz_audio::engine::AudioEngine::new(48_000),
            1,
        );
    assert!(app.route_viewer_mouse_wheel(wheel_back));
    assert!(!app.apply_pending_viewer_seek(true));
    assert!(app.viewer_waiting);
    assert!(app.play.active_play.is_none());
    assert!(app.begin_viewer_exit_transition("exit after failed seek"));
    assert_eq!(app.play.play_ending.as_ref().unwrap().completion, PlayEndingCompletion::ViewerExit);
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "requires a Windows audio output and its own Winit event loop"]
fn requested_fade_starts_while_the_score_database_is_locked() {
    use bmz_gameplay::session::{PlayState, advance_session_frame};
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut boot, path, _) = super::boot_chart::registered_charts(&data);
    boot.app_config.input.gamepad_enabled = false;
    let id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let prepared = crate::screens::play_start::prepare_play_session_for_chart_with_winit_input(
        &boot.library_db,
        &boot.app_config,
        &boot.profile_config,
        id,
        Default::default(),
    )
    .unwrap();
    let runtime = AudioRuntime::open(&boot.app_config.audio).unwrap();
    let mut started = open_prepared_winit_play_session(&boot.score_db, &runtime, prepared).unwrap();
    // Resolve the single tap at a fixed chart time, before natural score settlement.
    started.running.gameplay.configure_prepared(|session| {
        let time = session.chart.lane_notes.iter().flatten().next().unwrap().time;
        session.audio_clock.pause_at(time);
        session.autoplay = Some(Default::default());
        advance_session_frame(session, &mut bmz_audio::queue::ScheduledSoundQueue::new());
        session.autoplay = None;
        assert_eq!(session.state, PlayState::Playing);
        assert!(session.judge.is_exhausted(&session.chart));
        assert_eq!(session.scoring_closed_at, None);
        session.audio_clock.running = true;
    });
    started.running.start_gameplay_runtime(None, 0).unwrap();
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
    app.play.active_play = Some(started);
    app.play.play_ready_sound_started_at = Some(Instant::now());
    let lock = rusqlite::Connection::open(&app.boot.profile_paths.score_db).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let exit = app.test_input(&PhysicalControl::KeyboardKey("Q".into()), true, false);
    assert!(app.begin_play_fadeout_after_final_notes_control(&exit));
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.play.play_ending.is_none() {
        app.consume_active_play();
        assert!(Instant::now() < deadline, "fade waited for the score database");
        std::thread::yield_now();
    }
    assert!(app.play.play_ending.as_ref().unwrap().fadeout_started_at.is_some());
    assert!(app.play.active_play.as_ref().unwrap().running.pending_finished.is_some());
    app.finish_play_ending();
    assert!(app.play.play_ending.is_some());
    assert!(app.result.finished_play.is_none());
    lock.execute_batch("ROLLBACK").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.play.play_ending.is_some() {
        app.finish_play_ending();
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(app.result.finished_play.is_some());
    assert_eq!(app.boot.score_db.recent_history(2, 0).unwrap().len(), 1);
}

#[cfg(target_os = "windows")]
#[tokio::test]
#[ignore = "requires Windows audio output, offscreen rendering and an isolated Winit event loop"]
async fn late_ir_effective_target_reaches_play_and_result_after_score_settlement() {
    use crate::bootstrap::profile_tests::local_rival;
    use crate::screens::result_ir::{ResultIrRanking, ResultIrRankingEntry};
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let (mut boot, path, _) = super::boot_chart::registered_charts(&data);
    boot.app_config.input.gamepad_enabled = false;
    let mut provider = crate::config::profile_config::IrProviderConfig::bmz_ir();
    provider.provider_key = provider.provider.clone();
    provider.enabled = true;
    provider.base_url = "http://localhost:0".to_string();
    boot.profile_config.ir.primary_provider = provider.provider.clone();
    boot.profile_config.ir.providers = vec![provider];
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let audio = AudioRuntime::open(&boot.app_config.audio).unwrap();
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions::default(),
        Instant::now(),
        Some(audio.clone()),
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        maintenance_tx,
        None,
    )
    .unwrap();
    let mut options =
        PlayStartOptions { target: TargetOption::RivalIndex(1), ..Default::default() };
    app.resolve_play_target_from_cache(chart_id, &mut options);
    let missing_rival = options.resolved_target.as_ref().unwrap();
    assert_eq!((missing_rival.display_name(), missing_rival.ex_score), ("NO RIVAL", 0));

    app.boot.profile_config.rival.entries.push(local_rival("alice", "Alice"));
    app.resolve_play_target_from_cache(chart_id, &mut options);
    let unplayed_rival = options.resolved_target.as_ref().unwrap();
    assert_eq!((unplayed_rival.display_name(), unplayed_rival.ex_score), ("NO DATA", 0));

    let prepared = crate::screens::play_start::prepare_play_session_for_chart_with_winit_input(
        &app.boot.library_db,
        &app.boot.app_config,
        &app.boot.profile_config,
        chart_id,
        PlayStartOptions { target: TargetOption::IrTop, ..Default::default() },
    )
    .unwrap();
    let chart_sha256 = prepared.prepared.score_key.chart_sha256;
    let sha = hash_to_hex(&chart_sha256);
    let started = open_prepared_winit_play_session(&app.boot.score_db, &audio, prepared).unwrap();
    app.play.last_started_chart_id = Some(chart_id);
    app.install_active_play(chart_id, started);
    app.refresh_play_target_from_source();
    let play = app.play.last_play_snapshot.as_ref().unwrap();
    assert_eq!(play.target_ex_score, Some(0));
    assert_eq!(play.effective_target_name.as_deref(), Some("NO DATA"));

    let mut settled = debug_boot_finished_play_session();
    settled.result.chart_sha256 = chart_sha256;
    settled.summary.apply_effective_target(None);
    settled.summary.target = TargetOption::IrTop;
    app.play.play_ending = Some(PlayEndingTransition {
        finished: Some(settled),
        ..result_play_ending(Instant::now(), false, false, PlayEndingCompletion::Result)
    });
    let mut ranking = ResultIrRanking {
        all_rules: None,
        scope: crate::ir::types::IrRankingScope::Global,
        entries: vec![ResultIrRankingEntry {
            origin: None,
            rank: 1,
            player_name: String::new(),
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
    };
    app.select.select_ir.cache_result_global_ranking(&sha, &ranking);
    app.refresh_play_target_from_source();
    app.update_play_ending_snapshot();
    let play = app.play.last_play_snapshot.as_ref().unwrap();
    assert_eq!(play.target_ex_score, Some(2));
    assert_eq!(play.effective_target_name.as_deref(), Some("YOU"));

    ranking.entries[0].player_name = "Another player".into();
    app.select.select_ir.cache_result_global_ranking(&sha, &ranking);
    app.refresh_play_target_from_source();
    assert_eq!(
        app.play.last_play_snapshot.as_ref().unwrap().effective_target_name.as_deref(),
        Some("YOU")
    );

    app.finish_play_ending();
    let AppSceneSnapshot::Result(result) = app.scene_snapshot() else {
        panic!("expected Result after the Play ending");
    };
    assert_eq!(result.target_ex_score, Some(2));
    assert_eq!(result.effective_target_name.as_deref(), Some("YOU"));
    let state = app.result_lua_runtime_state(ResultSkinSlot::Normal, false, None);
    assert_eq!(state.text_values[&3], "IR TOP");
    assert_eq!(state.text_values[&1], "YOU");

    // Use the same chart again with a registered rival who has no score.
    let skin_dir = data.paths.data_dir.join("skins");
    std::fs::create_dir_all(&skin_dir).unwrap();
    let skin_path = skin_dir.join("retry.luaskin");
    std::fs::write(
        &skin_path,
        r#"return {type=0,text={{id="target",constantText=require("main_state").text(1)}}}"#,
    )
    .unwrap();
    app.boot.profile_config.skin.play5 = skin_path.to_string_lossy().into_owned();
    app.boot.profile_config.skin.play7 = skin_path.to_string_lossy().into_owned();
    app.renderer
        .attach_offscreen(bmz_render::renderer::SurfaceSize { width: 32, height: 32 })
        .unwrap();
    app.skin.default_skin_manifest = Some(bmz_render::skin::default_skin_manifest());
    app.select.target_option = TargetOption::RivalIndex(1);
    assert!(app.play.play_media_cache.is_some());
    app.retry_last_chart_with_mode(ResultRetryMode::SameArrange);
    assert_retry_target(&mut app);
    app.quick_retry_active_play(ResultRetryMode::SameArrange);
    assert_retry_target(&mut app);

    fn assert_retry_target(app: &mut WinitApp) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.play.active_play.is_none() {
            assert!(Instant::now() < deadline, "retry did not install its play session");
            app.drain_pending_skins();
            app.poll_scene_skin_entries();
            app.poll_play_preload();
            std::thread::sleep(Duration::from_millis(1));
        }
        let request = app.skin.skin_pipeline.screen_request(SkinKind::Play).unwrap();
        assert_eq!(app.skin.skin_pipeline.load_error(&request.path), None);
        assert_eq!(app.renderer.play_skin_document().unwrap().text[0].constant_text, "NO DATA");
        let snapshot = app.play.last_play_snapshot.as_ref().unwrap();
        assert_eq!(snapshot.target_ex_score, Some(0));
        assert_eq!(snapshot.effective_target_name.as_deref(), Some("NO DATA"));
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn isolated_result_app(
    event_loop: &EventLoop<AppUserEvent>,
    data: &crate::bootstrap::profile_tests::ProfileTestDir,
) -> Box<WinitApp> {
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    WinitApp::new(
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
    .unwrap()
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates an isolated Winit event loop; run alone"]
fn result_refresh_queues_uppercase_lua_skin_when_recorded_cb_changes() {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut app = isolated_result_app(&event_loop, &data);
    app.skin.skin_pipeline.shutdown_workers();
    *app.skin.skin_pipeline = SkinPipelineRuntime::new();
    let root = data.paths.data_dir.join("skins");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("result.LUASKIN");
    std::fs::write(&path, r#"return {type = 7, scene = require("main_state").number(427)}"#)
        .unwrap();
    app.boot.profile_config.skin.result = "data:skins/result.LUASKIN".into();
    let finished = debug_boot_finished_play_session();
    let cb = finished.displayed_summary().cb as i32;
    app.result.finished_play = Some(finished);
    let slot = ResultSkinSlot::Normal;
    let mut previous = app.result_lua_runtime_state(slot, false, None);
    previous.number_values.insert(427, cb - 1);
    let decoded = crate::skin_loader::decode_beatoraja_skin_with_options_and_runtime_state(
        &path,
        SkinKind::Result,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &previous,
    )
    .unwrap();
    app.skin.skin_pipeline.install_result_load_dependencies(decoded.load_dependencies, false);
    app.skin.last_result_skin_signature = Some(Box::new(result_skin_signature_for_config(
        &app.boot.profile_config.skin,
        slot,
        previous,
    )));
    app.refresh_result_skin_load_numbers();
    let request = app.skin.skin_pipeline.screen_request(SkinKind::Result).unwrap();
    assert_eq!(request.runtime_state.number_values[&427], cb);
    assert_eq!(app.skin.skin_pipeline.result_refresh_generation, Some(request.generation));
    app.skin.skin_pipeline.shutdown_workers();
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
#[ignore = "creates an isolated Winit event loop; run alone"]
fn play_audio_decide_edits_refresh_a_preloaded_play_skin_at_entry() {
    use bmz_core::key_mode::InputKeyMode;
    #[cfg(target_os = "windows")]
    use winit::platform::windows::EventLoopBuilderExtWindows;
    #[cfg(target_os = "linux")]
    use winit::platform::x11::EventLoopBuilderExtX11;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut app = isolated_result_app(&event_loop, &data);
    let kind = SkinKind::Play;
    let initial = app.boot.profile_config.audio_mix.mixer;
    app.spawn_play_skin_decode_for(InputKeyMode::K7, SessionMode::Normal, Default::default());
    let generation = app.skin.skin_pipeline.generation(kind);
    assert!(app.skin.skin_pipeline.finish_upload(kind, generation));
    app.skin.skin_pipeline.record_screen_dependencies(kind, Default::default());
    app.boot.profile_config.audio_mix.mixer.gains[2] = 6;
    app.refresh_preloaded_play_mixer();
    assert_eq!(app.skin.skin_pipeline.generation(kind), generation);

    app.skin.skin_pipeline.record_screen_dependencies(
        kind,
        bmz_skin::SkinLoadDependencies { mixer: Some((initial, false)), ..Default::default() },
    );
    app.refresh_preloaded_play_mixer();
    let request = app.skin.skin_pipeline.screen_request(kind).unwrap();
    assert!(request.generation > generation);
    assert_eq!(request.runtime_state.mixer.gains[2], 6);
    assert!(app.scene_skin_entry_waiting(kind));
    app.refresh_preloaded_play_mixer();
    assert_eq!(app.skin.skin_pipeline.generation(kind), request.generation);
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
#[ignore = "creates an isolated Winit event loop; run alone"]
fn result_and_select_entries_reuse_skin_decodes_started_ahead() {
    #[cfg(target_os = "windows")]
    use winit::platform::windows::EventLoopBuilderExtWindows;
    #[cfg(target_os = "linux")]
    use winit::platform::x11::EventLoopBuilderExtX11;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut app = isolated_result_app(&event_loop, &data);
    app.viewer_mode = false;
    app.viewer_waiting = false;
    app.skin.default_skin_manifest = Some(bmz_render::skin::default_skin_manifest());
    let finished = debug_boot_finished_play_session();
    let upload = |kind: SkinKind, generation: u64| {
        let now = Instant::now();
        PendingUploadResult {
            generation,
            path: "prewarmed.json".into(),
            kind,
            queued_at: now,
            decode_started_at: now,
            decode_finished_at: now,
            upload_started_at: now,
            upload_finished_at: now,
            uploaded: Ok(crate::skin_loader::UploadedSkin {
                load_dependencies: Default::default(),
                kind,
                document: serde_json::from_value(serde_json::json!({
                    "type": if kind == SkinKind::Result { 7 } else { 5 },
                }))
                .unwrap(),
                detail_menu_warning: None,
                lua_runtime: None,
                fonts: Vec::new(),
                prepared: Vec::new(),
                audio_assets: Vec::new(),
                decode_stats: Default::default(),
                upload_stats: Default::default(),
            }),
        }
    };

    // Finalization queues the load without publishing the result to Play.
    app.prewarm_result_skin_for_finished_play(&finished);
    assert!(app.result.finished_play.is_none());
    let prewarmed = app.skin.skin_pipeline.generation(SkinKind::Result);
    assert_eq!(app.skin.result_skin_prewarm.as_ref().map(|p| p.generation), Some(prewarmed));
    // The Finished frame delivers the result already saved at settlement.
    app.prewarm_result_skin_for_finished_play(&finished);
    assert_eq!(app.skin.skin_pipeline.generation(SkinKind::Result), prewarmed);
    // Its upload is held outside Result and installs at entry without a wait.
    assert!(app.hold_prewarmed_upload(upload(SkinKind::Result, prewarmed)).is_none());
    app.result.finished_play = Some(finished.clone());
    app.ensure_result_skin_ready_for_entry(ResultSkinSlot::Normal);
    assert_eq!(app.skin.skin_pipeline.generation(SkinKind::Result), prewarmed);
    assert!(app.skin.result_skin_prewarm.is_none());
    assert!(!app.scene_skin_entry_waiting(SkinKind::Result));

    // Result being ready starts the Select load, held while Result is shown.
    let select = app.skin.select_skin_prewarm.as_ref().map(|p| p.generation).unwrap();
    assert_eq!(app.skin.skin_pipeline.generation(SkinKind::Select), select);
    assert!(app.hold_prewarmed_upload(upload(SkinKind::Select, select)).is_none());
    app.reload_skin_for_scene_entry(SkinKind::Select);
    assert_eq!(app.skin.skin_pipeline.generation(SkinKind::Select), select);
    assert!(app.skin.select_skin_prewarm.is_none());
    assert!(!app.scene_skin_entry_waiting(SkinKind::Select));

    // Inputs that changed during Result load Select again at entry.
    app.prewarm_select_skin_for_result_exit();
    let select = app.skin.select_skin_prewarm.as_ref().map(|p| p.generation).unwrap();
    assert!(app.hold_prewarmed_upload(upload(SkinKind::Select, select)).is_none());
    app.select.player_stats.play_count += 1;
    app.reload_skin_for_scene_entry(SkinKind::Select);
    assert!(app.skin.skin_pipeline.generation(SkinKind::Select) > select);

    // A Play started from Result drops the Select load still in flight.
    app.prewarm_select_skin_for_result_exit();
    let select = app.skin.select_skin_prewarm.as_ref().map(|p| p.generation).unwrap();
    app.discard_skin_prewarm(SkinKind::Select);
    assert!(app.skin.skin_pipeline.generation(SkinKind::Select) > select);
    assert!(!app.skin.skin_pipeline.is_pending(SkinKind::Select));

    // Entering Result while the upload is in flight keeps the existing request.
    app.result.finished_play = None;
    app.prewarm_result_skin_for_finished_play(&finished);
    let prewarmed = app.skin.skin_pipeline.generation(SkinKind::Result);
    app.result.finished_play = Some(finished.clone());
    app.ensure_result_skin_ready_for_entry(ResultSkinSlot::Normal);
    assert_eq!(app.skin.skin_pipeline.generation(SkinKind::Result), prewarmed);
    assert!(app.scene_skin_entry_waiting(SkinKind::Result));
    let arrived = app.hold_prewarmed_upload(upload(SkinKind::Result, prewarmed)).unwrap();
    assert!(app.apply_uploaded_skin(arrived));
    app.poll_scene_skin_entries();
    assert_eq!(app.skin.skin_pipeline.generation(SkinKind::Result), prewarmed);
    assert!(app.skin.result_skin_prewarm.is_none());
    assert!(!app.scene_skin_entry_waiting(SkinKind::Result));

    // Play can still change EQ after score settlement. Check the load inputs
    // both when the upload arrived early and when it completes after entry.
    for in_flight in [false, true] {
        app.result.finished_play = None;
        app.prewarm_result_skin_for_finished_play(&finished);
        let kind = SkinKind::Result;
        let generation = app.skin.skin_pipeline.generation(kind);
        let mut stale = upload(kind, generation);
        let initial = app.boot.profile_config.audio_mix.mixer;
        stale.uploaded.as_mut().unwrap().load_dependencies.mixer = Some((initial, false));
        app.boot.profile_config.audio_mix.mixer.eq_enabled = !initial.eq_enabled;
        if in_flight {
            app.result.finished_play = Some(finished.clone());
            app.ensure_result_skin_ready_for_entry(ResultSkinSlot::Normal);
            assert_eq!(app.skin.skin_pipeline.generation(kind), generation);
            assert!(app.hold_prewarmed_upload(stale).is_none());
        } else {
            assert!(app.hold_prewarmed_upload(stale).is_none());
            app.result.finished_play = Some(finished.clone());
            app.ensure_result_skin_ready_for_entry(ResultSkinSlot::Normal);
        }
        let request = app.skin.skin_pipeline.screen_request(kind).unwrap();
        assert!(request.generation > generation);
        assert_eq!(request.runtime_state.mixer, app.boot.profile_config.audio_mix.mixer);
        assert!(app.scene_skin_entry_waiting(kind));

        // A second settings edit while the replacement is in flight must
        // keep the entry gate closed until the matching generation arrives.
        app.boot.profile_config.audio_mix.mixer.gains[0] += 1;
        let mut second = upload(kind, request.generation);
        second.uploaded.as_mut().unwrap().load_dependencies.mixer =
            Some((request.runtime_state.mixer, request.runtime_state.mixer_supported));
        assert!(!app.apply_uploaded_skin(second));
        app.poll_scene_skin_entries();
        assert!(app.scene_skin_entry_waiting(kind));
        let latest = app.skin.skin_pipeline.screen_request(kind).unwrap();
        assert!(latest.generation > request.generation);
        assert_eq!(latest.runtime_state.mixer, app.boot.profile_config.audio_mix.mixer);
        assert!(app.apply_uploaded_skin(upload(kind, latest.generation)));
        app.poll_scene_skin_entries();
        assert!(!app.scene_skin_entry_waiting(kind));
    }

    // A failed script has no dependency list. Retry on newer mixer inputs only.
    let kind = SkinKind::Decide;
    app.reload_decide_skin_for_chart(&RenderSnapshot::default(), false);
    app.request_scene_skin(kind);
    let previous = app.skin.skin_pipeline.generation(kind);
    let mut stale = upload(kind, previous);
    stale.uploaded = Err(anyhow::anyhow!("old mixer input"));
    app.boot.profile_config.audio_mix.mixer.eq_enabled =
        !app.boot.profile_config.audio_mix.mixer.eq_enabled;
    assert!(!app.apply_uploaded_skin(stale));
    let retry = app.skin.skin_pipeline.screen_request(kind).unwrap();
    assert!(retry.generation > previous);
    assert_eq!(retry.runtime_state.mixer, app.boot.profile_config.audio_mix.mixer);
    let mut current = upload(kind, retry.generation);
    current.uploaded = Err(anyhow::anyhow!("still invalid"));
    assert!(!app.apply_uploaded_skin(current));
    assert_eq!(app.skin.skin_pipeline.generation(kind), retry.generation);
    assert!(!app.skin.skin_pipeline.is_pending(kind));

    // An in-flight failure is retried as the entry's load once.
    app.result.finished_play = None;
    app.prewarm_result_skin_for_finished_play(&finished);
    let prewarmed = app.skin.skin_pipeline.generation(SkinKind::Result);
    app.result.finished_play = Some(finished.clone());
    app.ensure_result_skin_ready_for_entry(ResultSkinSlot::Normal);
    let mut failed = upload(SkinKind::Result, prewarmed);
    failed.uploaded = Err(anyhow::anyhow!("injected failure"));
    assert!(app.hold_prewarmed_upload(failed).is_none());
    assert!(app.skin.skin_pipeline.generation(SkinKind::Result) > prewarmed);
    assert!(app.scene_skin_entry_waiting(SkinKind::Result));

    // A skin setting change during the ending drops the prewarmed load.
    app.result.finished_play = None;
    app.prewarm_result_skin_for_finished_play(&finished);
    let prewarmed = app.skin.skin_pipeline.generation(SkinKind::Result);
    assert!(app.hold_prewarmed_upload(upload(SkinKind::Result, prewarmed)).is_none());
    app.skin.last_result_skin_signature = None;
    app.result.finished_play = Some(finished.clone());
    app.ensure_result_skin_ready_for_entry(ResultSkinSlot::Normal);
    assert!(app.skin.skin_pipeline.generation(SkinKind::Result) > prewarmed);

    // Viewer plays never show Result, so nothing is queued for them.
    app.result.finished_play = None;
    app.viewer_mode = true;
    let before = app.skin.skin_pipeline.generation(SkinKind::Result);
    app.prewarm_result_skin_for_finished_play(&finished);
    assert_eq!(app.skin.skin_pipeline.generation(SkinKind::Result), before);
    assert!(app.skin.result_skin_prewarm.is_none());
}

#[test]
fn result_ir_omits_counts_for_conversions_that_can_drop_notes() {
    use crate::config::profile_config::KeyModeConversionConfig;

    let mut finished = debug_boot_finished_play_session();
    finished.result.autoplay = true;
    finished.result.total_notes = 12;
    assert_eq!(finished.ranking_total_notes(), Some(12));
    for conversion in [KeyModeConversionConfig::SevenToSix, KeyModeConversionConfig::SevenToEight] {
        finished.applied_arrange.key_mode_conversion = conversion;
        assert_eq!(finished.ranking_total_notes(), None);
    }
}

#[test]
fn cached_result_ir_covers_autoplay_and_replay_results() {
    use crate::app::result_support::cached_result_ir_applies;
    // オートプレイ・リプレイ再生 (コース中の単曲リザルトを含む)。
    assert!(cached_result_ir_applies(true, false, false));
    assert!(cached_result_ir_applies(false, true, false));
    // プラクティス・保存しない変換・Viewer / latency 検証は対象外。
    assert!(!cached_result_ir_applies(false, false, false));
    assert!(!cached_result_ir_applies(true, false, true));
}

#[test]
fn folder_autoplay_completes_play_by_advancing_the_folder() {
    assert_eq!(
        play_ending_completion(false, false, true),
        PlayEndingCompletion::AdvanceAutoplayFolder
    );
}

#[test]
fn folder_autoplay_ending_waits_only_while_the_exit_hold_is_running() {
    use PlayEndingCompletion::*;
    // E1+E2 長押しの途中は、次の曲へ進まずに成立か解放を待つ。
    assert!(play_ending_waits_for_exit_hold(AdvanceAutoplayFolder, true));
    assert!(!play_ending_waits_for_exit_hold(AdvanceAutoplayFolder, false));
    // 中断後の選曲復帰と、通常のリザルトへの遷移は待たない。
    for completion in [Select, Result, RetiredCourse] {
        assert!(!play_ending_waits_for_exit_hold(completion, true));
    }
}
