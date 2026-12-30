use super::*;
use bmz_core::key_mode::{InputKeyMode, LayoutKeyMode};

#[test]
fn smoke_play_frame_counter_only_exits_at_the_requested_count() {
    assert_eq!(count_smoke_play_frame(0, 3), (1, false));
    assert_eq!(count_smoke_play_frame(2, 3), (3, true));
    assert_eq!(count_smoke_play_frame(u32::MAX, 1), (u32::MAX, true));
}

#[test]
fn player_name_and_fps_are_applied_to_every_scene() {
    let mut scenes = [
        AppSceneSnapshot::Select(SelectSnapshot::default()),
        AppSceneSnapshot::Play(RenderSnapshot::default()),
        bmz_render::sample::sample_result_scene(),
    ];

    for scene in &mut scenes {
        apply_skin_runtime_info_to_scene(scene, "Test Player", 237);
        match scene {
            AppSceneSnapshot::Select(snapshot) => {
                assert_eq!(snapshot.player_name, "Test Player");
                assert_eq!(snapshot.current_fps, 237);
            }
            AppSceneSnapshot::Decide(snapshot) | AppSceneSnapshot::Play(snapshot) => {
                assert_eq!(snapshot.player_name, "Test Player");
                assert_eq!(snapshot.current_fps, 237);
            }
            AppSceneSnapshot::Result(snapshot) => {
                assert_eq!(snapshot.player_name, "Test Player");
                assert_eq!(snapshot.current_fps, 237);
            }
        }
    }
}

#[test]
fn active_play_visual_offset_sync_preserves_auto_adjusted_value() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);

    sync_active_play_offsets_to_profile(
        &mut profile,
        PlayOffsets { input_offset_us: 9_000, visual_offset_us: 1_000 },
        OffsetAutoAdjustTarget::Visual,
        true,
    );

    assert_eq!(profile.judge.visual_offset_us, 1_000);
    assert_eq!(crate::config::play::play_offsets_from_profile(&profile).visual_offset_us, 1_000);

    sync_active_play_offsets_to_profile(
        &mut profile,
        PlayOffsets { input_offset_us: 9_000, visual_offset_us: 2_000 },
        OffsetAutoAdjustTarget::Visual,
        false,
    );
    assert_eq!(profile.judge.visual_offset_us, 1_000);
    assert_eq!(profile.judge.input_offset_us, 0);
}

#[test]
fn active_play_input_offset_is_written_back_to_the_mode_that_was_played() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.normalize_play_mode_configs();
    profile.activate_play_mode(InputKeyMode::K14);
    profile.judge.visual_offset_us = 3_000;

    sync_active_play_offsets_to_profile(
        &mut profile,
        PlayOffsets { input_offset_us: -4_000, visual_offset_us: 9_000 },
        OffsetAutoAdjustTarget::Input,
        true,
    );
    profile.activate_play_mode(InputKeyMode::K7);

    let played = profile.play_mode_config(InputKeyMode::K14);
    assert_eq!(played.judge.unwrap().input_offset_us, -4_000);
    assert_eq!(played.visual_offset_us, 3_000, "only the adjusted offset is written");
    assert_eq!(profile.judge.input_offset_us, 0);
}

fn adjust_visual_offset_ms_for_test(profile: &mut ProfileConfig, key_mode: KeyMode, delta: i32) {
    profile.activate_play_mode(bmz_core::key_mode::PlayKeyModes::from_import(key_mode).input());
    assert!(crate::config::settings_registry::adjust_settings_value(
        profile,
        crate::config::settings_registry::SettingsEntryId::VisualOffsetMs,
        delta,
    ));
    profile.sync_active_play_mode();
}

#[test]
fn pending_play_visual_offset_change_updates_load_snapshot_through_realtime_sync() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    let mut last_play_snapshot = Some(RenderSnapshot::default());

    adjust_visual_offset_ms_for_test(&mut profile, KeyMode::K14, 8);
    sync_play_realtime_profile_settings(
        None,
        Some(InputKeyMode::K14),
        &mut last_play_snapshot,
        &profile,
    );
    let snapshot = last_play_snapshot.as_ref().unwrap();
    assert_eq!(snapshot.judge_timing_offset_ms, 8);
    assert!(!snapshot.judge_timing_auto_adjust);

    for enabled in [true, false] {
        profile.judge.visual_offset_auto_adjust = !profile.judge.visual_offset_auto_adjust;
        profile.activate_play_mode(InputKeyMode::K7);
        profile.judge.visual_offset_auto_adjust = !enabled;
        sync_play_realtime_profile_settings(
            None,
            Some(InputKeyMode::K14),
            &mut last_play_snapshot,
            &profile,
        );
        assert_eq!(last_play_snapshot.as_ref().unwrap().judge_timing_auto_adjust, enabled);
        profile.activate_play_mode(InputKeyMode::K14);
    }
}

#[test]
fn prepared_play_visual_offset_change_updates_session_and_snapshot_before_worker_start() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    let session = crate::screens::play_session::build_game_session(
        std::sync::Arc::new(app_test_chart()),
        &profile,
        crate::screens::play_session::PlaySessionOptions::default(),
    );
    let key_mode = session.key_modes().input().raw();
    let mut gameplay = crate::gameplay_runtime::GameplayClient::new(session);
    let applied_arrange = crate::screens::play_session::AppliedArrange::default();
    let mut last_play_snapshot = Some(RenderSnapshot::default());

    adjust_visual_offset_ms_for_test(&mut profile, key_mode, 5);
    sync_play_realtime_profile_settings(
        Some((&mut gameplay, &applied_arrange)),
        None,
        &mut last_play_snapshot,
        &profile,
    );
    assert_eq!(gameplay.prepared_session().unwrap().offsets.visual_offset_us, 5_000);
    assert_eq!(last_play_snapshot.as_ref().unwrap().judge_timing_offset_ms, 5);

    for enabled in [true, false] {
        profile.judge.visual_offset_auto_adjust = !profile.judge.visual_offset_auto_adjust;
        profile.play.show_replay_inputs = enabled;
        sync_play_realtime_profile_settings(
            Some((&mut gameplay, &applied_arrange)),
            None,
            &mut last_play_snapshot,
            &profile,
        );
        let session = gameplay.prepared_session().unwrap();
        assert_eq!(session.show_replay_inputs, enabled);
        assert_eq!(session.input_offset_auto_adjust_enabled, enabled);
        assert_eq!(last_play_snapshot.as_ref().unwrap().judge_timing_auto_adjust, enabled);
    }
}

#[test]
fn realtime_profile_sync_resets_timing_auto_adjust_when_either_offset_changes() {
    use bmz_gameplay::session::InputOffsetAutoAdjustState;

    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.judge.visual_offset_auto_adjust = true;
    let session = crate::screens::play_session::build_game_session(
        std::sync::Arc::new(app_test_chart()),
        &profile,
        crate::screens::play_session::PlaySessionOptions::default(),
    );
    let key_mode = session.key_modes().input().raw();
    let mut gameplay = crate::gameplay_runtime::GameplayClient::new(session);
    let applied_arrange = crate::screens::play_session::AppliedArrange::default();
    let mut last_play_snapshot = None;
    let pending = InputOffsetAutoAdjustState { sum_delta_us: -31_000, count: 7 };
    let empty = InputOffsetAutoAdjustState::default();

    for (visual_delta_ms, input_offset_us, expected) in
        [(0, 0, pending), (5, 0, empty), (0, 3_000, empty)]
    {
        assert!(gameplay.edit(move |session| session.input_offset_auto_adjust = Some(pending)));
        if visual_delta_ms != 0 {
            adjust_visual_offset_ms_for_test(&mut profile, key_mode, visual_delta_ms);
        }
        profile.judge.input_offset_us = input_offset_us;
        sync_play_realtime_profile_settings(
            Some((&mut gameplay, &applied_arrange)),
            None,
            &mut last_play_snapshot,
            &profile,
        );
        let session = gameplay.prepared_session().unwrap();
        assert_eq!(session.input_offset_auto_adjust, Some(expected));
        assert_eq!(session.offsets.input_offset_us, input_offset_us);
    }

    // Switching the adjusted value also starts over.
    assert!(gameplay.edit(move |session| {
        session.input_offset_auto_adjust = Some(pending);
        session.pending_input_offset_delta_us = 1_000;
    }));
    profile.judge.auto_adjust_target = crate::config::profile_config::AutoAdjustTarget::Input;
    sync_play_realtime_profile_settings(
        Some((&mut gameplay, &applied_arrange)),
        None,
        &mut last_play_snapshot,
        &profile,
    );
    let session = gameplay.prepared_session().unwrap();
    assert_eq!(session.input_offset_auto_adjust_target, OffsetAutoAdjustTarget::Input);
    assert_eq!(session.input_offset_auto_adjust, Some(empty));
    assert_eq!(session.pending_input_offset_delta_us, 0);

    // Turning the adjustment off drops a queued step.
    assert!(gameplay.edit(move |session| session.pending_input_offset_delta_us = 1_000));
    profile.judge.visual_offset_auto_adjust = false;
    sync_play_realtime_profile_settings(
        Some((&mut gameplay, &applied_arrange)),
        None,
        &mut last_play_snapshot,
        &profile,
    );
    assert_eq!(gameplay.prepared_session().unwrap().pending_input_offset_delta_us, 0);
}

#[test]
fn realtime_profile_sync_updates_show_hidden_notes_on_session_and_snapshot() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.show_hidden_notes = false;
    let session = crate::screens::play_session::build_game_session(
        std::sync::Arc::new(app_test_chart()),
        &profile,
        crate::screens::play_session::PlaySessionOptions::default(),
    );
    let mut gameplay = crate::gameplay_runtime::GameplayClient::new(session);
    let applied_arrange = crate::screens::play_session::AppliedArrange::default();
    let mut last_play_snapshot = Some(RenderSnapshot::default());

    for enabled in [true, false] {
        profile.play.show_hidden_notes = enabled;
        sync_play_realtime_profile_settings(
            Some((&mut gameplay, &applied_arrange)),
            None,
            &mut last_play_snapshot,
            &profile,
        );
        assert_eq!(gameplay.prepared_session().unwrap().show_hidden_notes, enabled);
        assert_eq!(last_play_snapshot.as_ref().unwrap().show_hidden_notes, enabled);
    }
}

#[test]
fn pending_play_uses_preload_input_before_session_install() {
    use bmz_core::input::InputKind;
    use bmz_gameplay::input::backend::InputBackend;

    let preload_input = SharedInputBackend::default();
    assert!(play_input_backend_for_context(None, false, None, Some(&preload_input)).is_none());

    let selected = play_input_backend_for_context(None, true, None, Some(&preload_input)).unwrap();
    crate::input::winit::handle_key_parts(
        &selected,
        PhysicalKey::Code(KeyCode::KeyZ),
        ElementState::Pressed,
        false,
    );

    let events = preload_input.clone().drain_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, InputKind::Press);
}

#[test]
fn pending_play_input_updates_keybeam_before_session_install() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let binding = crate::config::play::lane_binding_for_chart_with_slots(
        &profile.input,
        InputKeyMode::K7,
        Default::default(),
    );
    let mut visual = PendingPlayVisualInput::new(binding, false);
    let press = physical_key_to_device_input(
        PhysicalKey::Code(KeyCode::KeyZ),
        ElementState::Pressed,
        false,
    )
    .unwrap();

    visual.apply_event(&press, TimeUs(100_000));
    let mut snapshot = RenderSnapshot::default();
    crate::screens::play_snapshot::refresh_pending_play_input_visuals(
        &mut snapshot,
        bmz_core::key_mode::LayoutKeyMode::K7,
        visual.lane_keyon_started_at,
        visual.lane_keyoff_started_at,
        visual.lane_scratch_angle_delta_ms,
        visual.scratch_motion,
        TimeUs(150_000),
    );

    assert_eq!(snapshot.keyon_ms[Lane::Key1.index()], Some(50));
    assert_eq!(snapshot.keyoff_ms[Lane::Key1.index()], None);

    let release = physical_key_to_device_input(
        PhysicalKey::Code(KeyCode::KeyZ),
        ElementState::Released,
        false,
    )
    .unwrap();
    visual.apply_event(&release, TimeUs(160_000));
    crate::screens::play_snapshot::refresh_pending_play_input_visuals(
        &mut snapshot,
        LayoutKeyMode::K7,
        visual.lane_keyon_started_at,
        visual.lane_keyoff_started_at,
        visual.lane_scratch_angle_delta_ms,
        visual.scratch_motion,
        TimeUs(175_000),
    );
    assert_eq!(snapshot.keyon_ms[Lane::Key1.index()], None);
    assert_eq!(snapshot.keyoff_ms[Lane::Key1.index()], Some(15));
}

#[test]
fn pending_play_input_state_hands_off_without_resetting_keybeam_timer() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let binding = crate::config::play::lane_binding_for_chart_with_slots(
        &profile.input,
        InputKeyMode::K7,
        Default::default(),
    );
    let mut visual = PendingPlayVisualInput::new(binding, false);
    let press = physical_key_to_device_input(
        PhysicalKey::Code(KeyCode::KeyZ),
        ElementState::Pressed,
        false,
    )
    .unwrap();
    let input = SharedInputBackend::default();
    input.push_shared_event(press);
    visual.drain_pending(&input, TimeUs(100_000));
    let mut session = crate::screens::play_session::build_game_session(
        std::sync::Arc::new(app_test_chart()),
        &profile,
        crate::screens::play_session::PlaySessionOptions::default(),
    );

    handoff_pending_play_visual_input(&mut session, &input, &mut visual, TimeUs(150_000));
    let mut snapshot = RenderSnapshot { play_elapsed_time: TimeUs(150_000), ..Default::default() };
    crate::screens::play_snapshot::refresh_play_skin_visuals_with_input_elapsed(
        &mut snapshot,
        &session,
        TimeUs(150_000),
    );

    assert_eq!(session.lane_keyon_started_at[Lane::Key1.index()], Some(TimeUs(100_000)));
    assert_eq!(snapshot.keyon_ms[Lane::Key1.index()], Some(50));
    assert!(input.clone().drain_events().is_empty());
}

#[test]
fn pending_gamepad_axis_reaches_ready_even_after_last_placeholder_frame() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let control = PhysicalControl::GamepadButton("Axis2+".into());
    let binding = LaneBinding {
        entries: vec![bmz_gameplay::input::binding::BindingEntry {
            device: None,
            control: control.clone(),
            lane: Lane::Scratch,
            scratch_direction: Some(ScratchDirection::Up),
        }],
    };
    let event = |kind| DeviceInputEvent {
        device: DeviceId(2),
        control: control.clone(),
        kind,
        timestamp: DeviceTimestamp::Unknown,
        bounce_policy: InputBouncePolicy::AnalogScratch,
    };
    let lane = Lane::Scratch.index();
    for (early, release, suppress) in
        [(true, false, false), (false, false, false), (true, true, false), (false, false, true)]
    {
        let mut session = crate::screens::play_session::build_game_session(
            std::sync::Arc::new(app_test_chart()),
            &profile,
            crate::screens::play_session::PlaySessionOptions::default(),
        );
        let mut visual = PendingPlayVisualInput::new(binding.clone(), suppress);
        let input = SharedInputBackend::default();
        input.push_shared_event(event(InputKind::Press));
        if early {
            visual.drain_pending(&input, TimeUs(100_000));
            assert_eq!(visual.lane_keyon_started_at[lane], Some(TimeUs(100_000)));
        }
        if release {
            input.push_shared_event(event(InputKind::Release));
        }
        handoff_pending_play_visual_input(&mut session, &input, &mut visual, TimeUs(150_000));
        let held = !release && !suppress;
        let start = if early { TimeUs(100_000) } else { TimeUs(150_000) };
        assert_eq!(session.lane_keyon_started_at[lane], held.then_some(start));
        assert_eq!(session.lane_keyoff_started_at[lane], release.then_some(TimeUs(150_000)));
        assert_eq!(session.lane_key_hold[lane].is_analog(), held);
        assert!(input.clone().drain_events().is_empty());
    }
}

#[test]
fn pending_play_input_suppresses_human_keybeam_for_full_autoplay() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let binding = crate::config::play::lane_binding_for_chart_with_slots(
        &profile.input,
        InputKeyMode::K7,
        Default::default(),
    );
    let mut visual = PendingPlayVisualInput::new(binding, true);
    let press = physical_key_to_device_input(
        PhysicalKey::Code(KeyCode::KeyZ),
        ElementState::Pressed,
        false,
    )
    .unwrap();

    visual.apply_event(&press, TimeUs(100_000));

    assert_eq!(visual.lane_keyon_started_at[Lane::Key1.index()], None);
}

#[test]
fn play_control_hold_state_rebuilds_from_pressed_controls() {
    let input = crate::config::play_input::default_profile_input();
    let play_input = play_option_input_for(&input, KeyMode::K7);
    let keyboard =
        |control: &str| (W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey(control.to_string()));
    let pressed = HashSet::from([keyboard("Q"), keyboard("W"), keyboard("E")]);

    assert_eq!(
        play_control_hold_state_from_pressed_inputs(&pressed, &play_input),
        (true, true, true)
    );

    let pressed = HashSet::from([keyboard("Q")]);
    assert_eq!(
        play_control_hold_state_from_pressed_inputs(&pressed, &play_input),
        (true, false, false)
    );

    let pressed = HashSet::from([keyboard("W")]);
    assert_eq!(
        play_control_hold_state_from_pressed_inputs(&pressed, &play_input),
        (false, true, false)
    );
}

#[test]
fn speed_key_press_and_release_scale_the_chart_clock_and_speed_pcm() {
    use bmz_audio::clock::AudioClock;
    use bmz_audio::command::AudioEngineHandle;
    use bmz_audio::engine::AudioEngine;
    use bmz_audio::sample::DecodedSample;
    use bmz_core::freq::FreqAudioMode;

    let chart = bmz_chart::import::import_chart_bytes_with_random_source(
        Path::new("speed.bms"),
        b"#TITLE Speed\n#BPM 120\n#WAV01 a.wav\n#00111:01\n",
        bmz_chart::import::BmsRandomSource::Seed(None),
        false,
    )
    .unwrap()
    .chart;
    let id = chart.sounds[0].id;
    let mut engine = AudioEngine::new(8_000);
    engine.insert_sample(
        id,
        DecodedSample { channels: 1, sample_rate: 8_000, frames: vec![0.003; 80] },
    );
    engine.prepare_chart_audio(&chart, FreqAudioMode::Speed, 50, || false).unwrap();
    let mut clock = AudioClock::with_position(8_000, 0, 0, Arc::default(), true);
    clock.set_playback_rate_percent(50);
    let handle = AudioEngineHandle::new(engine);
    let mut processor = handle.processor();
    let input = crate::config::play_input::default_profile_input();
    let play_input = play_option_input_for(&input, KeyMode::K7);
    let key = (W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey("3".into()));
    let mut pressed = HashSet::from([key.clone()]);
    for (expected_rate, expected_frames) in [(100, 80), (50, 160)] {
        let rate = effective_autoplay_replay_playback_rate(&pressed, Some(&play_input), 50);
        let change = clock.set_playback_rate_percent(rate).unwrap();
        assert_eq!(clock.playback_rate_percent(), expected_rate);
        assert!(handle.apply_playback_rate_change(change));
        assert!(handle.play_now(id, 1.0, false));
        let mut output = [0.0; 322];
        assert!(processor.render_stereo(0, &mut output));
        assert!(output[..expected_frames * 2].iter().all(|&pcm| pcm == 0.003));
        assert!(output[expected_frames * 2..].iter().all(|&pcm| pcm == 0.0));
        pressed.remove(&key);
    }
    let low = HashSet::from([(W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey("1".into()))]);
    let high = HashSet::from([(W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey("4".into()))]);
    assert_eq!(effective_autoplay_replay_playback_rate(&low, Some(&play_input), 50), 25);
    assert_eq!(effective_autoplay_replay_playback_rate(&high, Some(&play_input), 200), 300);
}

#[test]
fn playback_rate_keys_require_full_autoplay_or_replay() {
    use crate::gameplay_runtime::PlaySessionObservation;
    use crate::screens::play_session::{PlaySessionOptions, build_game_session};
    use bmz_core::key_mode::SourceKeyMode;

    let profile = ProfileConfig::new_default("default", "Default", 1);
    for (session_mode, double_option, auto_scratch, replay, expected) in [
        (SessionMode::Normal, DoubleOption::Off, false, false, false),
        (SessionMode::Normal, DoubleOption::Off, true, false, false),
        (SessionMode::Normal, DoubleOption::BattleAutoScratch, false, false, false),
        (SessionMode::GBattle, DoubleOption::Off, false, false, false),
        (SessionMode::GBattle, DoubleOption::Off, true, false, false),
        (SessionMode::Autoplay, DoubleOption::Off, false, false, true),
        (SessionMode::AutoplayBattle, DoubleOption::Off, false, false, true),
        (SessionMode::Normal, DoubleOption::Off, false, true, true),
        (SessionMode::Normal, DoubleOption::BattleAutoScratch, false, true, true),
    ] {
        let mut options = PlaySessionOptions {
            session_mode,
            double_option,
            replay_player: replay.then(Default::default),
            ..Default::default()
        };
        options.assist.auto_scratch = auto_scratch;
        let mut chart = app_test_chart();
        chart.metadata.key_modes =
            options.key_options().resolve(SourceKeyMode::new(KeyMode::K7)).modes();
        let session = build_game_session(std::sync::Arc::new(chart), &profile, options);
        let observation = PlaySessionObservation::from_session(&session);
        assert_eq!(
            session_uses_playback_rate_keys(&observation),
            expected,
            "{session_mode:?} {double_option:?} auto_scratch={auto_scratch} replay={replay}"
        );
    }
}

#[test]
fn autoplay_replay_speed_keys_use_top_row_hold_priority() {
    let keyboard =
        |control: &str| (W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey(control.to_string()));
    let input = crate::config::play_input::default_profile_input();
    let play_input = play_option_input_for(&input, KeyMode::K7);
    assert_eq!(
        autoplay_replay_playback_rate_from_pressed_inputs(&HashSet::new(), Some(&play_input)),
        100
    );
    for (control, expected) in [
        ("1", 25),
        ("Numpad1", 25),
        ("2", 50),
        ("Numpad2", 50),
        ("3", 200),
        ("Numpad3", 200),
        ("4", 300),
        ("Numpad4", 300),
    ] {
        assert_eq!(
            autoplay_replay_playback_rate_from_pressed_inputs(
                &HashSet::from([keyboard(control)]),
                Some(&play_input),
            ),
            expected
        );
    }
    assert_eq!(
        autoplay_replay_playback_rate_from_pressed_inputs(
            &HashSet::from([keyboard("4"), keyboard("2"),]),
            Some(&play_input),
        ),
        50
    );
    assert_eq!(
        autoplay_replay_playback_rate_from_pressed_inputs(
            &HashSet::from([(DeviceId(7), PhysicalControl::GamepadButton("1".to_string()),)]),
            Some(&play_input),
        ),
        100
    );
}

#[test]
fn autoplay_replay_speed_keys_defer_to_current_play_bindings() {
    let keyboard =
        |control: &str| (W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey(control.to_string()));
    let mut input = crate::config::play_input::default_profile_input();
    apply_play_binding(
        &mut input,
        KeyMode::K7,
        KeyBindingTarget::Key { lane: LaneConfig::Key1, slot: KeyBindingSlot::KeyboardPrimary },
        "1",
    )
    .unwrap();
    apply_play_binding(
        &mut input,
        KeyMode::K7,
        KeyBindingTarget::Action {
            action: InputActionConfig::E4,
            slot: KeyBindingSlot::KeyboardPrimary,
        },
        "3",
    )
    .unwrap();
    let play_input = play_option_input_for(&input, KeyMode::K7);

    assert_eq!(
        autoplay_replay_playback_rate_from_pressed_inputs(
            &HashSet::from([keyboard("1")]),
            Some(&play_input),
        ),
        100
    );
    assert_eq!(
        autoplay_replay_playback_rate_from_pressed_inputs(
            &HashSet::from([keyboard("3")]),
            Some(&play_input),
        ),
        100
    );
    assert_eq!(
        autoplay_replay_playback_rate_from_pressed_inputs(
            &HashSet::from([keyboard("1"), keyboard("2")]),
            Some(&play_input),
        ),
        50
    );
    assert!(!is_unassigned_autoplay_replay_playback_rate_key(
        PhysicalKey::Code(KeyCode::Digit1),
        Some(&play_input),
    ));
    assert!(is_unassigned_autoplay_replay_playback_rate_key(
        PhysicalKey::Code(KeyCode::Numpad1),
        Some(&play_input),
    ));
    assert!(is_unassigned_autoplay_replay_playback_rate_key(
        PhysicalKey::Code(KeyCode::Digit2),
        Some(&play_input),
    ));
    assert!(is_unassigned_autoplay_replay_playback_rate_key(
        PhysicalKey::Code(KeyCode::Numpad2),
        Some(&play_input),
    ));

    apply_play_binding(
        &mut input,
        KeyMode::K7,
        KeyBindingTarget::Key { lane: LaneConfig::Key1, slot: KeyBindingSlot::KeyboardSecondary },
        "Numpad1",
    )
    .unwrap();
    let play_input = play_option_input_for(&input, KeyMode::K7);
    assert_eq!(
        autoplay_replay_playback_rate_from_pressed_inputs(
            &HashSet::from([keyboard("Numpad1")]),
            Some(&play_input),
        ),
        100
    );
    assert!(!is_unassigned_autoplay_replay_playback_rate_key(
        PhysicalKey::Code(KeyCode::Numpad1),
        Some(&play_input),
    ));
}

#[test]
fn autoplay_replay_speed_keys_override_remapped_play_shortcuts() {
    for &action in crate::config::profile_config::PLAY_KEYBOARD_SHORTCUT_ACTIONS {
        for slot in [KeyBindingSlot::KeyboardPrimary, KeyBindingSlot::KeyboardSecondary] {
            for (control, key, rate) in [
                ("1", KeyCode::Digit1, 25),
                ("2", KeyCode::Digit2, 50),
                ("3", KeyCode::Digit3, 200),
                ("4", KeyCode::Digit4, 300),
            ] {
                let mut input = crate::config::play_input::default_profile_input();
                let target = KeyBindingTarget::Action { action, slot };
                apply_play_binding(&mut input, KeyMode::K7, target, control).unwrap();
                let pressed = HashSet::from([(
                    W_KEYBOARD_DEVICE_ID,
                    PhysicalControl::KeyboardKey(control.to_string()),
                )]);
                let play_input = play_option_input_for(&input, KeyMode::K7);
                assert!(is_unassigned_autoplay_replay_playback_rate_key(
                    PhysicalKey::Code(key),
                    Some(&play_input),
                ));
                assert_eq!(
                    autoplay_replay_playback_rate_from_pressed_inputs(&pressed, Some(&play_input)),
                    rate,
                );
                assert!(
                    keyboard_lane_action(
                        &ControlInputEvent::keyboard_parts(
                            PhysicalKey::Code(key),
                            ElementState::Pressed,
                            false,
                        ),
                        &input,
                    )
                    .is_some()
                );

                clear_play_binding(&mut input, KeyMode::K7, target).unwrap();
                let play_input = play_option_input_for(&input, KeyMode::K7);
                assert!(is_unassigned_autoplay_replay_playback_rate_key(
                    PhysicalKey::Code(key),
                    Some(&play_input),
                ));
                assert_eq!(
                    autoplay_replay_playback_rate_from_pressed_inputs(&pressed, Some(&play_input)),
                    rate,
                );
            }
        }
    }
}

#[test]
fn play_control_hold_state_keeps_legacy_and_default_e1_fallbacks() {
    let mut legacy_input = crate::config::play_input::default_profile_input();
    legacy_input.ui.bindings.retain(|entry| entry.action != Some(InputActionConfig::E1));
    legacy_input.start_key = Some("E".to_string());
    let legacy_play_input = play_option_input_for(&legacy_input, KeyMode::K7);
    let legacy_pressed =
        HashSet::from([(W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey("E".to_string()))]);
    assert_eq!(
        play_control_hold_state_from_pressed_inputs(&legacy_pressed, &legacy_play_input),
        (true, false, true)
    );

    legacy_input.start_key = None;
    let fallback_play_input = play_option_input_for(&legacy_input, KeyMode::K7);
    let fallback_pressed =
        HashSet::from([(W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey("Q".to_string()))]);
    assert_eq!(
        play_control_hold_state_from_pressed_inputs(&fallback_pressed, &fallback_play_input),
        (true, false, false)
    );
}

#[test]
fn egui_keyboard_routing_switches_to_play_only_for_e1_e2_controls_and_holds() {
    let input = crate::config::play_input::default_profile_input();
    let mut play_input = play_option_input_for(&input, KeyMode::K7);
    let keyboard = |control: &str| PhysicalControl::KeyboardKey(control.to_string());

    assert!(keyboard_input_bypasses_egui(
        true,
        false,
        false,
        false,
        Some(&keyboard("Q")),
        Some(&play_input),
    ));
    assert!(keyboard_input_bypasses_egui(
        true,
        false,
        false,
        false,
        Some(&keyboard("W")),
        Some(&play_input),
    ));
    assert!(!keyboard_input_bypasses_egui(
        true,
        false,
        false,
        false,
        Some(&keyboard("ArrowLeft")),
        Some(&play_input),
    ));
    assert!(keyboard_input_bypasses_egui(
        true,
        true,
        false,
        false,
        Some(&keyboard("ArrowLeft")),
        Some(&play_input),
    ));
    assert!(keyboard_input_bypasses_egui(
        true,
        false,
        true,
        false,
        Some(&keyboard("ArrowUp")),
        Some(&play_input),
    ));
    assert!(!keyboard_input_bypasses_egui(
        false,
        false,
        false,
        false,
        Some(&keyboard("Q")),
        Some(&play_input),
    ));
    assert!(keyboard_input_bypasses_egui(
        false,
        false,
        false,
        true,
        Some(&keyboard("ArrowLeft")),
        Some(&play_input),
    ));

    play_input.binding.entries.push(bmz_gameplay::input::binding::BindingEntry {
        device: Some(W_KEYBOARD_DEVICE_ID),
        control: keyboard("Q"),
        lane: Lane::Key1,
        scratch_direction: None,
    });
    assert!(!keyboard_input_bypasses_egui(
        true,
        false,
        false,
        false,
        Some(&keyboard("Q")),
        Some(&play_input),
    ));
}

#[test]
fn raw_keyboard_is_blocked_only_by_practice_overlay_without_e1_e2_hold() {
    assert!(egui_blocks_raw_play_keyboard(true, false, false));
    assert!(!egui_blocks_raw_play_keyboard(true, true, false));
    assert!(!egui_blocks_raw_play_keyboard(true, false, true));
    assert!(!egui_blocks_raw_play_keyboard(false, false, false));
}

#[test]
fn window_keyboard_capture_is_exclusive_only_in_practice() {
    assert!(!egui_blocks_window_keyboard_route(true, false, false, true));
    assert!(egui_blocks_window_keyboard_route(true, true, false, false));
    assert!(egui_blocks_window_keyboard_route(true, true, false, true));
    assert!(!egui_blocks_window_keyboard_route(true, true, true, true));
}

#[test]
fn non_play_keyboard_is_blocked_only_when_egui_consumes_it() {
    assert!(!egui_blocks_window_keyboard_route(false, false, false, false));
    assert!(egui_blocks_window_keyboard_route(false, false, false, true));
}

#[test]
fn play_ready_is_blocked_while_e1_or_e2_is_held() {
    assert!(!play_ready_blocked_by_control_holds(false, false));
    assert!(play_ready_blocked_by_control_holds(true, false));
    assert!(play_ready_blocked_by_control_holds(false, true));
    assert!(play_ready_blocked_by_control_holds(true, true));
}

#[test]
fn quick_retry_input_is_routed_only_during_play_ending() {
    assert!(should_route_quick_retry_input(true, false, true));
    assert!(!should_route_quick_retry_input(true, false, false));
    assert!(!should_route_quick_retry_input(false, false, true));
    assert!(!should_route_quick_retry_input(true, true, true));
}

#[test]
fn play_ready_waits_one_second_after_last_e1_or_e2_hold() {
    let last_control_hold_at = Instant::now();

    assert!(play_ready_blocked_by_recent_control_hold(
        Some(last_control_hold_at),
        last_control_hold_at + Duration::from_millis(999)
    ));
    assert!(play_ready_blocked_by_recent_control_hold(
        Some(last_control_hold_at),
        last_control_hold_at + Duration::from_secs(1)
    ));
    assert!(!play_ready_blocked_by_recent_control_hold(
        Some(last_control_hold_at),
        last_control_hold_at + Duration::from_millis(1_001)
    ));
}

#[test]
fn play_ready_has_no_release_delay_without_prior_control_hold() {
    assert!(!play_ready_blocked_by_recent_control_hold(None, Instant::now()));
}

#[test]
fn practice_config_play_exit_uses_the_same_leave_path_as_escape() {
    assert!(play_exit_should_leave_practice(Some(PracticePhase::Config)));
    assert!(!play_exit_should_leave_practice(Some(PracticePhase::Playing)));
    assert!(!play_exit_should_leave_practice(None));
}

#[test]
fn play_analog_lane_cover_delta_maps_scratch_bindings() {
    let gamepad_keys = SceneInputResolver::from_profile(
        &ProfileConfig::new_default("default", "Default", 1).input,
    );

    let input = ProfileConfig::new_default("default", "Default", 1).input;
    let play_input = play_option_input_for(&input, KeyMode::K7);
    // プレイ用 SCR 設定で tick ごとに方向を解決する (Scratch Down を正とする)。
    let delta = |axis: &str, ticks: i32| {
        input_resolve::resolve_axis_tick(
            &gamepad_keys,
            Some(&play_input),
            crate::input::gamepad::GamepadSlotMap::default(),
            DeviceId(16),
            axis,
            ticks,
        )
        .play_scroll
    };
    assert_eq!(delta("Axis1", 4), Some(-4));
    assert_eq!(delta("Axis1", -4), Some(4));
    assert_eq!(delta("Axis2", -4), None);
    assert_eq!(delta("Axis1", 0), None);
}

#[test]
fn play_analog_green_number_uses_opposite_direction_from_lane_cover() {
    assert_eq!(green_number_change_from_analog_steps(1), GreenNumberChange::Up);
    assert_eq!(green_number_change_from_analog_steps(-1), GreenNumberChange::Down);
}

#[test]
fn play_exit_hold_timer_uses_beatoraja_default_duration() {
    let default_hold = Duration::from_millis(1_000);
    let start = Instant::now();
    let mut held_since = None;

    update_play_exit_hold_started_at(&mut held_since, true, false, start);
    assert!(held_since.is_none());

    update_play_exit_hold_started_at(&mut held_since, true, true, start);
    assert_eq!(held_since, Some(start));
    assert!(!play_exit_hold_elapsed(held_since, start + default_hold / 2, default_hold));
    assert!(play_exit_hold_elapsed(held_since, start + default_hold, default_hold));

    update_play_exit_hold_started_at(&mut held_since, false, true, start + default_hold);
    assert!(held_since.is_none());
}

#[test]
fn play_exit_hold_timer_allows_zero_ms_and_one_ms_durations() {
    let start = Instant::now();
    let mut held_since = None;

    update_play_exit_hold_started_at(&mut held_since, true, false, start);
    assert!(!play_exit_hold_elapsed(held_since, start, Duration::ZERO));

    update_play_exit_hold_started_at(&mut held_since, true, true, start);
    assert_eq!(held_since, Some(start));
    assert!(play_exit_hold_elapsed(held_since, start, Duration::ZERO));
    assert!(!play_exit_hold_elapsed(held_since, start, Duration::from_millis(1)));
    assert!(play_exit_hold_elapsed(
        held_since,
        start + Duration::from_millis(1),
        Duration::from_millis(1),
    ));
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn play_exit_hold_zero_ms_exits_immediately_on_e1_e2_chord() {
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    boot.profile_config.play.play_exit_hold_ms = 0;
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

    // プレイ開始待ち中: E1+E2 押下イベント時点でフレーム更新を待たず中断する。
    let snapshot = RenderSnapshot::default();
    app.play.pending_play_start = Some(PendingPlayStart::from_snapshot(
        1,
        PlayStartOptions::default(),
        &snapshot,
        &app.boot.profile_config,
        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        Default::default(),
    ));
    app.play.last_play_snapshot = Some(snapshot);
    app.play.play_option_input =
        Some(play_option_input_for(&app.boot.profile_config.input, KeyMode::K7));

    let e1_press = app.test_device_input(
        W_KEYBOARD_DEVICE_ID,
        &PhysicalControl::KeyboardKey("Q".into()),
        true,
        false,
    );
    assert!(!app.update_play_hold_controls(&e1_press).stopped);
    let e2_press = app.test_device_input(
        W_KEYBOARD_DEVICE_ID,
        &PhysicalControl::KeyboardKey("W".into()),
        true,
        false,
    );
    assert!(app.update_play_hold_controls(&e2_press).stopped);
    assert!(app.play.play_ending.is_some());
    assert!(app.play.play_exit_hold_started_at.is_none());

    // 決定画面: E1+E2 押下イベント時点でフレーム更新を待たずキャンセルする。
    app.play.play_ending = None;
    app.play.pending_play_start = None;
    app.play.pending_decide = Some(Box::new(DecideTransition {
        chart_id: 1,
        options: Default::default(),
        launch: DecideLaunch::Play,
        started_at: Instant::now(),
        fadeout_started_at: None,
        cancel: false,
        exit: DecideExit::Fadeout,
        snapshot: Default::default(),
        title_override: None,
    }));
    app.input.start_held = true;
    app.input.select_held = false;
    assert!(app.update_decide_cancel_control_state(&e1_press));
    assert!(!app.play.pending_decide.as_ref().unwrap().cancel);

    app.input.select_held = true;
    assert!(app.update_decide_cancel_control_state(&e2_press));
    let decide = app.play.pending_decide.as_ref().unwrap();
    assert!(decide.cancel);
    assert!(decide.fadeout_started_at.is_some());

    // Viewer 待機中: E1+E2 同時押しで即座に終了遷移へ入る。
    app.play.pending_decide = None;
    app.play.play_ending = None;
    app.viewer_mode = true;
    app.viewer_waiting = true;
    app.input.select_e_action_holds.insert(InputActionConfig::E1);
    app.input.select_e_action_holds.insert(InputActionConfig::E2);
    assert!(app.sync_viewer_wait_exit_holds());
    assert!(app.play.play_exit_hold_started_at.is_none());
}

#[test]
fn play_exit_chord_requires_e2_and_e3() {
    assert!(play_exit_chord_pressed(true, true));
    assert!(!play_exit_chord_pressed(true, false));
    assert!(!play_exit_chord_pressed(false, true));
    assert!(!play_exit_chord_pressed(false, false));
}

fn pre_start_scene() -> PreStartRearrangeScene {
    PreStartRearrangeScene {
        e3_shortcut_enabled: true,
        eligible: true,
        ready_started: false,
        play_ending: false,
        active_play: true,
        pending_play_start: true,
    }
}

#[test]
fn pre_start_rearrange_retries_now_after_install_and_defers_while_loading() {
    use PreStartRearrangeAction::{Defer, Ignore, RetryNow};
    let loaded = pre_start_scene();
    let loading = PreStartRearrangeScene { active_play: false, ..loaded };

    assert_eq!(pre_start_rearrange_action(true, false, loaded), RetryNow);
    assert_eq!(pre_start_rearrange_action(true, false, loading), Defer);
    // No fresh press (held or key repeat): nothing happens.
    assert_eq!(pre_start_rearrange_action(false, false, loaded), Ignore);
    assert_eq!(pre_start_rearrange_action(false, false, loading), Ignore);
}

#[test]
fn pre_start_rearrange_leaves_e2_e3_abort_alone() {
    let loaded = pre_start_scene();
    let loading = PreStartRearrangeScene { active_play: false, ..loaded };
    for scene in [loaded, loading] {
        assert_eq!(pre_start_rearrange_action(true, true, scene), PreStartRearrangeAction::Ignore);
    }
    // The chord itself is still the abort.
    assert!(play_exit_chord_pressed(true, true));
}

#[test]
fn pre_start_rearrange_ignores_ineligible_or_started_play() {
    let base = pre_start_scene();
    for scene in [
        PreStartRearrangeScene { e3_shortcut_enabled: false, ..base },
        PreStartRearrangeScene { eligible: false, ..base },
        PreStartRearrangeScene { ready_started: true, ..base },
        PreStartRearrangeScene { play_ending: true, ..base },
        PreStartRearrangeScene { pending_play_start: false, ..base },
        PreStartRearrangeScene { active_play: false, pending_play_start: false, ..base },
    ] {
        assert_eq!(
            pre_start_rearrange_action(true, false, scene),
            PreStartRearrangeAction::Ignore,
            "{scene:?}"
        );
    }
}

#[test]
fn pre_start_rearrange_request_is_applied_only_once_the_session_is_installed() {
    let loaded = pre_start_scene();
    let loading = PreStartRearrangeScene { active_play: false, ..loaded };

    assert!(pre_start_rearrange_request_due(true, loaded));
    assert!(!pre_start_rearrange_request_due(false, loaded));
    assert!(!pre_start_rearrange_request_due(true, loading));
    // Turning the setting off drops a request recorded earlier.
    assert!(!pre_start_rearrange_request_due(
        true,
        PreStartRearrangeScene { e3_shortcut_enabled: false, ..loaded }
    ));
    assert!(!pre_start_rearrange_request_due(
        true,
        PreStartRearrangeScene { eligible: false, ..loaded }
    ));
    assert!(!pre_start_rearrange_request_due(
        true,
        PreStartRearrangeScene { ready_started: true, ..loaded }
    ));
    assert!(!pre_start_rearrange_request_due(
        true,
        PreStartRearrangeScene { play_ending: true, ..loaded }
    ));
}

#[test]
fn pre_start_rearrange_is_off_when_the_setting_is_off() {
    let off = PreStartRearrangeScene { e3_shortcut_enabled: false, ..pre_start_scene() };
    for scene in [off, PreStartRearrangeScene { active_play: false, ..off }] {
        assert_eq!(pre_start_rearrange_action(true, false, scene), PreStartRearrangeAction::Ignore);
    }
}

fn quick_retry_facts() -> QuickRetryEndingFacts {
    QuickRetryEndingFacts {
        failed: false,
        pre_start_abort: true,
        course: false,
        practice: false,
        autoplay: false,
        viewer: false,
        autoplay_folder: false,
        replay: false,
    }
}

#[test]
fn quick_retry_is_accepted_for_failed_and_pre_start_abort_endings() {
    use QuickRetryEnding::{Failed, PreStartAbort};
    let base = quick_retry_facts();
    assert_eq!(quick_retry_ending(base), Some(PreStartAbort));
    assert_eq!(
        quick_retry_ending(QuickRetryEndingFacts { failed: true, pre_start_abort: false, ..base }),
        Some(Failed)
    );
    // An ending that is neither (a normal finish) never accepts quick retry.
    assert_eq!(quick_retry_ending(QuickRetryEndingFacts { pre_start_abort: false, ..base }), None);
}

#[test]
fn quick_retry_is_refused_outside_single_normal_play() {
    let base = quick_retry_facts();
    for facts in [
        QuickRetryEndingFacts { course: true, ..base },
        QuickRetryEndingFacts { practice: true, ..base },
        QuickRetryEndingFacts { autoplay: true, ..base },
        QuickRetryEndingFacts { viewer: true, ..base },
        QuickRetryEndingFacts { autoplay_folder: true, ..base },
        QuickRetryEndingFacts { replay: true, ..base },
        QuickRetryEndingFacts { failed: true, pre_start_abort: false, course: true, ..base },
        QuickRetryEndingFacts { failed: true, pre_start_abort: false, practice: true, ..base },
        QuickRetryEndingFacts { failed: true, pre_start_abort: false, autoplay: true, ..base },
        QuickRetryEndingFacts { failed: true, pre_start_abort: false, replay: true, ..base },
    ] {
        assert_eq!(quick_retry_ending(facts), None, "{facts:?}");
    }
}

#[test]
fn quick_retry_notices_split_helper_end_from_the_obs_lifecycle() {
    use QuickRetryOrigin::{Played, PreStartAbort, PreStartRearrange};
    // Played: both notified. Pre-start abort: nothing played, but PLAY_ENDED was already
    // sent, so OBS still gets the retry. Pre-start rearrange: nothing was ended at all.
    for (origin, helper_play_end, obs_retry) in
        [(Played, true, true), (PreStartAbort, false, true), (PreStartRearrange, false, false)]
    {
        assert_eq!(
            quick_retry_notices(origin),
            QuickRetryNotices { helper_play_end, obs_retry },
            "{origin:?}"
        );
    }
}

fn settled_arrange(seed: i64, random: i32) -> AppliedArrange {
    AppliedArrange {
        arrange: crate::select_options::ArrangeOption::Random,
        seed: Some(seed),
        bms_random_choices: vec![random],
        bms_switch_choices: vec![3],
        ..AppliedArrange::default()
    }
}

#[test]
fn retry_arrange_source_prefers_the_active_session() {
    let active = settled_arrange(1, 1);
    let saved = settled_arrange(2, 2);
    assert_eq!(retry_arrange_source(Some(&active), Some(&saved)), Some(&active));
    assert_eq!(retry_arrange_source(None, Some(&saved)), Some(&saved));
    assert_eq!(retry_arrange_source(Some(&active), None), Some(&active));
    assert_eq!(retry_arrange_source(None, None), None);
}

#[test]
fn saved_arrange_same_retry_keeps_seed_and_random_choices() {
    let saved = settled_arrange(4242, 5);
    let mut options = PlayStartOptions::default();
    apply_retry_arrange(&mut options, &saved, ResultRetryMode::SameArrange);
    assert_eq!(options.arrange_seed, Some(4242));
    assert_eq!(options.bms_random_choices, Some(vec![5]));
    assert_eq!(options.bms_switch_choices, Some(vec![3]));
}

#[test]
fn saved_arrange_different_retry_keeps_options_but_rerolls_the_pattern() {
    let mut saved = settled_arrange(4242, 5);
    saved.pattern = Some(vec![1, 2, 3]);
    let mut options = PlayStartOptions::default();
    apply_retry_arrange(&mut options, &saved, ResultRetryMode::DifferentArrange);
    assert_eq!(options.arrange, crate::select_options::ArrangeOption::Random);
    assert_eq!(options.arrange_pattern, None);
    assert_eq!(options.arrange_seed, None);
    assert_eq!(options.bms_random_choices, None);
}

#[test]
fn decide_control_action_skips_with_1p_and_2p_decide_keys() {
    let keys = select_keys_with_full_2p_bindings();

    assert_eq!(decide_control_action("Z", &keys), Some(DecideAction::Confirm));
    assert_eq!(decide_control_action("M", &keys), Some(DecideAction::Confirm));
    assert_eq!(decide_control_action("P2K7", &keys), Some(DecideAction::Confirm));
    assert_eq!(decide_control_action("S", &keys), None);
    assert_eq!(decide_control_action("P2K6", &keys), None);
}

#[test]
fn play_control_hold_state_treats_e4_as_e1() {
    let input = crate::config::play_input::default_profile_input();
    let play_input = play_option_input_for(&input, KeyMode::K7);
    let keyboard =
        |control: &str| (W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey(control.to_string()));

    // 既定のE4はR。
    let pressed = HashSet::from([keyboard("R")]);
    assert_eq!(
        play_control_hold_state_from_pressed_inputs(&pressed, &play_input),
        (true, false, false)
    );
    let pressed = HashSet::from([keyboard("R"), keyboard("W")]);
    assert_eq!(
        play_control_hold_state_from_pressed_inputs(&pressed, &play_input),
        (true, true, false)
    );
    assert!(play_input.is_action(
        W_KEYBOARD_DEVICE_ID,
        &PhysicalControl::KeyboardKey("R".to_string()),
        InputActionConfig::E1,
    ));
    assert!(!play_input.is_action(
        W_KEYBOARD_DEVICE_ID,
        &PhysicalControl::KeyboardKey("Q".to_string()),
        InputActionConfig::E4,
    ));
}

#[test]
fn play_option_control_toggles_floating_with_e4_and_e2() {
    let input = crate::config::play_input::default_profile_input();
    let keys = SceneInputResolver::from_profile(&input);
    let play_input = play_option_input_for(&input, KeyMode::K7);

    // E2 hold中にE4、E4 hold中にE2のどちらでも切替。
    assert_eq!(
        keyboard_play_option("R", false, true, &keys, &play_input, &input),
        Some(PlayOptionControl::ToggleHispeedMode)
    );
    assert_eq!(
        keyboard_play_option("W", true, false, &keys, &play_input, &input),
        Some(PlayOptionControl::ToggleHispeedMode)
    );
}

#[test]
fn play_skin_input_mirrors_e4_to_e1_only_in_play() {
    let mut skin_input = SkinLogicalInputSnapshot::default();
    skin_input.held[3] = true;
    skin_input.lua_input.e_buttons[3] = true;

    let mut play = AppSceneSnapshot::Play(Default::default());
    apply_skin_logical_input_to_scene(&mut play, skin_input);
    let AppSceneSnapshot::Play(play) = play else { unreachable!() };
    assert!(play.skin_input.held[0]);
    assert!(play.skin_input.held[3]);
    assert_eq!(play.skin_input.lua_input.e_buttons, [false, false, false, true]);

    let mut decide = AppSceneSnapshot::Decide(Default::default());
    apply_skin_logical_input_to_scene(&mut decide, skin_input);
    let AppSceneSnapshot::Decide(decide) = decide else { unreachable!() };
    assert!(!decide.skin_input.held[0]);
}

#[test]
fn play_e1_hold_survives_releasing_one_of_e1_and_e4() {
    let input = crate::config::play_input::default_profile_input();
    let play_input = play_option_input_for(&input, KeyMode::K7);
    let key = |control: &str| PhysicalControl::KeyboardKey(control.to_string());
    let both = HashSet::from([(W_KEYBOARD_DEVICE_ID, key("Q")), (W_KEYBOARD_DEVICE_ID, key("R"))]);
    let only_e4 = HashSet::from([(W_KEYBOARD_DEVICE_ID, key("R"))]);

    // Qを離してもRを押していればE1 holdを維持する (解放前後どちらの集合でも)。
    for pressed in [&both, &only_e4] {
        assert_eq!(
            play_e1_held_after_input(pressed, &play_input, W_KEYBOARD_DEVICE_ID, &key("Q"), false),
            Some(true)
        );
    }
    assert_eq!(
        play_e1_held_after_input(
            &HashSet::new(),
            &play_input,
            W_KEYBOARD_DEVICE_ID,
            &key("R"),
            false
        ),
        Some(false)
    );
    assert_eq!(
        play_e1_held_after_input(&both, &play_input, W_KEYBOARD_DEVICE_ID, &key("W"), true),
        None
    );
}
