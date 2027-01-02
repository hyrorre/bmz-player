use super::*;
use crate::app::play_preload::play_preload_session_options;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::screens::play_session::{
    PlaySessionOptions, build_prepared_play_session_from_preloaded,
};
use bmz_core::key_mode::InputKeyMode;
use bmz_core::key_mode::SourceKeyMode;

#[test]
fn imported_and_cached_workers_preserve_launch_identity_and_prepared_chart() {
    let data = ProfileTestDir::new();
    let (boot, path, copy) = super::boot_chart::registered_charts(&data);
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let options = PlaySessionOptions { sample_rate: 44_100, ..Default::default() };
    let pending = PendingPlayPreload::spawn(
        41,
        chart_id,
        options.clone(),
        &boot.profile_config,
        PlayPreloadSource::Import {
            library_db_path: boot.app_paths.library_db.clone(),
            viewer_library: None,
            verified_chart_bytes: None,
        },
        Arc::default(),
        None,
    );
    let result = pending.rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!((result.generation, result.chart_id), (41, chart_id));
    let imported = result.result.unwrap();
    let prepared = pending.prepared_chart.get().unwrap();
    assert!(Arc::ptr_eq(&prepared.chart, &imported.preloaded.chart));
    assert_eq!(imported.session_options.sample_rate, 44_100);

    // Same-arrangement retry must use the prepared chart even if the files have
    // disappeared. Its audio engine is still rebuilt at the requested rate.
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(copy).unwrap();
    let pending = PendingPlayPreload::spawn(
        42,
        chart_id,
        options,
        &boot.profile_config,
        PlayPreloadSource::Cached { chart: Box::new(prepared.clone()), normalization_gain: 0.75 },
        Arc::default(),
        None,
    );
    assert!(pending.prepared_chart.get().is_some());
    let result = pending.rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!((result.generation, result.chart_id), (42, chart_id));
    let cached = result.result.unwrap();
    assert!(Arc::ptr_eq(&cached.preloaded.chart, &imported.preloaded.chart));
    assert_eq!(cached.preloaded.score_key, imported.preloaded.score_key);
    assert_eq!(cached.preloaded.audio.output_sample_rate(), 44_100);
    assert_eq!(cached.preloaded.chart_normalization_gain, 0.75);
}

fn retry_media_cache(chart_id: i64) -> PlayMediaCache {
    PlayMediaCache {
        chart_id,
        prepared_chart: None,
        chart_normalization_gain: 0.75,
        bga_frames: Default::default(),
        bga_animations: Default::default(),
        bga_assets: Vec::new(),
        video_bga_decoders: Default::default(),
    }
}

#[test]
fn same_arrange_retry_rejects_a_replaced_chart_before_publishing_it() {
    use crate::screens::play_session::prepare_play_chart;

    let data = ProfileTestDir::new();
    let (mut boot, path, _) = super::boot_chart::registered_charts(&data);
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let original =
        prepare_play_chart(&boot.library_db, chart_id, &Default::default(), false).unwrap();
    let mut finished = debug_boot_finished_play_session();
    finished.result.chart_sha256 = original.chart.identity.file_sha256;
    finished.applied_arrange = original.applied_arrange.clone();

    std::fs::write(&path, "#TITLE Replacement\n#BPM 180\n#00012:0101\n").unwrap();
    let replaced =
        crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 2)
            .unwrap();
    assert_eq!(replaced.chart_id, chart_id);
    assert_ne!(replaced.chart.identity.file_sha256, finished.result.chart_sha256);
    let replacement =
        prepare_play_chart(&boot.library_db, chart_id, &Default::default(), false).unwrap();

    let mut cache = retry_media_cache(chart_id);
    // Unchanged settings keep the old chart in memory. Reimporting for a
    // changed assist or a missing/stale cache must never publish its replacement.
    for (prepared, expand_judge, reuse) in [
        (Some(original.clone()), false, true),
        (Some(original.clone()), true, false),
        (None, false, false),
        (Some(replacement), false, false),
    ] {
        cache.prepared_chart = prepared;
        let mut start = PlayStartOptions::default();
        start.assist.expand_judge = expand_judge;
        apply_result_retry_same_arrange(&mut start, &finished);
        let options = play_session_options_from_start(&boot.app_config, start.clone());
        let source = cache.retry_preload_source(
            ResultRetryMode::SameArrange,
            &start,
            (options.ln_policy_setting, options.rule_mode),
            &boot.app_paths.library_db,
        );
        let pending = PendingPlayPreload::spawn(
            1,
            chart_id,
            options,
            &boot.profile_config,
            source,
            Arc::default(),
            None,
        );
        let result = pending.rx.recv_timeout(Duration::from_secs(10)).unwrap().result;
        if reuse {
            assert!(Arc::ptr_eq(&result.unwrap().preloaded.chart, &original.chart));
        } else {
            assert!(result.is_err_and(|error| error.contains("chart changed since")));
            assert!(pending.prepared_chart.get().is_none());
            assert_eq!(pending.audio_progress.load(Ordering::Relaxed), 0);
        }
    }
}

#[test]
fn same_arrange_retry_updates_score_eligibility_when_judge_assists_change() {
    let data = ProfileTestDir::new();
    let (boot, path, _) = super::boot_chart::registered_charts(&data);
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let mut cache = retry_media_cache(chart_id);
    // Change both the toggle and the rates while the toggle stays on.
    let attempts = [
        (false, 400, true),
        (true, 400, false),
        (true, 400, false),
        (true, 100, true),
        (true, 400, false),
        (false, 400, true),
    ];
    for (index, (enabled, rate, save)) in attempts.into_iter().enumerate() {
        let mut start = PlayStartOptions::default();
        start.assist.expand_judge = enabled;
        start.assist.key_pgreat_rate = rate;
        start.assist.key_great_rate = rate;
        start.assist.scratch_pgreat_rate = rate;
        start.assist.scratch_great_rate = rate;
        let previous = cache.prepared_chart.clone();
        if let Some(chart) = &previous {
            apply_same_arrange_retry(&mut start, &chart.applied_arrange);
        } else {
            start.arrange = ArrangeOption::Random;
            start.arrange_seed = Some(42);
        }
        let options = play_session_options_from_start(&boot.app_config, start.clone());
        let source = cache.retry_preload_source(
            ResultRetryMode::SameArrange,
            &start,
            (options.ln_policy_setting, options.rule_mode),
            &boot.app_paths.library_db,
        );
        let pending = PendingPlayPreload::spawn(
            index as u64,
            chart_id,
            options,
            &boot.profile_config,
            source,
            Arc::default(),
            None,
        );
        let loaded = pending.rx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap();
        let chart = loaded.preloaded.prepared_chart();
        let session = prepare_winit_play_session_from_preloaded(&boot.profile_config, loaded)
            .prepared
            .session;
        let effective = if enabled { rate } else { 100 };
        assert_eq!(session.judge.core.window_rates.keys, [effective, effective, 100]);
        assert_eq!(session.assist.score_update_enabled(), save, "attempt {index}");
        assert_eq!(chart.applied_arrange.arrange, ArrangeOption::Random);
        assert_eq!(chart.applied_arrange.seed, Some(42));
        if let Some(previous) = previous {
            assert_eq!(chart.applied_arrange.pattern, previous.applied_arrange.pattern);
            let unchanged = attempts[index - 1] == attempts[index];
            assert_eq!(Arc::ptr_eq(&chart.chart, &previous.chart), unchanged);
        }
        cache.prepared_chart = Some(chart);
    }
}

#[test]
fn same_arrange_retry_updates_score_eligibility_when_freq_changes() {
    use crate::screens::play_session::prepare_play_chart;
    use crate::screens::play_start::apply_freq_option;

    let data = ProfileTestDir::new();
    let (boot, path, _) = super::boot_chart::registered_charts(&data);
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let mut cache = retry_media_cache(chart_id);
    for (from, to, reuse) in
        [(-3, 0, false), (-3, 3, false), (0, -3, true), (-3, -2, true), (0, 3, true)]
    {
        let mut first = PlayStartOptions {
            arrange: ArrangeOption::Random,
            arrange_seed: Some(42),
            ..Default::default()
        };
        apply_freq_option(&mut first, from);
        let first = play_session_options_from_start(&boot.app_config, first);
        let chart = prepare_play_chart(&boot.library_db, chart_id, &first, false).unwrap();
        assert_eq!(chart.score_save_disabled, from < 0);

        let mut start = PlayStartOptions::default();
        apply_freq_option(&mut start, to);
        start.retry_chart_sha256 = Some(chart.chart.identity.file_sha256);
        apply_same_arrange_retry(&mut start, &chart.applied_arrange);
        cache.prepared_chart = Some(chart.clone());
        let options = play_session_options_from_start(&boot.app_config, start.clone());
        let source = cache.retry_preload_source(
            ResultRetryMode::SameArrange,
            &start,
            (options.ln_policy_setting, options.rule_mode),
            &boot.app_paths.library_db,
        );
        let pending = PendingPlayPreload::spawn(
            1,
            chart_id,
            options,
            &boot.profile_config,
            source,
            Arc::default(),
            None,
        );
        let loaded = pending.rx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap();
        let retry =
            prepare_winit_play_session_from_preloaded(&boot.profile_config, loaded).prepared;
        assert_eq!(retry.score_save_disabled, to < 0, "FREQ {from} -> {to}");
        assert_eq!(retry.applied_arrange.freq_semitones, to);
        assert_eq!(retry.applied_arrange.pattern, chart.applied_arrange.pattern);
        assert_eq!(Arc::ptr_eq(&retry.session.chart, &chart.chart), reuse, "FREQ {from} -> {to}");
    }
}

#[test]
fn replay_preload_prepares_presses_even_when_hidden_and_preserves_the_cursor() {
    use bmz_core::{input::InputKind, lane::Lane, replay::ReplayEvent, time::TimeUs};
    use bmz_gameplay::replay::ReplayPlayer;

    let data = ProfileTestDir::new();
    let (mut boot, path, _) = super::boot_chart::registered_charts(&data);
    let chart_id = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    for (enabled, replay) in [(false, false), (false, true), (true, false), (true, true)] {
        boot.profile_config.play.show_replay_inputs = enabled;
        let options = PlaySessionOptions {
            replay_player: replay.then(|| {
                ReplayPlayer::new(vec![ReplayEvent {
                    lane: Lane::Key1,
                    time: TimeUs(1_000_000),
                    kind: InputKind::Press,
                    applied_after: None,
                    device_kind: Default::default(),
                    scratch_direction: None,
                }])
            }),
            ..Default::default()
        };
        let pending = PendingPlayPreload::spawn(
            1,
            chart_id,
            options,
            &boot.profile_config,
            PlayPreloadSource::Import {
                library_db_path: boot.app_paths.library_db.clone(),
                viewer_library: None,
                verified_chart_bytes: None,
            },
            Arc::default(),
            None,
        );
        let result = pending.rx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap();
        let player = result.session_options.replay_player.as_ref();
        assert_eq!(player.is_some(), replay);
        let marks = player.and_then(|p| p.display_presses.clone());
        assert_eq!(marks.is_some(), replay);
        if let Some(marks) = marks {
            assert_eq!(marks.len(), 1);
            // The display preference can change on Decide while the worker loads.
            boot.profile_config.play.show_replay_inputs = !enabled;
            let prepared = prepare_winit_play_session_from_preloaded(&boot.profile_config, result);
            assert_eq!(prepared.prepared.session.show_replay_inputs, !enabled);
            let player = prepared.prepared.session.replay_player.unwrap();
            assert_eq!(player.next_index, 0);
            assert!(Arc::ptr_eq(&marks, &player.display_presses.unwrap()));
        }
    }
}

#[test]
fn superseded_speed_preload_waits_for_the_previous_worker_to_release_pcm() {
    let data = ProfileTestDir::new();
    let (boot, path, copy) = super::boot_chart::registered_charts(&data);
    let old_chart = boot.library_db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
    let next_chart = boot.library_db.chart_id_by_chart_file_path(&copy).unwrap().unwrap();
    let options = PlaySessionOptions {
        freq_audio_mode: bmz_core::freq::FreqAudioMode::Speed,
        playback_rate_percent: 50,
        ..Default::default()
    };
    let source = || PlayPreloadSource::Import {
        library_db_path: boot.app_paths.library_db.clone(),
        viewer_library: None,
        verified_chart_bytes: None,
    };
    // Model a worker still unwinding after its generation was cancelled.
    let worker = Arc::new(std::sync::Mutex::new(()));
    let previous = worker.lock().unwrap();
    let old = PendingPlayPreload::spawn(
        1,
        old_chart,
        options.clone(),
        &boot.profile_config,
        source(),
        worker.clone(),
        None,
    );
    let cancelled = old.cancelled.clone();
    old.skin_chart_state.wait().unwrap();
    drop(old);
    assert!(cancelled.load(Ordering::Relaxed));
    let next = PendingPlayPreload::spawn(
        2,
        next_chart,
        options,
        &boot.profile_config,
        source(),
        worker.clone(),
        None,
    );
    next.skin_chart_state.wait().unwrap();
    assert!(matches!(
        next.rx.recv_timeout(Duration::from_millis(100)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    drop(previous);
    let loaded = next.rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(loaded.generation, 2);
    assert_eq!(
        loaded.result.unwrap().preloaded.audio.chart_audio_settings(),
        (bmz_core::freq::FreqAudioMode::Speed, 50)
    );
}

#[test]
fn speed_retry_preload_waits_for_retired_output_pcm() {
    use bmz_audio::command::AudioEngineHandle;
    use bmz_core::freq::FreqAudioMode::Speed;

    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let path = data.paths.data_dir.join("retry.bms");
    std::fs::write(&path, "#TITLE Retry\n#BPM 120\n#WAV01 key.wav\n#00111:01\n").unwrap();
    std::fs::write(
        path.with_file_name("key.wav"),
        include_bytes!("../../../../../data/songs/sample-playable/key.wav"),
    )
    .unwrap();
    let chart_id =
        crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 0)
            .unwrap()
            .chart_id;
    let options = PlaySessionOptions {
        freq_audio_mode: Speed,
        playback_rate_percent: 200,
        ..Default::default()
    };
    let import = || PlayPreloadSource::Import {
        library_db_path: boot.app_paths.library_db.clone(),
        viewer_library: None,
        verified_chart_bytes: None,
    };
    let worker = Arc::new(std::sync::Mutex::new(()));
    let first = PendingPlayPreload::spawn(
        1,
        chart_id,
        options.clone(),
        &boot.profile_config,
        import(),
        worker.clone(),
        None,
    );
    let loaded = first.rx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap().preloaded;
    assert_eq!(loaded.audio.samples.region_count(), 1);
    let cached = PlayPreloadSource::Cached {
        chart: Box::new(loaded.prepared_chart()),
        normalization_gain: loaded.chart_normalization_gain,
    };
    let previous = loaded.audio.samples.stretch_pcm_release().unwrap();
    let output = AudioEngineHandle::new(loaded.audio);
    let retired_callback = output.processor();
    drop(output);

    let retries: Vec<_> = [cached, import()]
        .into_iter()
        .enumerate()
        .map(|(index, source)| {
            PendingPlayPreload::spawn(
                index as u64 + 2,
                chart_id,
                options.clone(),
                &boot.profile_config,
                source,
                worker.clone(),
                Some(previous.clone()),
            )
        })
        .collect();
    for retry in &retries {
        retry.skin_chart_state.wait().unwrap();
        assert!(matches!(
            retry.rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
    }
    assert!(!previous.is_released());
    drop(retired_callback);
    assert!(previous.is_released());
    for (index, retry) in retries.into_iter().enumerate() {
        let loaded = retry.rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(loaded.generation, index as u64 + 2);
        assert_eq!(loaded.result.unwrap().preloaded.audio.chart_audio_settings(), (Speed, 200));
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
#[ignore = "requires an isolated Winit event loop and a CPAL output device; run alone"]
fn course_result_speed_retry_retires_output_before_preload() {
    use bmz_core::course::{CourseDefinition, CourseEntry, CourseKind};
    use bmz_core::freq::FreqAudioMode::Speed;
    #[cfg(target_os = "windows")]
    use winit::platform::windows::EventLoopBuilderExtWindows;
    #[cfg(target_os = "linux")]
    use winit::platform::x11::EventLoopBuilderExtX11;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    boot.profile_config.play.freq_semitones = 12;
    boot.profile_config.play.freq_audio_mode = Speed;
    let path = data.paths.data_dir.join("course.bms");
    std::fs::write(&path, "#TITLE Course retry\n#BPM 120\n#WAV01 key.wav\n#00111:01\n").unwrap();
    std::fs::write(
        path.with_file_name("key.wav"),
        include_bytes!("../../../../../data/songs/sample-playable/key.wav"),
    )
    .unwrap();
    let chart_id =
        crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 0)
            .unwrap()
            .chart_id;
    let sha256 = boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
    let definition = CourseDefinition {
        key: "speed-retry".into(),
        title: "Speed retry".into(),
        kind: CourseKind::Course,
        entries: vec![CourseEntry {
            title_hint: "Course retry".into(),
            md5: None,
            sha256: Some(crate::storage::common::hash_to_hex(&sha256)),
            chart_id: Some(chart_id),
        }],
        constraints: Default::default(),
        trophies: Vec::new(),
        release: false,
    };
    let course_id = boot.library_db.upsert_course("test", &definition, 0, 1).unwrap();
    let runtime = AudioRuntime::open(&boot.app_config.audio).unwrap();
    runtime.play().unwrap();
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        Some(runtime.clone()),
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
    app.try_start_course_with_arrange(course_id, Vec::new(), false).unwrap();
    let first = app.play.pending_play_preload.take().unwrap();
    let loaded = first.rx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap();
    let engine = loaded.preloaded.audio;
    assert_eq!(engine.chart_audio_settings(), (Speed, 200));
    let previous = engine.samples.stretch_pcm_release().unwrap();
    let output = crate::audio::open_app_audio_output(&runtime, engine);
    let retired_callback = output.engine.processor();
    app.play.previous_play_pcm = Some(previous.clone());
    app.audio.draining_audio = Some(output);
    app.play.pending_decide = None;
    let course = app.play.active_course.as_mut().unwrap();
    course.score_save_disabled = true;
    course.entry_results.push(crate::screens::course_session::CourseEntryResult {
        chart_id,
        finished: debug_boot_finished_play_session(),
    });
    app.finish_active_course();
    assert_eq!(app.view_state(), AppViewState::Result);

    app.retry_course_with_mode(ResultRetryMode::SameArrange);
    assert_eq!(app.view_state(), AppViewState::Decide);
    assert!(app.audio.draining_audio.is_none());
    let pending = app.play.pending_play_preload.as_ref().unwrap();
    assert_eq!(pending.chart_id, chart_id);
    assert!(!previous.is_released());
    pending.skin_chart_state.wait().unwrap();
    assert!(matches!(
        pending.rx.recv_timeout(Duration::from_millis(100)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    drop(retired_callback);
    let retry = pending.rx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap();
    assert!(previous.is_released());
    assert_eq!(retry.preloaded.audio.chart_audio_settings(), (Speed, 200));
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn prepared_input_mode_is_applied_before_entry_or_after_polling() {
    use crate::config::profile_config::DEFAULT_LANE_COVER_AMOUNT;
    use bmz_core::course::CourseSpeedConstraint::{Free, NoSpeed};
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    for (early, speed_constraint, cli, hint, hold) in [
        // 仮の14Kと確定後の7Kで、片方だけ連続移動が始まる両方向を試す。
        (false, Free, false, "14K", Some((100, 100))),
        (false, Free, false, "14K", Some((500, 300))),
        (true, Free, false, "14K", None),
        (false, NoSpeed, false, "14K", None),
        (false, Free, true, "14K", None),
        (false, Free, false, "unknown", None),
    ] {
        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        boot.app_config.input.gamepad_enabled = false;
        let path = data.paths.data_dir.join("seven.bms");
        std::fs::write(&path, "#TITLE Real 7K\n#BPM 168\n#RANK 2\n#00119:01\n").unwrap();
        let id =
            crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 0)
                .unwrap()
                .chart_id;
        let profile = &mut boot.profile_config;
        profile.normalize_play_mode_configs();
        profile.activate_play_mode(InputKeyMode::K7);
        profile.play.rule_mode = bmz_gameplay::rule::RuleMode::Beatoraja;
        profile.play.lane_effect = LaneEffectConfig::Sudden;
        profile.lane.sudden = 0;
        profile.input.lane_cover_wheel_step = 5;
        profile.input.lane_cover_hold_delay_ms = 300;
        profile.input.lane_cover_hold_step = 3;
        profile.play.hs_fix = HsFixConfig::StartBpm;
        profile.judge.visual_offset_us = 12_000;
        profile.activate_play_mode(InputKeyMode::K14);
        profile.input.lane_cover_wheel_step = 20;
        profile.input.lane_cover_hold_delay_ms = hold.map_or(100, |(delay, _)| delay);
        profile.input.lane_cover_hold_step = 6;
        profile.play.hs_fix = HsFixConfig::Off;
        profile.judge.visual_offset_us = 0;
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
        // The 14K hint shares the layout. An unknown hint uses the correct
        // input slot by chance but still needs the resolved skin properties.
        app.select.select_items = vec![chart_row_with_mode(id as usize, hint)];
        app.select.selected_index = 0;
        if cli {
            app.boot.profile_config.set_cli_play(crate::cli::PlayOverrides {
                values: [("green-number".into(), serde_json::json!(280))].into(),
                ..Default::default()
            });
        }
        let start = PlayStartOptions {
            session_mode: SessionMode::GBattle,
            speed_constraint,
            ..Default::default()
        };
        let enter = |app: &mut WinitApp| {
            app.enter_play_scene(
                id,
                start.clone(),
                RenderSnapshot {
                    judge_rank: Some(100),
                    now_bpm: 120.0,
                    total_notes: 8,
                    ..Default::default()
                },
            );
        };
        if !early {
            enter(&mut app);
            let pending = app.play.pending_play_start.as_ref().unwrap();
            let snapshot = app.play.last_play_snapshot.as_ref().unwrap();
            assert_eq!(
                snapshot.skin_attempt.keys.source_key_mode(),
                SourceKeyMode::from_str_opt(hint)
            );
            assert_eq!(
                pending.key_modes.input().raw(),
                if hint == "14K" { KeyMode::K14 } else { KeyMode::K7 }
            );
            if let Some((_, elapsed)) = hold {
                let start = Instant::now();
                app.play.lane_cover_key_hold = Some(test_cover_hold(start, false));
                app.apply_lane_cover_key_hold(start + Duration::from_millis(elapsed));
                app.play.lane_cover_key_hold = None;
            }
        }
        app.start_play_preload(id, start.clone());
        // Keep the session buffered so no CPAL device or real window is needed.
        app.skin.scene_entry_waits.insert(SkinKind::Decide);
        let deadline = Instant::now() + Duration::from_secs(15);
        while app.play.pending_play_preload.is_some() {
            assert!(Instant::now() < deadline);
            app.poll_play_preload();
            std::thread::sleep(Duration::from_millis(2));
        }
        if early {
            enter(&mut app);
        }
        let buffered = app.play.preloaded_play_session.as_ref().unwrap();
        let pending = app.play.pending_play_start.as_ref().unwrap();
        let snapshot = app.play.last_play_snapshot.as_ref().unwrap();
        assert!(preloaded_matches_start(buffered, id, &pending.options), "early={early}");
        assert_eq!(pending.key_modes, buffered.preloaded.chart.metadata.key_modes);
        assert_eq!(buffered.preloaded.skin_attempt.hsfix_index, snapshot.skin_attempt.hsfix_index);
        assert_eq!(pending.key_modes.input().raw(), KeyMode::K7);
        assert_eq!(app.boot.profile_config.active_play_mode, InputKeyMode::K7);
        assert_eq!(app.play.play_option_input.as_ref().unwrap().key_mode, InputKeyMode::K7);
        let cover = if cli || speed_constraint == NoSpeed { 0 } else { DEFAULT_LANE_COVER_AMOUNT };
        assert_eq!(app.boot.profile_config.lane.sudden, cover);
        assert_eq!(pending.prepared_lane_time, Some(TimeUs(snapshot.time.0 + 12_000)));
        assert_eq!(pending.options.hs_fix, HsFixOption::StartBpm);
        assert_eq!(
            snapshot.skin_attempt.hsfix_index,
            Some(crate::skin_extension::hsfix_index(HsFixOption::StartBpm))
        );
        let signature = app.skin.last_play_skin_signature.as_ref().unwrap();
        assert_eq!(signature.0, InputKeyMode::K7);
        assert_eq!(signature.5.number_values[&55], snapshot.hsfix_index);
        assert_eq!(signature.5.event_index_values[&55], snapshot.hsfix_index);
        assert_eq!(signature.5.number_values[&19180], 7);
        assert_eq!(signature.5.event_index_values[&1903], 7);
        assert_eq!(snapshot.layout_key_mode().raw(), KeyMode::K14);
        assert_eq!(snapshot.total_notes, 1);
        assert_eq!(snapshot.judge_rank, Some(75));
        assert_eq!(snapshot.fs_threshold_ms, 15);
        assert_eq!(snapshot.now_bpm, 168.0);

        if !cli {
            // Re-publish while the editable DP offset matches the previously cached SP time.
            let playstart = snapshot.time;
            app.boot.profile_config.judge.visual_offset_us = -8_000;
            app.boot.profile_config.activate_input_mode(InputKeyMode::K14);
            app.boot.profile_config.judge.visual_offset_us = 12_000;
            app.sync_active_play_realtime_profile_settings();
            app.publish_prepared_play_chart();
            let pending = app.play.pending_play_start.as_ref().unwrap();
            assert_eq!(pending.prepared_lane_time, Some(TimeUs(playstart.0 - 8_000)));
            assert_eq!(pending.key_modes.input(), InputKeyMode::K7);
            assert_eq!(app.play.last_play_snapshot.as_ref().unwrap().judge_timing_offset_ms, -8);
            if speed_constraint == Free {
                let before = pending.lane.lane_cover;
                let expected = if matches!(hold, Some((_, 300))) { 0.153 } else { 0.150 };
                assert!((before - expected).abs() < 0.000_01, "{hold:?} -> {before}");
                app.apply_lane_cover_wheel(MouseScrollDelta::LineDelta(0.0, -2.0));
                let after = app.play.pending_play_start.as_ref().unwrap().lane.lane_cover;
                assert!((after - before - 0.010).abs() < 0.000_01, "{before} -> {after}");
                for fine in [false, true] {
                    let start = Instant::now();
                    app.play.lane_cover_key_hold = Some(test_cover_hold(start, fine));
                    let cover = |app: &WinitApp| {
                        app.play.pending_play_start.as_ref().unwrap().lane.lane_cover
                    };
                    let initial = cover(&app);
                    app.apply_lane_cover_key_hold(start + Duration::from_millis(299));
                    assert_eq!(cover(&app), initial);
                    app.apply_lane_cover_key_hold(start + Duration::from_millis(300));
                    let step = if fine { 0.001 } else { 0.003 };
                    assert!((cover(&app) - initial - step).abs() < 0.000_01);
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn test_cover_hold(start: Instant, fine: bool) -> LaneCoverKeyHold {
    LaneCoverKeyHold::new(
        (W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey("ArrowDown".into())),
        -1,
        fine,
        false,
        start,
    )
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn decide_replaces_stale_key_modes_once_and_reuses_the_resolved_play_skin() {
    use KeyMode::{K7, K14};
    use bmz_render::snapshot::SkinKeyState;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let (mut app, sp, dp) = key_mode_test_app(&data, &event_loop);
    for (id, hint, session_mode, double_option, input, total, changed) in [
        (sp, "14K", SessionMode::GBattle, DoubleOption::Off, K7, 1, true),
        (dp, "7K", SessionMode::GBattle, DoubleOption::Off, K14, 2, true),
        // The slot is 14K in both cases. The source, bucket and button 355 change.
        (sp, "14K", SessionMode::Normal, DoubleOption::Battle, K14, 2, true),
        (sp, "7K", SessionMode::GBattle, DoubleOption::Off, K7, 1, false),
        (sp, "unknown", SessionMode::GBattle, DoubleOption::Off, K7, 1, true),
    ] {
        let mut chart = app.play_skin_chart(id).unwrap();
        chart.mode = hint.to_string();
        app.select.select_items = vec![chart_row_with_mode(id as usize, hint)];
        app.select.selected_index = 0;
        let options = PlayStartOptions { session_mode, double_option, ..Default::default() };
        app.begin_decide_for_chart_with_snapshot(
            id,
            options.clone(),
            RenderSnapshot::default(),
            None,
            Some(chart),
            DecideLaunch::Play,
        );
        let generation = |app: &WinitApp| {
            (
                app.skin.skin_pipeline.generation(SkinKind::Decide),
                app.skin.skin_pipeline.generation(SkinKind::Play),
            )
        };
        let before = generation(&app);
        let planned = app.play.pending_decide.as_ref().unwrap().snapshot.skin_attempt.keys;
        assert_eq!(planned.source_key_mode(), SourceKeyMode::from_str_opt(hint));
        app.play.pending_play_preload.as_ref().unwrap().skin_chart_state.wait().unwrap();
        app.publish_prepared_play_chart();
        let after = generation(&app);
        assert_eq!(after.0 > before.0, changed, "{hint} {session_mode:?} {double_option:?}");
        assert_eq!(after.1 > before.1, changed, "{hint} {session_mode:?} {double_option:?}");
        let snapshot = &app.play.pending_decide.as_ref().unwrap().snapshot;
        let keys = snapshot.skin_attempt.keys;
        assert!(matches!(keys, SkinKeyState::Resolved(_)));
        assert_eq!(snapshot.total_notes, total);
        assert_eq!(
            keys.source_key_mode(),
            Some(if id == sp { SourceKeyMode::K7 } else { SourceKeyMode::K14 })
        );
        assert_eq!(keys.effective_key_mode(), Some(input));
        assert_eq!(snapshot.layout_key_mode().raw(), K14);
        let signature = app.skin.last_play_skin_signature.as_ref().unwrap();
        assert_eq!(signature.0.raw(), input);
        let decide = app.skin.skin_pipeline.screen_request(SkinKind::Decide).unwrap();
        for runtime in [&signature.5, &decide.runtime_state] {
            assert_eq!(runtime.number_values[&19180], if id == sp { 7 } else { 14 });
            assert_eq!(runtime.event_index_values[&19180], runtime.number_values[&19180]);
            assert_eq!(runtime.number_values[&1903], if input == K7 { 7 } else { 14 });
            assert_eq!(runtime.event_index_values[&1903], runtime.number_values[&1903]);
            assert_eq!(runtime.number_values[&1904], if input == K7 { 8 } else { 16 });
            assert_eq!(
                runtime.event_index_values[&355],
                if double_option.is_battle() { 2 } else { 0 }
            );
        }
        app.publish_prepared_play_chart();
        let decide = app.play.pending_decide.take().unwrap();
        app.enter_play_scene(id, options, decide.snapshot);
        assert_eq!(generation(&app), after);
        assert_eq!(app.play.last_play_snapshot.as_ref().unwrap().skin_attempt.keys, keys);
        app.play.pending_play_start = None;
        app.invalidate_play_preload();
    }
}

#[cfg(target_os = "windows")]
fn key_mode_test_app(
    data: &ProfileTestDir,
    event_loop: &EventLoop<AppUserEvent>,
) -> (Box<WinitApp>, i64, i64) {
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let mut register = |name: &str, notes: &str| {
        let path = data.paths.data_dir.join(name);
        std::fs::write(&path, format!("#TITLE {name}\n#BPM 168\n#00119:01\n{notes}")).unwrap();
        crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 0)
            .unwrap()
            .chart_id
    };
    let sp = register("real-sp.bms", "");
    let dp = register("real-dp.bms", "#00129:01\n");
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
    (app, sp, dp)
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn seven_to_nine_selection_decide_and_direct_play_use_their_own_key_refs() {
    use crate::config::profile_config::{SevenToNinePattern, SevenToNineRuleMode, SevenToNineType};
    use bmz_render::snapshot::SkinKeyState;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let (mut app, id, _) = key_mode_test_app(&data, &event_loop);
    let play = &mut app.boot.profile_config.play;
    play.key_mode_conversion = KeyModeConversionConfig::SevenToNine;
    play.rule_mode = RuleMode::Beatoraja;
    play.seven_to_nine_rule_mode = SevenToNineRuleMode::Keys7;
    play.seven_to_nine_pattern = SevenToNinePattern::Sc2Key3To9;
    play.seven_to_nine_type = SevenToNineType::Alternation;
    app.select.select_items = vec![chart_row_with_mode(id as usize, "7K")];
    app.select.selected_index = 0;
    app.select.session_mode = SessionMode::Normal;
    app.select.double_option = DoubleOption::Off;
    app.sync_selected_play_mode();
    let selected = app.select_snapshot().skin_attempt;
    assert!(matches!(selected.keys, SkinKeyState::Select { .. }));
    assert_eq!(selected.keys.source_key_mode(), Some(SourceKeyMode::K7));
    assert_eq!(selected.keys.effective_key_mode(), Some(KeyMode::K9));
    let options = app.play_start_options();
    let chart = app.play_skin_chart(id).unwrap();
    for (interpretation, percent) in
        [(SevenToNineRuleMode::Keys7, 75), (SevenToNineRuleMode::Keys9, 70)]
    {
        let start = PlayStartOptions { seven_to_nine_rule_mode: interpretation, ..options.clone() };
        let mut pending = RenderSnapshot::default();
        app.apply_pending_chart_scoring(&mut pending, Some(&chart), &start);
        assert_eq!(pending.judge_rank, Some(percent), "{interpretation:?}");
    }
    app.begin_decide_for_chart_with_snapshot(
        id,
        options.clone(),
        RenderSnapshot::default(),
        None,
        None,
        DecideLaunch::Play,
    );
    let planned = app.play.pending_decide.as_ref().unwrap().snapshot.skin_attempt.keys;
    assert!(matches!(planned, SkinKeyState::Planned(_)));
    assert_eq!(planned.effective_key_mode(), Some(KeyMode::K7));
    app.play.pending_play_preload.as_ref().unwrap().skin_chart_state.wait().unwrap();
    app.publish_prepared_play_chart();
    let decide = app.play.pending_decide.take().unwrap();
    let resolved = decide.snapshot.skin_attempt.keys;
    assert!(matches!(resolved, SkinKeyState::Resolved(_)));
    assert!(planned.matches_play(resolved));
    let signature = app.skin.last_play_skin_signature.as_ref().unwrap();
    assert_eq!(signature.0, InputKeyMode::K9);
    let request = app.skin.skin_pipeline.screen_request(SkinKind::Decide).unwrap();
    for runtime in [&request.runtime_state, &signature.5] {
        for (id, value) in [(1903, 7), (1904, 8), (19180, 7), (360, 3), (361, 2)] {
            assert_eq!(runtime.number_values[&id], value);
        }
        assert_eq!(runtime.event_index_values[&355], 1);
    }
    app.enter_play_scene(id, options.clone(), decide.snapshot);
    let snapshot = app.play.last_play_snapshot.as_ref().unwrap();
    assert_eq!(snapshot.skin_attempt.keys, resolved);
    assert_eq!(snapshot.layout_key_mode().raw(), KeyMode::K9);
    assert_eq!(app.boot.profile_config.active_play_mode, InputKeyMode::K9);

    // Direct entry cannot reuse Select's 9K preview as the play rule.
    app.play.pending_play_start = None;
    app.invalidate_play_preload();
    app.enter_play_scene(
        id,
        options,
        RenderSnapshot { skin_attempt: selected, ..Default::default() },
    );
    let direct = app.play.last_play_snapshot.as_ref().unwrap();
    assert_eq!(direct.skin_attempt.keys, planned);
    assert_eq!(direct.layout_key_mode().raw(), KeyMode::K9);
}

#[test]
fn g_battle_retry_keeps_source_mode_lane_settings() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let path = boot.app_paths.data_dir.join("7keys.bms");
    std::fs::write(&path, "#TITLE G-BATTLE retry\n#BPM 120\n#00111:01\n#00219:01\n").unwrap();
    let chart_id =
        crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 0)
            .unwrap()
            .chart_id;

    let profile = &mut boot.profile_config;
    profile.normalize_play_mode_configs();
    profile.play.lane_effect = LaneEffectConfig::Sudden;
    profile.play.hs_fix = HsFixConfig::StartBpm;
    profile.lane.sudden = 80;
    profile.lane.lift_enabled = true;
    profile.lane.lift = 500;
    profile.lane.target_green_number = 273;
    profile.activate_play_mode(InputKeyMode::K14);
    profile.play.lane_effect = LaneEffectConfig::Off;
    profile.play.hs_fix = HsFixConfig::Off;
    profile.lane.sudden = 0;
    profile.lane.lift_enabled = false;
    profile.lane.lift = 0;
    profile.lane.target_green_number = 300;

    let start = PlayStartOptions { session_mode: SessionMode::GBattle, ..Default::default() };
    let import = || PlayPreloadSource::Import {
        library_db_path: boot.app_paths.library_db.clone(),
        viewer_library: None,
        verified_chart_bytes: None,
    };
    let load = |generation, source| {
        let options = play_preload_session_options(
            &boot.app_config,
            profile,
            start.key_options().resolve(SourceKeyMode::K7).modes().input(),
            start.clone(),
        );
        let pending = PendingPlayPreload::spawn(
            generation,
            chart_id,
            options,
            profile,
            source,
            Arc::default(),
            None,
        );
        pending.rx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap()
    };
    let initial = load(1, import());
    assert_eq!(initial.preloaded.skin_attempt.keys.source_key_mode(), Some(SourceKeyMode::K7));
    let cached = PlayPreloadSource::Cached {
        chart: Box::new(initial.preloaded.prepared_chart()),
        normalization_gain: initial.preloaded.chart_normalization_gain,
    };

    // Same arrangement reloads the cached chart's audio. Different arrangement reimports it.
    for (index, source) in [cached, import()].into_iter().enumerate() {
        let retry = load(index as u64 + 2, source);
        assert_eq!(Arc::ptr_eq(&retry.preloaded.chart, &initial.preloaded.chart), index == 0);
        let prepared = build_prepared_play_session_from_preloaded(
            retry.preloaded,
            profile,
            retry.session_options,
            Box::new(bmz_gameplay::input::backend::NullInputBackend),
        );
        let session = prepared.session;
        assert_eq!(session.chart.layout_key_mode().raw(), KeyMode::K14);
        assert_eq!(session.key_modes().input().raw(), KeyMode::K7);
        assert_eq!(session.target_green_number, 273);
        assert!(session.lanecover_enabled);
        assert!((session.lane_cover - 0.08).abs() < f32::EPSILON);
        assert!(session.lift_enabled);
        assert_eq!(session.lift, 0.5);
        assert_eq!(session.hsfix_index, 1);
    }
}

#[test]
fn failed_preload_keeps_the_request_generation_and_chart_identity() {
    let data = ProfileTestDir::new();
    let boot = data.boot();
    let pending = PendingPlayPreload::spawn(
        7,
        -1,
        PlaySessionOptions::default(),
        &boot.profile_config,
        PlayPreloadSource::Import {
            library_db_path: boot.app_paths.library_db.clone(),
            viewer_library: None,
            verified_chart_bytes: None,
        },
        Arc::default(),
        None,
    );
    let result = pending.rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!((result.generation, result.chart_id), (7, -1));
    assert!(result.result.is_err());
    assert!(pending.prepared_chart.get().is_none());
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
#[ignore = "requires an isolated Winit event loop and a CPAL output device; run alone"]
fn play_entry_install_and_ready_preserve_arrange_and_skin_attempt() {
    #[cfg(target_os = "windows")]
    use winit::platform::windows::EventLoopBuilderExtWindows;
    #[cfg(target_os = "linux")]
    use winit::platform::x11::EventLoopBuilderExtX11;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let mut previous = bmz_render::snapshot::KeyPressCounts::default();
    previous[0][0] = 8;
    previous[1][1] = 37;
    boot.score_db.add_key_presses(20240101, &previous).unwrap();
    let path = data.paths.data_dir.join("dp-options.bms");
    std::fs::write(&path, "#TITLE DP Options\n#BPM 120\n#WAV01 key.wav\n#00111:01\n#00121:01\n")
        .unwrap();
    std::fs::write(
        path.with_file_name("key.wav"),
        include_bytes!("../../../../../data/songs/sample-playable/key.wav"),
    )
    .unwrap();
    let chart_id =
        crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 0)
            .unwrap()
            .chart_id;
    let runtime = AudioRuntime::open(&boot.app_config.audio).unwrap();
    runtime.play().unwrap();
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        Some(runtime.clone()),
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

    let options = PlayStartOptions {
        arrange: ArrangeOption::Random,
        arrange_2p: ArrangeOption::Mirror,
        double_option: DoubleOption::Flip,
        session_mode: SessionMode::Autoplay,
        autoplay: true,
        ..Default::default()
    };

    // 1) Decide を経由しない Play 入場直後 (preload 未開始) でも arrange と skin_attempt が揃うこと。
    app.enter_play_scene(chart_id, options.clone(), app.decide_snapshot_for_chart(chart_id));
    let entered = app.play.last_play_snapshot.as_ref().unwrap();
    assert_eq!(entered.arrange, "RANDOM");
    assert_eq!(entered.arrange_2p, "MIRROR");
    assert_eq!(
        entered.skin_attempt.keys.double_option_index(),
        Some(crate::skin_extension::double_option_index(DoubleOption::Flip))
    );
    assert_eq!(
        entered.skin_attempt.session_mode_index,
        Some(crate::skin_extension::session_mode_index(SessionMode::Autoplay))
    );

    // 2) install_active_play 直後 (ロード完了〜READY前) でも skin_attempt / mode が欠けないこと。
    let prepared = crate::screens::play_start::prepare_play_session_for_chart_with_winit_input(
        &app.boot.library_db,
        &app.boot.app_config,
        &app.boot.profile_config,
        chart_id,
        options,
    )
    .unwrap();
    let expected_pattern = prepared.prepared.applied_arrange.pattern.clone().unwrap_or_default();
    assert!(!expected_pattern.is_empty());
    let key = prepared.prepared.score_key;
    let mut saved =
        crate::storage::score_db::fixture_score_record(4, bmz_core::clear::ClearType::Normal);
    saved.chart_sha256 = key.chart_sha256;
    saved.ln_policy = key.ln_policy;
    saved.double_option = key.double_option;
    saved.rule_mode = key.rule_mode.as_str().to_owned();
    saved.score.max_combo = 2;
    app.boot.score_db.insert_score(&saved).unwrap();
    let started = open_prepared_winit_play_session(&app.boot.score_db, &runtime, prepared).unwrap();
    app.install_active_play(chart_id, started);
    let installed = app.play.last_play_snapshot.as_ref().unwrap();
    assert_eq!(installed.arrange, "RANDOM");
    assert_eq!(installed.arrange_2p, "MIRROR");
    assert_eq!(installed.lane_shuffle_pattern, expected_pattern);
    let records = installed.skin_attempt.chart_records;
    assert_eq!(records.clear, 5);
    assert_eq!(records.play_count, 1);
    assert_eq!(records.max_combo, Some(2));
    assert_eq!(
        installed.skin_attempt.keys.double_option_index(),
        Some(crate::skin_extension::double_option_index(DoubleOption::Flip))
    );
    assert_eq!(
        installed.skin_attempt.session_mode_index,
        Some(crate::skin_extension::session_mode_index(SessionMode::Autoplay))
    );
    assert!(installed.ln_score_policy_index.is_some());
    assert!(!installed.score_save_enabled);
    assert_eq!(installed.key_press_totals.as_ref().unwrap().total, previous);

    // 3) READY 開始〜直後の consume_active_play (初回フレーム) でも NORMAL/OFF へ戻らないこと。
    app.consume_active_play();
    let ready = app.play.last_play_snapshot.as_ref().unwrap();
    assert!(ready.ready_elapsed_time.is_some());
    assert_eq!(ready.skin_attempt.chart_records, records);
    assert_eq!(ready.arrange, "RANDOM");
    assert_eq!(ready.arrange_2p, "MIRROR");
    assert_eq!(ready.lane_shuffle_pattern, expected_pattern);
    assert_eq!(
        ready.skin_attempt.keys.double_option_index(),
        Some(crate::skin_extension::double_option_index(DoubleOption::Flip))
    );
    assert_eq!(
        ready.skin_attempt.session_mode_index,
        Some(crate::skin_extension::session_mode_index(SessionMode::Autoplay))
    );
    assert!(ready.ln_score_policy_index.is_some());
    assert!(!ready.score_save_enabled);
    assert_eq!(ready.key_press_totals.as_ref().unwrap().total, previous);

    app.prepare_for_process_exit(false, "play entry test");
    assert_eq!(app.boot.score_db.key_press_totals(0).unwrap().total, previous);
}
