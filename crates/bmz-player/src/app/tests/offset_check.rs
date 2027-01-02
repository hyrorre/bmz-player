//! The timing check plays in the Select viewer and saves nothing by itself.

use bmz_core::key_mode::InputKeyMode;
use winit::event::ElementState;
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::platform::windows::EventLoopBuilderExtWindows;

use super::*;
use crate::app::arena_flow::state::{ArenaPhase, ArenaRuntime};
use crate::app::arena_flow::tests::FakePort;
use crate::config::profile_config::ProfileConfig;
use crate::ui::EguiLayer;
use crate::ui::offset_check::PanelRequest;

fn press(code: KeyCode) -> Stroke {
    Stroke {
        physical_key: PhysicalKey::Code(code),
        state: ElementState::Pressed,
        repeat: false,
        timestamp: DeviceTimestamp::MonotonicNs(1),
        text: None,
        native: false,
    }
}

fn check(app: &mut WinitApp) -> &mut crate::ui::offset_check::OffsetCheckUi {
    &mut app.ui.egui.as_mut().unwrap().offset_check
}

/// Rows of every table of the score and IR databases of the profile.
fn stored_rows(app: &WinitApp) -> Vec<(String, i64)> {
    let paths = &app.boot.profile_paths;
    [&paths.score_db, &paths.network_db]
        .into_iter()
        .flat_map(|path| {
            let db = rusqlite::Connection::open(path).unwrap();
            let tables: Vec<String> = db
                .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            tables
                .into_iter()
                .map(|table| {
                    let sql = format!("SELECT COUNT(*) FROM \"{table}\"");
                    let rows = db.query_row(&sql, [], |row| row.get(0)).unwrap();
                    (table, rows)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Everything a check must leave as it was.
struct Before {
    profile: ProfileConfig,
    file: Vec<u8>,
    rows: Vec<(String, i64)>,
}

fn snapshot_state(app: &WinitApp) -> Before {
    app.save_profile_config_now().unwrap();
    Before {
        profile: app.boot.profile_config.clone(),
        file: std::fs::read(&app.boot.profile_paths.profile_toml).unwrap(),
        rows: stored_rows(app),
    }
}

fn assert_restored(app: &mut WinitApp, before: &Before, dir: &std::path::Path, way: &str) {
    app.sync_offset_check();
    app.jobs.config_saver.flush();
    assert!(app.select_viewer.is_none() && !app.offset_check_playing(), "{way}");
    assert!(app.play.active_play.is_none() && app.play.pending_play_start.is_none(), "{way}");
    assert_eq!(app.view_state(), AppViewState::Select, "{way}");
    assert!(app.boot.profile_config.persisted_eq(&before.profile), "{way}");
    assert_eq!(std::fs::read(&app.boot.profile_paths.profile_toml).unwrap(), before.file, "{way}");
    assert_eq!(stored_rows(app), before.rows, "{way}");
    assert_eq!(app.select.selected_index, 0, "{way}");
    assert_eq!(app.select.session_mode, SessionMode::Normal, "{way}");
    assert_eq!(app.select.arrange_option, ArrangeOption::Mirror, "{way}");
    assert_eq!(app.select.gauge_auto_shift_option, GaugeAutoShiftConfig::BestClear, "{way}");
    assert!(!dir.exists(), "{way}: {dir:?}");
    assert!(!app.viewer_mode, "{way}");
}

/// Starts the check on 7 keys and returns the folder of its files.
fn begin(app: &mut WinitApp) -> PathBuf {
    check(app).begin_for_test(KeyMode::K7, 0);
    app.sync_offset_check();
    assert!(check(app).in_play(), "the play screen did not open");
    assert!(app.select_viewer.is_some());
    app.offset_check_play.as_ref().unwrap().dir.clone()
}

/// Waits for the chart to load and for the panel to show the value.
fn play(app: &mut WinitApp) {
    let deadline = Instant::now() + Duration::from_secs(30);
    // The value must not appear before the chart plays.
    let mut waited_before_playing = false;
    while app.play.active_play.is_none() || check(app).draft_for_test().is_none() {
        // Without a GPU surface the play skin never finishes loading.
        app.skin.scene_entry_waits.clear();
        app.poll_play_preload();
        app.consume_active_play();
        app.sync_offset_check();
        assert!(app.offset_check_playing(), "the check ended while loading");
        let playing = app.play.active_play.as_ref().is_some_and(|active| {
            active.running.session.state == bmz_gameplay::session::PlayState::Playing
        });
        if app.play.active_play.is_some() && !playing {
            waited_before_playing = true;
            assert!(check(app).draft_for_test().is_none(), "shown while loading");
        }
        assert!(
            Instant::now() < deadline,
            "the chart did not start: active {} pending {} preload {} shown {:?}",
            app.play.active_play.is_some(),
            app.play.pending_play_start.is_some(),
            app.play.pending_play_preload.is_some(),
            check(app).draft_for_test()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(waited_before_playing);
}

/// Holds the chart at `time_us` and presses the keyboard key of `lane`.
fn press_lane_at(app: &mut WinitApp, lane: Lane, time_us: i64) {
    let control = crate::config::play::lane_binding_for_chart(
        &app.boot.profile_config.input,
        InputKeyMode::K7,
    )
    .entries
    .into_iter()
    .find(|entry| entry.lane == lane && matches!(entry.control, PhysicalControl::KeyboardKey(_)))
    .expect("a keyboard key")
    .control;
    let active = app.play.active_play.as_mut().unwrap();
    let input = active.input.clone();
    assert!(active.running.gameplay.edit(move |session| {
        session.audio_clock.pause_at(TimeUs(time_us));
        session.audio_clock.running = true;
        for (kind, device) in [(InputKind::Press, 1), (InputKind::Release, 1)] {
            input.push_shared_event(DeviceInputEvent {
                device: DeviceId(device),
                control: control.clone(),
                kind,
                timestamp: DeviceTimestamp::Unknown,
                bounce_policy: Default::default(),
            });
        }
    }));
}

/// Waits until the panel counted `samples` presses.
fn wait_for_presses(app: &mut WinitApp, samples: usize) -> crate::offset_check::PressStats {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.consume_active_play();
        app.sync_offset_check();
        let presses = check(app).presses_for_test().unwrap();
        if presses.samples() >= samples {
            return presses;
        }
        assert!(Instant::now() < deadline, "no judged press");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Runs the fade out of the viewer to its end.
fn finish(app: &mut WinitApp) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.select_viewer.is_some() {
        app.advance_play_ending();
        app.sync_offset_check();
        assert!(Instant::now() < deadline, "the play screen did not close");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The BGM volume the running session schedules with, after its next frame.
fn session_bgm_volume(app: &mut WinitApp) -> f32 {
    std::thread::sleep(Duration::from_millis(50));
    app.consume_active_play();
    app.play.active_play.as_ref().unwrap().running.session.audio_mix.bgm_volume
}

/// The offset the running session plays with, after its next frame.
fn session_visual_us(app: &mut WinitApp) -> i64 {
    std::thread::sleep(Duration::from_millis(50));
    app.consume_active_play();
    app.play.active_play.as_ref().unwrap().running.session.offsets.visual_offset_us
}

#[test]
#[ignore = "creates a Winit event loop and opens the audio output; run alone with --ignored"]
fn the_check_plays_in_the_viewer_and_every_way_out_leaves_nothing() {
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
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
    app.viewer_mode = false;
    app.viewer_waiting = false;
    app.deferred_boot = None;
    #[allow(deprecated)]
    let window =
        event_loop.create_window(Window::default_attributes().with_visible(false)).unwrap();
    app.ui.egui = Some(EguiLayer::new(&window, false, vec![], app.jobs.ir_manual.clone()));
    app.window = Some(Arc::new(window));
    app.select.selected_index = 0;
    app.select.arrange_option = ArrangeOption::Mirror;
    app.select.gauge_auto_shift_option = GaugeAutoShiftConfig::BestClear;
    assert!(app.reopen_audio_output(), "an audio output device is required");
    // The check must neither adjust nor keep these from changing.
    app.boot.profile_config.judge.visual_offset_auto_adjust = true;
    app.boot.profile_config.judge.input_offset_us = 3_000;
    app.boot.profile_config.sync_active_play_mode();
    // Silent volumes do not stop a check.
    app.boot.profile_config.audio_mix.master_volume = 0;
    app.boot.profile_config.audio_mix.bgm_volume = 0;
    let dir = begin(&mut app);
    assert!(app.route_viewer_keyboard(&press(KeyCode::Escape)));
    finish(&mut app);
    assert!(!dir.exists());
    app.boot.profile_config.audio_mix.master_volume = 100;
    app.boot.profile_config.audio_mix.bgm_volume = 70;
    assert!(app.offset_check_available());
    let before = snapshot_state(&app);

    // Nothing starts while in an arena room.
    let mut room = ArenaRuntime::new(Box::new(FakePort::default()), 1);
    room.phase = ArenaPhase::Joined;
    app.arena.session = Some(room);
    assert!(!app.offset_check_available());
    check(&mut app).begin_for_test(KeyMode::K7, 0);
    app.sync_offset_check();
    assert!(app.select_viewer.is_none() && !app.offset_check_playing());
    check(&mut app).close();
    app.arena.session = None;
    assert!(app.offset_check_available());

    // Cancel while the chart is still loading.
    let dir = begin(&mut app);
    assert!(dir.join(crate::offset_check::CHART_FILE).is_file());
    assert!(app.route_viewer_keyboard(&press(KeyCode::Escape)));
    finish(&mut app);
    assert_restored(&mut app, &before, &dir, "escape while loading");
    assert!(check(&mut app).in_intro_for_test());

    // While it plays: fixed options, the edited offset reaches the session,
    // and the profile that would be saved stays.
    let dir = begin(&mut app);
    play(&mut app);
    let arrange = app.play.active_play.as_ref().unwrap().running.applied_arrange.clone();
    assert_eq!(
        (arrange.arrange, arrange.arrange_2p, arrange.double_option),
        (ArrangeOption::Normal, ArrangeOption::Normal, DoubleOption::Off)
    );
    // Played by the person, judged as usual, adjusting nothing.
    let session = &app.play.active_play.as_ref().unwrap().running.session;
    assert!(session.autoplay.is_none());
    assert!(!session.input_offset_auto_adjust_enabled);
    assert!(session.input_offset_auto_adjust.is_none());
    assert_eq!(session.offsets.input_offset_us, 3_000);
    // Not judged by the other rules in the background.
    let (sender, compared) = std::sync::mpsc::channel();
    let active = app.play.active_play.as_mut().unwrap();
    assert!(active.running.gameplay.edit(move |session| {
        sender.send(session.comparisons.len()).unwrap();
    }));
    assert_eq!(compared.recv_timeout(Duration::from_secs(5)), Ok(0));
    // The clicks are off at first and follow the checkbox, without a save.
    assert_eq!(session_bgm_volume(&mut app), 0.0);
    for (on, volume) in [(true, 0.7), (false, 0.0), (true, 0.7)] {
        check(&mut app).set_click_sound_for_test(on);
        app.sync_offset_check();
        assert_eq!(session_bgm_volume(&mut app), volume, "{on}");
    }
    // The notes of beats 4 and 5: 20 ms late, and 3 ms of input offset.
    press_lane_at(&mut app, Lane::Key1, 1_620_000);
    let presses = wait_for_presses(&mut app, 1);
    assert_eq!((presses.last_ms(), presses.average_ms()), (Some(23), Some(23)));
    assert!(app.route_viewer_keyboard(&press(KeyCode::ArrowUp)));
    app.sync_offset_check();
    assert_eq!(check(&mut app).draft_for_test(), Some(5_000));
    assert_eq!(session_visual_us(&mut app), 5_000);
    // The reading starts over, and the sound stays on.
    assert_eq!(check(&mut app).presses_for_test().unwrap().samples(), 0);
    assert_eq!(session_bgm_volume(&mut app), 0.7);
    // The offset keys of a controller move the same value; the automatic
    // adjustment key does nothing.
    let auto_adjust = app.boot.profile_config.judge.visual_offset_auto_adjust;
    assert!(app.apply_play_lane_action(PlayLaneAction::VisualOffsetDelta(-2)));
    assert!(app.apply_play_lane_action(PlayLaneAction::ToggleVisualOffsetAutoAdjust));
    assert_eq!(app.boot.profile_config.judge.visual_offset_auto_adjust, auto_adjust);
    app.sync_offset_check();
    assert_eq!(session_visual_us(&mut app), 3_000);
    // The new offset reached the session without switching the adjustment on.
    assert!(
        !app.play.active_play.as_ref().unwrap().running.session.input_offset_auto_adjust_enabled
    );
    // The visual offset has no part in the reading.
    press_lane_at(&mut app, Lane::Key2, 2_020_000);
    let presses = wait_for_presses(&mut app, 1);
    assert_eq!((presses.last_ms(), presses.samples()), (Some(23), 1));
    // Notes nobody pressed are not judged.
    let active = app.play.active_play.as_mut().unwrap();
    assert!(active.running.gameplay.edit(|session| {
        session.audio_clock.pause_at(TimeUs(20_000_000));
        session.audio_clock.running = true;
    }));
    std::thread::sleep(Duration::from_millis(50));
    app.consume_active_play();
    let snapshot = app.play.last_play_snapshot.as_ref().unwrap();
    assert_eq!((snapshot.combo, snapshot.hit_error_ring.sequence), (2, 2));
    app.queue_profile_config_save("test");
    app.jobs.config_saver.flush();
    assert_eq!(std::fs::read(&app.boot.profile_paths.profile_toml).unwrap(), before.file);
    // Seeking, pausing and reloading would restart the sound.
    let generation = app.play.active_play.as_ref().unwrap().input.generation();
    assert!(app.route_viewer_mouse_wheel(MouseScrollDelta::LineDelta(0.0, -1.0)));
    for code in [KeyCode::Space, KeyCode::F5, KeyCode::Home] {
        assert!(app.route_viewer_keyboard(&press(code)));
    }
    assert!(!app.viewer_paused);
    assert_eq!(app.play.active_play.as_ref().unwrap().input.generation(), generation);
    // Volume normalization lifts the quiet clicks as it would a quiet song, and
    // the unjudged notes are drawn.
    let active = app.play.active_play.as_mut().unwrap();
    assert_eq!(
        active.running.session.audio_mix.chart_normalization_gain,
        bmz_audio::loudness::MAX_PLAY_GAIN
    );
    assert!(active.running.gameplay.edit(|session| {
        session.audio_clock.pause_at(TimeUs(20_400_000));
        session.audio_clock.running = true;
    }));
    let deadline = Instant::now() + Duration::from_secs(10);
    while app
        .play
        .last_play_snapshot
        .as_ref()
        .is_none_or(|snapshot| snapshot.visible_notes.iter().all(|notes| notes.is_empty()))
    {
        app.consume_active_play();
        assert!(Instant::now() < deadline, "no note was drawn");
        std::thread::yield_now();
    }
    check(&mut app).request_for_test(PanelRequest::Cancel);
    app.sync_offset_check();
    finish(&mut app);
    assert_restored(&mut app, &before, &dir, "cancel button");

    // A new check starts with the clicks off again.
    let dir = begin(&mut app);
    play(&mut app);
    assert!(!check(&mut app).click_sound());
    assert_eq!(session_bgm_volume(&mut app), 0.0);
    assert!(app.route_viewer_keyboard(&press(KeyCode::Escape)));
    finish(&mut app);
    assert_restored(&mut app, &before, &dir, "second check");

    for way in ["escape", "focus lost", "audio reopen", "chart end", "play failed"] {
        let dir = begin(&mut app);
        play(&mut app);
        assert!(app.route_viewer_keyboard(&press(KeyCode::ArrowUp)));
        app.sync_offset_check();
        match way {
            "escape" => assert!(app.route_viewer_keyboard(&press(KeyCode::Escape))),
            "focus lost" => app.abort_offset_check(),
            "audio reopen" => assert!(app.reopen_audio_output()),
            "chart end" => {
                let active = app.play.active_play.as_mut().unwrap();
                assert!(active.running.gameplay.edit(|session| {
                    session.audio_clock.pause_at(TimeUs(700_000_000));
                    session.audio_clock.running = true;
                }));
                let deadline = Instant::now() + Duration::from_secs(10);
                while app.play.play_ending.is_none() {
                    app.consume_active_play();
                    assert!(Instant::now() < deadline, "the chart did not end");
                    std::thread::yield_now();
                }
            }
            _ => assert!(app.return_from_select_viewer()),
        }
        finish(&mut app);
        assert_restored(&mut app, &before, &dir, way);
        assert!(check(&mut app).in_intro_for_test(), "{way}");
    }

    // A decision is still offered when the window loses focus or the audio
    // changes while the screen fades out.
    for way in ["focus lost", "audio reopen"] {
        let dir = begin(&mut app);
        play(&mut app);
        assert!(app.route_viewer_keyboard(&press(KeyCode::ArrowUp)));
        check(&mut app).request_for_test(PanelRequest::Decide);
        app.sync_offset_check();
        assert!(app.select_viewer.is_some(), "{way}: still fading out");
        match way {
            "focus lost" => app.abort_offset_check(),
            _ => assert!(app.reopen_audio_output()),
        }
        assert!(app.select_viewer.is_none(), "{way}: closed at once");
        assert_restored(&mut app, &before, &dir, way);
        assert!(check(&mut app).confirming_for_test(), "{way}");
        check(&mut app).close();
    }

    // Deciding leads to the confirmation, and only applying changes anything.
    let dir = begin(&mut app);
    play(&mut app);
    assert!(app.route_viewer_keyboard(&press(KeyCode::ArrowUp)));
    check(&mut app).request_for_test(PanelRequest::Decide);
    app.sync_offset_check();
    finish(&mut app);
    assert_restored(&mut app, &before, &dir, "decide");
    assert!(check(&mut app).confirming_for_test());
    let mut applied = app.boot.profile_config.clone();
    check(&mut app).apply_for_test(&mut applied, &[KeyMode::K7]);
    assert_eq!(applied.play_mode_config(InputKeyMode::K7).visual_offset_us, 5_000);
    assert_eq!(
        applied.play_mode_config(InputKeyMode::K14),
        before.profile.play_mode_config(InputKeyMode::K14)
    );

    // Quitting during the check saves the profile from before it.
    let dir = begin(&mut app);
    play(&mut app);
    assert!(app.route_viewer_keyboard(&press(KeyCode::ArrowUp)));
    app.sync_offset_check();
    app.save_configs_for_exit(app.active_hispeed(), "game exit");
    assert!(!dir.exists());
    let saved: ProfileConfig =
        toml::from_str(&std::fs::read_to_string(&app.boot.profile_paths.profile_toml).unwrap())
            .unwrap();
    assert_eq!(saved.judge.visual_offset_us, before.profile.judge.visual_offset_us);
    assert_eq!(
        saved.play_mode_config(InputKeyMode::K7),
        before.profile.play_mode_config(InputKeyMode::K7)
    );
    assert_eq!(stored_rows(&app), before.rows);
}
