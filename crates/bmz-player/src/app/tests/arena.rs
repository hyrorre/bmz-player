//! App-level checks of the arena room: what does not start while in one, leaving it and the
//! answers to the network task. The task is replaced by [`FakePort`]; nothing is sent anywhere.

use bmz_arena::{Action, ArenaCommand, ArenaEvent};
use bmz_arena_proto::{
    AbortReason, AttemptId, CloseReason, ErrorCode, Phase, PlayEndReason, PlayId,
};
use bmz_gameplay::session::{PlayState, advance_session_frame};
use winit::event::ElementState;
use winit::keyboard::{KeyCode, PhysicalKey};
#[cfg(windows)]
use winit::platform::windows::EventLoopBuilderExtWindows;
#[cfg(target_os = "linux")]
use winit::platform::x11::EventLoopBuilderExtX11;

use super::*;
use crate::app::arena_flow::battle::{LivePlay, Reservation, StartRun};
use crate::app::arena_flow::state::{ArenaPhase, ArenaPort, ArenaRuntime};
use crate::app::arena_flow::tests::{FakePort, room_snapshot};
use crate::app::input_runtime::ControlInputEvent;

pub(in crate::app) fn with_select_app(test: impl FnOnce(Box<WinitApp>, i64, &std::path::Path)) {
    with_select_app_and_loop(|app, chart_id, path, _| test(app, chart_id, path));
}

pub(in crate::app) fn with_select_app_and_loop(
    test: impl FnOnce(Box<WinitApp>, i64, &std::path::Path, &mut EventLoop<AppUserEvent>),
) {
    let mut event_loop =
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
    test(app, chart_id, &path, &mut event_loop);
}

pub(in crate::app) fn join(app: &mut WinitApp) -> FakePort {
    let port = FakePort::default();
    let mut session = ArenaRuntime::new(Box::new(port.clone()), 1);
    session.phase = ArenaPhase::Joined;
    session.snapshot = port.snapshot();
    app.arena.session = Some(session);
    port
}

fn hold_escape(app: &mut WinitApp, pressed: bool) {
    let state = if pressed { ElementState::Pressed } else { ElementState::Released };
    let event = ControlInputEvent::keyboard_parts(PhysicalKey::Code(KeyCode::Escape), state, false);
    app.input.track_control(&event);
    assert_eq!(app.input.keyboard_key_held("Escape"), pressed);
}

fn assert_nothing_started(app: &WinitApp) {
    assert!(app.play.pending_play_preload.is_none());
    assert!(app.play.pending_play_start.is_none());
    assert!(app.play.pending_decide.is_none());
    assert!(app.play.active_play.is_none());
    assert!(app.play.active_course.is_none());
    assert!(app.play.practice_session.is_none());
    assert!(app.select.autoplay_folder.is_none());
    assert!(!app.select.ir_battle.active);
}

/// Each entry says itself why nothing starts: a missing gate shows as a missing message, even
/// when the entry would not have started anything here.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn no_entry_starts_a_play_in_a_room() {
    use crate::app::play_flow_launch_preload::ChartPlaySourcePolicy;
    use crate::storage::replay::ReplayFile;

    with_select_app(|mut app, chart_id, path| {
        join(&mut app);
        let blocked =
            Localizer::new(app.boot.profile_config.ui.locale()).text("toast-arena-play-blocked");
        let unavailable =
            Localizer::new(app.boot.profile_config.ui.locale()).text("arena-error-unsupported");
        type Entry = (&'static str, Box<dyn Fn(&mut WinitApp)>);
        let replay =
            || ReplayFile::new([0; 32], 1, None, ArrangeOption::Normal, None, None, vec![]);
        let file = path.to_path_buf();
        let viewer_file = file.clone();
        let entries: Vec<Entry> = vec![
            (
                "chart",
                Box::new(move |app| {
                    app.start_chart_with_policy(
                        chart_id,
                        ChartPlaySourcePolicy::AutoRefreshOnHashChange,
                    )
                }),
            ),
            ("practice", Box::new(move |app| app.enter_practice(chart_id, Default::default()))),
            ("practice round", Box::new(|app| app.start_practice_round())),
            ("autoplay folder", Box::new(|app| app.start_autoplay_folder_selected())),
            ("next of the autoplay folder", Box::new(|app| app.advance_autoplay_folder())),
            ("random select", Box::new(move |app| app.start_random_select(&[chart_id]))),
            ("course", Box::new(|app| app.start_course(1))),
            (
                "arranged course",
                Box::new(|app| app.start_course_with_arrange(1, Vec::new(), false)),
            ),
            (
                "course replay",
                Box::new(|app| app.start_course_replay_with_auto_advance(1, 1, false)),
            ),
            ("next course chart", Box::new(|app| app.start_next_course_chart())),
            ("random mix", Box::new(|app| app.start_random_mix())),
            ("external replay", Box::new(move |app| app.start_external_replay(Ok(replay())))),
            (
                "replay options",
                Box::new(move |app| {
                    let options = app.play_start_options();
                    app.start_replay_chart_with_options(chart_id, options, true)
                }),
            ),
            (
                "replay slot of a chart",
                Box::new(move |app| {
                    app.try_start_replay_for_chart(chart_id, 0, true);
                }),
            ),
            (
                "replay slot of the row",
                Box::new(|app| {
                    app.start_replay_for_selected(0);
                }),
            ),
            ("select viewer", Box::new(move |app| app.open_select_viewer(&file).unwrap())),
            (
                "viewer chart",
                Box::new(move |app| app.play_viewer_chart(&viewer_file, 0, false).unwrap()),
            ),
            ("ir battle", Box::new(|app| app.start_selected_battle())),
            (
                "ir battle panel",
                Box::new(|app| {
                    app.open_select_ir_battle();
                }),
            ),
            (
                "boot chart",
                Box::new(move |app| {
                    app.start_boot_chart_with_presentation(
                        chart_id,
                        true,
                        false,
                        None,
                        None,
                        PlayEntryPresentation::Normal,
                    );
                }),
            ),
            (
                "dropped file",
                Box::new({
                    let path = path.to_path_buf();
                    move |app| app.open_dropped_file(&path)
                }),
            ),
            ("retry", Box::new(|app| app.retry_last_chart_with_mode(ResultRetryMode::SameArrange))),
            (
                "course retry",
                Box::new(|app| app.retry_course_with_mode(ResultRetryMode::SameArrange)),
            ),
            (
                "result click retry",
                Box::new(|app| app.apply_result_action(ResultAction::Retry, false)),
            ),
        ];
        app.play.last_started_chart_id = Some(chart_id);
        for (name, entry) in &entries {
            app.smoke.left_overlay_toast = None;
            entry(&mut app);
            let shown = app.smoke.left_overlay_toast.as_ref().map(|toast| toast.message.clone());
            assert_eq!(shown.as_deref(), Some(blocked.as_str()), "{name}");
            assert_nothing_started(&app);
            assert!(!app.arena.refused_start, "{name} reached the lowest level");
        }
        assert!(!app.can_open_select_drop());

        // Deciding on a chart says that a battle cannot start yet.
        let mut row = select_chart_row(chart_id as usize);
        row.chart.as_mut().unwrap().chart_id = chart_id;
        app.select.select_items = vec![SelectItem::Chart(row)];
        app.select.selected_index = 0;
        app.smoke.left_overlay_toast = None;
        app.enter_or_play_selected();
        let shown = app.smoke.left_overlay_toast.take().map(|toast| toast.message);
        assert_eq!(shown, Some(unavailable));
        assert_nothing_started(&app);

        // The lowest level: an entry without a gate still starts nothing.
        app.start_play_preload(chart_id, app.play_start_options());
        assert!(app.play.pending_play_preload.is_none());
        assert!(app.arena.refused_start);
        app.poll_arena();
        assert!(!app.arena.refused_start);
        assert_nothing_started(&app);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_result_is_left_with_key5_and_key7_held() {
    with_select_app(|mut app, chart_id, _| {
        join(&mut app);
        app.result.finished_play = Some(debug_boot_finished_play_session());
        app.play.last_started_chart_id = Some(chart_id);
        app.begin_result_exit(ResultExitAction::HeldLanes);
        app.result.result_key5_held = true;
        app.result.result_key7_held = true;
        app.result.result_exit.as_mut().unwrap().started_at =
            Instant::now() - Duration::from_secs(60);
        app.advance_result_exit();
        assert!(app.result.finished_play.is_none(), "the result is left");
        assert_nothing_started(&app);
        assert!(!app.arena.refused_start);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn the_long_press_of_a_room_leaves_it_and_does_not_close_the_app() {
    with_select_app(|mut app, _, _| {
        app.boot.profile_config.select.exit_hold_ms = 0;
        let port = join(&mut app);
        app.select.select_exit_requested = true;
        assert!(!app.should_exit_app_via_select_hold(), "the room is left instead");
        assert_eq!(port.commands().len(), 1);
        assert!(app.arena.escape_guard);
        // The guard is consulted before the request: while Escape is held nothing closes.
        hold_escape(&mut app, true);
        app.select.select_exit_requested = true;
        assert!(!app.should_exit_via_select_hold());
        assert!(!app.select.select_exit_requested);
        port.push(1, ArenaEvent::Closed { reason: CloseReason::Left });
        app.poll_arena();
        assert!(app.arena.session.is_none());
        assert_eq!(app.arena.notice, Some("arena-end-left"));
        app.select.select_exit_requested = true;
        assert!(!app.should_exit_app_via_select_hold());
        hold_escape(&mut app, false);
        app.select.select_exit_requested = true;
        assert!(app.should_exit_app_via_select_hold(), "the next press closes the app");
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_room_closed_under_a_held_escape_keeps_the_app_open() {
    with_select_app(|mut app, _, _| {
        app.boot.profile_config.select.exit_hold_ms = 0;
        let port = join(&mut app);
        hold_escape(&mut app, true);
        app.select.select_exit_requested = true;
        port.push(1, ArenaEvent::Closed { reason: CloseReason::HostLeft });
        app.poll_arena();
        assert!(!app.should_exit_app_via_select_hold());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn the_app_answers_the_network_task_every_frame() {
    with_select_app(|mut app, _, _| {
        let port = join(&mut app);
        app.poll_arena();
        assert!(matches!(port.all_commands().as_slice(), [ArenaCommand::Status(status)]
                if status.can_start && status.reason.is_none()));
        port.push(
            1,
            ArenaEvent::PrepareStart {
                attempt_id: Default::default(),
                sha256: Default::default(),
                rules: Default::default(),
            },
        );
        app.smoke.left_overlay_toast = None;
        app.poll_arena();
        assert!(matches!(
            port.commands().as_slice(),
            [ArenaCommand::PrepareResult { ok: false, error: Some(ErrorCode::ChartMismatch), .. }]
        ));
        assert!(app.smoke.left_overlay_toast.is_some());
        port.stop();
        app.poll_arena();
        assert!(app.arena.session.is_none());
        assert_eq!(app.arena.notice, Some("arena-end-stopped"));
    });
}

/// An entry is confirmed only when the app says it is still on the song select.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn an_entry_answered_outside_the_select_is_given_back() {
    with_select_app(|mut app, _, _| {
        app.arena.relay =
            crate::app::arena_flow::state::ArenaRelay::from_env(Some("http://127.0.0.1:1".into()));
        let _port = join(&mut app);
        app.arena.session.as_mut().unwrap().phase = ArenaPhase::Entering;
        app.select.select_exit_requested = true;
        app.poll_arena();
        assert!(app.arena.session.is_none());
        assert_eq!(app.arena.notice, Some("arena-end-not-in-select"));
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn the_end_of_the_app_gives_the_seat_back() {
    with_select_app(|mut app, _, _| {
        let port = join(&mut app);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        runtime.block_on(app.arena_shutdown());
        assert!(app.arena.session.is_none());
        assert!(port.released());
    });
}

/// What was waiting to start a play by itself is dropped at the entry.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn an_entry_drops_what_would_start_without_input() {
    with_select_app(|mut app, _, _| {
        let (_tx, rx) = std::sync::mpsc::channel();
        app.jobs.dropped_replay = Some(play_flow_replay::DroppedReplay { rx, cancelled: false });
        app.select.ir_battle.active = true;
        app.select.ir_battle.hold_started_at = Some(Instant::now());
        join(&mut app);
        app.arena.session.as_mut().unwrap().phase = ArenaPhase::Entering;
        app.arena.relay =
            crate::app::arena_flow::state::ArenaRelay::from_env(Some("http://127.0.0.1:1".into()));
        app.poll_arena();
        assert_eq!(app.arena.session.as_ref().unwrap().phase, ArenaPhase::Joined);
        assert!(app.jobs.dropped_replay.as_ref().unwrap().cancelled);
        assert!(!app.select.ir_battle.active);
        assert!(app.select.ir_battle.hold_started_at.is_none());
    });
}

/// The entries that say nothing, or are reached from the middle of a play.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn silent_and_in_play_entries_are_closed_in_a_room() {
    with_select_app(|mut app, chart_id, _| {
        join(&mut app);
        let blocked =
            Localizer::new(app.boot.profile_config.ui.locale()).text("toast-arena-play-blocked");
        let unavailable =
            Localizer::new(app.boot.profile_config.ui.locale()).text("arena-error-unsupported");

        // Skin events. None of them changes the session mode: 15 would otherwise set it to
        // normal play.
        app.set_session_mode(SessionMode::Practice);
        let mode = app.select.session_mode;
        let mut row = select_chart_row(chart_id as usize);
        row.chart.as_mut().unwrap().chart_id = chart_id;
        app.select.select_items = vec![SelectItem::Chart(row)];
        app.select.selected_index = 0;
        for (event, expected) in [(15, &unavailable), (16, &blocked), (315, &blocked)] {
            app.smoke.left_overlay_toast = None;
            app.execute_select_skin_event(event, 1);
            let shown = app.smoke.left_overlay_toast.take().map(|toast| toast.message);
            assert_eq!(shown.as_ref(), Some(expected), "event {event}");
            assert_eq!(app.select.session_mode, mode, "event {event}");
            assert_nothing_started(&app);
            assert!(!app.arena.refused_start, "event {event}");
        }

        // A replay fetched from the IR stays unused.
        // The sender is gone, so a poll that looked would drop the receiver.
        let (_, rx) = std::sync::mpsc::channel();
        app.select.ir_battle.pending = Some(rx);
        app.poll_select_ir_battle_replay();
        assert!(app.select.ir_battle.pending.is_some(), "not even looked at");
    });
}

/// The room is told the settings, and in the room no UI moves FREQ below 0. The profile is only
/// written by what the player does.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_room_is_told_the_settings_and_does_not_lower_freq() {
    use crate::config::settings_registry::SettingsEntryId;
    use crate::select_detail_options::DetailOptionDef;

    with_select_app(|mut app, _, _| {
        app.boot.profile_config.play.freq_semitones = -3;
        app.boot.profile_config.play.assist.bpm_guide = true;
        let port = join(&mut app);
        app.poll_arena();
        let commands = port.all_commands();
        let [ArenaCommand::Status(status)] = commands.as_slice() else { panic!("{commands:?}") };
        assert_eq!(status.extras.freq, -3);
        assert_eq!(status.extras.assists, bmz_arena_proto::assist::BPM_GUIDE);
        assert!(app.arena_overlay_lines().iter().any(|line| line.contains("-3")));

        // The writers of FREQ on the select screen: the panel, the LR2 slider and the settings
        // folder. The BMZ menu is not run here.
        let freq = DetailOptionDef::for_setting(SettingsEntryId::Freq).unwrap();
        app.adjust_detail_setting(freq, -1);
        app.set_freq_from_lr2_pitch_slider(0.0);
        assert_eq!(app.boot.profile_config.play.freq_semitones, -3);
        app.begin_settings_edit(SettingsEntryId::Freq);
        app.adjust_settings_edit(-1);
        assert_eq!(app.boot.profile_config.play.freq_semitones, -3);
        app.adjust_settings_edit(1);
        assert_eq!(app.boot.profile_config.play.freq_semitones, -2);
        app.set_freq_from_lr2_pitch_slider(0.5);
        assert_eq!(app.boot.profile_config.play.freq_semitones, 0);
        app.adjust_settings_edit(-1);
        app.adjust_detail_setting(freq, -1);
        assert_eq!(app.boot.profile_config.play.freq_semitones, 0);
        app.select.settings_edit = None;

        port.push(1, ArenaEvent::Closed { reason: CloseReason::Left });
        app.poll_arena();
        assert!(app.arena.session.is_none());
        assert_eq!(app.boot.profile_config.play.freq_semitones, 0);
        app.adjust_detail_setting(freq, -1);
        assert_eq!(app.boot.profile_config.play.freq_semitones, -1, "outside a room");
    });
}

/// The local chart API only reads: a room does not close it.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn the_selected_chart_can_be_asked_for_in_a_room() {
    use crate::app::chart_query::Query;

    with_select_app(|mut app, chart_id, _| {
        let chart = app.boot.library_db.list_charts_by_ids(&[chart_id]).unwrap().remove(0);
        let mut row = select_chart_row(1);
        row.chart = Some(chart);
        app.select.select_items = vec![SelectItem::Chart(row)];
        app.select.selected_index = 0;
        assert!(app.chart_query_snapshot(Query::Selected).is_ok(), "before the room");
        join(&mut app);
        assert!(app.chart_query_snapshot(Query::Selected).is_ok(), "in the room");
        assert!(!app.can_open_select_drop(), "nothing is started from a drop");
    });
}

/// The room is told what a start would apply, not the raw settings.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn the_room_is_told_what_a_start_would_apply() {
    use crate::select_options::DoubleOption;
    use bmz_arena_proto::KeyConversion;

    with_select_app(|mut app, _, _| {
        let play = &mut app.boot.profile_config.play;
        play.key_mode_conversion =
            crate::config::profile_config::KeyModeConversionConfig::SevenToNine;
        play.freq_semitones = 100;
        let port = join(&mut app);
        for (double, expected) in [
            (DoubleOption::Off, KeyConversion::SevenToNine),
            (DoubleOption::Battle, KeyConversion::Off),
        ] {
            app.select.double_option = double;
            app.arena.session.as_mut().unwrap().sent_status = None;
            app.poll_arena();
            let commands = port.all_commands();
            let [ArenaCommand::Status(status)] = commands.as_slice() else {
                panic!("{commands:?}")
            };
            assert_eq!(status.extras.key_mode_conversion, expected, "{double:?}");
            assert_eq!(status.extras.freq, app.play_start_options().freq_semitones);
        }
    });
}

/// The slider of the BMZ menu writes the profile; the change is taken after the menu was drawn.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn the_bmz_menu_does_not_lower_freq_in_a_room() {
    use crate::app::profile_settings::ProfileSettingsSnapshot;

    with_select_app(|mut app, _, _| {
        join(&mut app);
        let before = ProfileSettingsSnapshot::capture(&app.boot.profile_config);
        app.boot.profile_config.play.freq_semitones = -5;
        app.finish_egui_profile_edits(&before, |_, _, _| false);
        assert_eq!(app.boot.profile_config.play.freq_semitones, 0);
    });
}

/// An IR login that finishes in the frame of the change saves the profile by itself.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_login_finishing_with_the_change_saves_the_limited_freq() {
    use crate::app::profile_settings::ProfileSettingsSnapshot;
    use crate::ir::credentials::{IrStoredCredentials, commit_login};

    with_select_app(|mut app, _, _| {
        join(&mut app);
        let before = ProfileSettingsSnapshot::capture(&app.boot.profile_config);
        app.boot.profile_config.play.freq_semitones = -5;
        let credentials = IrStoredCredentials {
            provider: "bmz".into(),
            origin: "https://ir.invalid".into(),
            account_id: "test".into(),
            display_name: "test".into(),
            access_token: "test".into(),
            refresh_token: "test".into(),
            expires_at: None,
        };
        assert!(app.finish_egui_profile_edits(&before, |profile, paths, flush| {
            flush();
            commit_login(paths, profile, &credentials).unwrap();
            true
        }));
        let saved =
            crate::config::load::load_profile_config(&app.boot.profile_paths.profile_toml).unwrap();
        assert_eq!(saved.play.freq_semitones, 0);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_room_left_while_reconnecting_frees_play_and_another_entry() {
    use crate::app::arena_flow::state::ArenaRelay;
    use bmz_arena_client::LinkStatus;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    with_select_app(|mut app, _, _| {
        app.arena.relay = ArenaRelay::from_env(Some("http://127.0.0.1:1".into()));
        let port = join(&mut app);
        let mut snapshot = crate::app::arena_flow::tests::room_snapshot(&["host", "me"]);
        snapshot.reconnecting = true;
        port.set_snapshot(snapshot);
        port.set_link(LinkStatus::Reconnecting);
        app.poll_arena();
        port.all_commands();
        // The long press at the root of the song select, twice.
        for _ in 0..2 {
            app.select.select_exit_requested = true;
            assert!(!app.should_exit_app_via_select_hold());
        }
        assert!(matches!(
            port.commands().as_slice(),
            [ArenaCommand::Action { action: bmz_arena::Action::Leave, .. }]
        ));
        port.push(1, ArenaEvent::Closed { reason: CloseReason::Left });
        app.poll_arena();
        assert!(!app.arena_blocks_ordinary_play());
        assert!(!app.arena_refuses_ordinary_play());
        // The task of the room that was left may still be giving its seat back.
        app.apply_arena_ui_action(crate::ui::ArenaUiAction::Join { room: "ABCD2345".into() });
        let session = app.arena.session.as_ref().expect("another room is entered");
        assert_eq!(session.phase, ArenaPhase::Entering);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn the_active_profile_is_fixed_from_the_entry_until_the_room_is_left() {
    use crate::app::arena_flow::state::{ArenaRelay, LeaveRequest};
    use crate::ui::ProfileManagerAction;

    with_select_app(|mut app, _, _| {
        app.first_frame_startup_completed = true;
        app.arena.relay = ArenaRelay::from_env(Some("http://127.0.0.1:1".into()));
        let paths = app.boot.app_paths.clone();
        crate::profile_cmd::create_profile(&paths, "next", None, false).unwrap();
        let exists = |id: &str| {
            crate::profile_cmd::profile_summaries(&paths).unwrap().iter().any(|p| p.id == id)
        };
        let finish = |app: &mut WinitApp| {
            let limit = Instant::now() + Duration::from_secs(10);
            while app.jobs.profile_change.is_some() {
                assert!(Instant::now() < limit);
                app.poll_profile_change();
                std::thread::yield_now();
            }
        };
        let switch = || ProfileManagerAction::Switch("next".into());
        for (number, phase) in ["entering", "joined", "leaving"].into_iter().enumerate() {
            join(&mut app);
            let session = app.arena.session.as_mut().unwrap();
            match phase {
                "entering" => session.phase = ArenaPhase::Entering,
                "leaving" => {
                    session.leaving = Some(LeaveRequest { request_id: 1, retried: false });
                }
                _ => {}
            }
            assert!(app.profile_change_allowed(), "{phase}");
            let refused = [
                switch(),
                ProfileManagerAction::Create {
                    id: "active".into(),
                    display_name: None,
                    activate: true,
                },
                ProfileManagerAction::Copy {
                    source_id: "default".into(),
                    id: "active".into(),
                    display_name: None,
                    activate: true,
                },
            ];
            for action in refused {
                app.request_profile_change(action);
                assert!(app.jobs.profile_change.is_none(), "{phase}");
                assert!(!exists("active"), "{phase}");
            }
            let created = format!("new{number}");
            let copied = format!("copy{number}");
            app.request_profile_change(ProfileManagerAction::Create {
                id: created.clone(),
                display_name: None,
                activate: false,
            });
            assert!(app.jobs.profile_change.is_some(), "{phase}");
            // Nothing switches: an entry is not cancelled for it.
            assert!(app.arena_ui_view().unwrap().can_enter, "{phase}");
            finish(&mut app);
            app.request_profile_change(ProfileManagerAction::Copy {
                source_id: "default".into(),
                id: copied.clone(),
                display_name: None,
                activate: false,
            });
            finish(&mut app);
            assert!(exists(&created) && exists(&copied), "{phase}");
            assert_eq!(app.boot.profile_config.id, "default");
            app.arena.session = None;
        }
        app.request_profile_change(switch());
        assert!(app.jobs.profile_change.is_some(), "allowed after leaving");
        // A switch in progress still blocks an entry.
        assert!(!app.arena_ui_view().unwrap().can_enter);
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn the_freq_messages_fit_what_was_done_and_show_the_value_that_is_used() {
    use crate::app::profile_settings::ProfileSettingsSnapshot;

    with_select_app(|mut app, _, _| {
        let port = join(&mut app);
        let text = Localizer::new(app.boot.profile_config.ui.locale());
        let change = |app: &mut WinitApp, from: i8, to: i8| {
            app.boot.profile_config.play.freq_semitones = from;
            let before = ProfileSettingsSnapshot::capture(&app.boot.profile_config);
            app.boot.profile_config.play.freq_semitones = to;
            app.finish_egui_profile_edits(&before, |_, _, _| false);
            app.smoke.left_overlay_toast.take().map(|toast| toast.message)
        };
        assert_eq!(change(&mut app, 0, -1), Some(text.text("arena-error-freq-below-zero")));
        let toast = change(&mut app, -20, -30).unwrap();
        assert!(toast.contains("-12") && !toast.contains("-20"), "{toast}");

        // A value edited by hand is shown as it is used, in every line.
        app.boot.profile_config.play.freq_semitones = -20;
        let mut snapshot = crate::app::arena_flow::tests::room_snapshot(&["me"]);
        snapshot.room.seats[0].extras.freq = -12;
        port.set_snapshot(snapshot);
        app.poll_arena();
        let lines = app.arena_overlay_lines();
        assert_eq!(lines.iter().filter(|line| line.contains("-12")).count(), 2, "{lines:?}");
        assert!(!lines.iter().any(|line| line.contains("-20")), "{lines:?}");
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_decision_locks_the_select_and_an_abort_drops_the_load() {
    one_attempt_until_dropped(false);
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_room_closed_during_a_start_drops_the_load() {
    one_attempt_until_dropped(true);
}

/// The way of one attempt through the application: deciding proposes and locks, the start loads
/// the chart with the tag of the start, and an abort or a closed room drops the load.
fn one_attempt_until_dropped(closed: bool) {
    with_select_app(|mut app, chart_id, _| {
        let port = join(&mut app);
        let mut snapshot = room_snapshot(&["me", "friend"]);
        snapshot.allowed.propose = Ok(());
        port.set_snapshot(snapshot.clone());
        app.arena.session.as_mut().unwrap().snapshot = port.snapshot();
        let chart = app.boot.library_db.list_charts_by_ids(&[chart_id]).unwrap().remove(0);
        let mut row = select_chart_row(1);
        row.chart = Some(chart);
        app.select.select_items = vec![SelectItem::Chart(row.clone()), SelectItem::Chart(row)];
        app.select.selected_index = 0;

        app.enter_or_play_selected();
        let commands = port.commands();
        let [ArenaCommand::Action { request_id, action: Action::Propose { .. }, .. }] =
            commands.as_slice()
        else {
            panic!("{commands:?}");
        };
        assert!(app.arena_select_locked());
        assert_nothing_started(&app);
        let eq = app.boot.profile_config.audio_mix.mixer.eq_enabled;
        app.execute_select_skin_event(bmz_render::skin::LR2_BUTTON_BASE + 29, 1);
        assert_eq!(app.boot.profile_config.audio_mix.mixer.eq_enabled, !eq);
        app.execute_select_skin_event(29, 1);
        assert_eq!(app.boot.profile_config.audio_mix.mixer.eq_enabled, eq);
        app.execute_select_skin_event(15, 1);
        assert_nothing_started(&app);
        app.apply_select_action(SelectAction::Move(SelectMove::Next), None);
        app.enter_or_play_selected();
        assert_eq!(app.select.selected_index, 0);
        assert!(port.commands().is_empty(), "nothing more is sent while locked");

        snapshot.locked = true;
        port.set_snapshot(snapshot.clone());
        let ok = ArenaEvent::ActionResult {
            request_id: *request_id,
            revision: 7,
            ok: true,
            error: None,
        };
        port.push(1, ok);
        let attempt_id = AttemptId(3);
        let sha256 = app.arena.session.as_ref().unwrap().battle.reservation.as_ref().unwrap();
        let sha256 = sha256.sha256.clone();
        port.push(
            1,
            ArenaEvent::PrepareStart {
                attempt_id,
                sha256: sha256.as_str().into(),
                rules: Default::default(),
            },
        );
        app.poll_arena();
        assert_eq!(
            port.commands(),
            [ArenaCommand::PrepareResult { attempt_id, ok: true, error: None }]
        );
        port.push(
            1,
            ArenaEvent::StartChart {
                attempt_id,
                start_id: 9,
                sha256: sha256.as_str().into(),
                md5: None,
                hold: true,
                seed: 0,
                bms_random_seed: 5,
            },
        );
        app.poll_arena();
        assert_eq!(
            port.commands(),
            [ArenaCommand::StartResult { attempt_id, start_id: 9, ok: true, error: None }]
        );
        let decide = app.play.pending_decide.as_ref().expect("the chart is being loaded");
        let tag = decide.options.arena.expect("the load is tagged");
        assert_eq!((tag.link_generation, tag.attempt_id, tag.start_id), (1, 3, 9));
        assert_eq!(decide.options.bms_random_seed, Some(5));
        assert!(app.arena_admits_play(Some(tag)));
        assert!(!app.arena_admits_play(None));

        if closed {
            port.push(1, ArenaEvent::Closed { reason: CloseReason::HostLeft });
        } else {
            port.push(
                1,
                ArenaEvent::AbortStart {
                    attempt_id,
                    reason: AbortReason { code: ErrorCode::Cancelled, seat: Some(2), stage: None },
                },
            );
        }
        app.poll_arena();
        assert!(app.play.pending_decide.as_ref().is_none_or(|decide| decide.cancel));
        if !closed {
            assert_eq!(port.commands(), [ArenaCommand::StartCancelled { attempt_id }]);
        }
    });
}

pub(in crate::app) fn propose_chart(
    port: &FakePort,
    attempt_id: AttemptId,
    hash: [u8; 32],
) -> bmz_arena::ArenaSnapshot {
    let mut snapshot = room_snapshot(&["me", "friend"]);
    snapshot.room.phase = Phase::Proposed;
    let sha256 = crate::storage::common::hash_to_hex(&hash);
    let info = bmz_arena_proto::ChartInfo { sha256, ..Default::default() };
    snapshot.room.attempt = Some(bmz_arena_proto::AttemptView {
        attempt_id,
        chart: info.clone(),
        rules_revision: 0,
        stage: None,
        players: vec![1, 2],
        outcome: None,
        participants: vec![],
        picker: Some(2),
    });
    port.set_snapshot(snapshot.clone());
    port.push(1, ArenaEvent::QueryChart { attempt_id, chart: info });
    snapshot
}

/// A proposal moves the cursor to the chart, also out of the list shown, and its end brings the
/// cursor back.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn the_cursor_follows_a_proposal_and_returns() {
    with_select_app(|mut app, chart_id, _| {
        let port = join(&mut app);
        let chart = app.boot.library_db.list_charts_by_ids(&[chart_id]).unwrap().remove(0);
        let stack = app.select.folder_stack.clone();
        let index = app.select.selected_index;
        let on_chart = |app: &WinitApp| {
            matches!(app.select.select_items.get(app.select.selected_index),
                Some(SelectItem::Chart(row)) if row.score_sha256() == Some(chart.sha256))
        };
        assert!(!on_chart(&app), "the test starts somewhere else");

        let attempt_id = AttemptId(3);
        let mut snapshot = propose_chart(&port, attempt_id, chart.sha256);
        // A load that is dropped before it finishes is asked for again.
        let drop_load = |app: &mut WinitApp| {
            app.poll_arena();
            assert!(app.select_navigation_pending(), "no load to drop");
            app.select.list_loader.cancel();
        };
        let settle = |app: &mut WinitApp| {
            let limit = Instant::now() + std::time::Duration::from_secs(20);
            app.poll_arena();
            while app.select_navigation_pending() {
                assert!(Instant::now() < limit, "the list did not load");
                std::thread::sleep(std::time::Duration::from_millis(5));
                app.poll_select_list();
            }
        };
        drop_load(&mut app);
        settle(&mut app);
        assert!(port.commands().contains(&ArenaCommand::ChartStatus {
            attempt_id,
            available: true,
            reason: None
        }));
        assert!(on_chart(&app), "not on the proposed chart: {:?}", app.select.folder_stack);
        assert_ne!(app.select.folder_stack, stack);

        snapshot.room.phase = Phase::Idle;
        snapshot.room.attempt = None;
        port.set_snapshot(snapshot);
        drop_load(&mut app);
        settle(&mut app);
        assert_eq!(app.select.folder_stack, stack);
        assert_eq!(app.select.selected_index, index);
    });
}

/// Every room numbers its attempts from the start: a proposal of the next room is another one.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_proposal_of_another_room_with_the_same_number_moves_the_cursor() {
    with_select_app(|mut app, chart_id, path| {
        let other_id = import_long_chart(&mut app, path);
        let charts = app.boot.library_db.list_charts_by_ids(&[chart_id, other_id]).unwrap();
        let attempt_id = AttemptId(1);
        for (generation, chart) in (1..).zip(charts) {
            let port = FakePort::default();
            let mut snapshot = room_snapshot(&["me", "friend"]);
            snapshot.room.phase = Phase::Proposed;
            let sha256 = crate::storage::common::hash_to_hex(&chart.sha256);
            let info = bmz_arena_proto::ChartInfo { sha256, ..Default::default() };
            snapshot.room.attempt = Some(bmz_arena_proto::AttemptView {
                attempt_id,
                chart: info.clone(),
                rules_revision: 0,
                stage: None,
                players: vec![1, 2],
                outcome: None,
                participants: vec![],
                picker: Some(2),
            });
            port.set_snapshot(snapshot);
            let mut session = ArenaRuntime::new(Box::new(port.clone()), generation);
            session.phase = ArenaPhase::Joined;
            session.snapshot = port.snapshot();
            app.arena.session = Some(session);
            port.push(generation, ArenaEvent::QueryChart { attempt_id, chart: info });
            let limit = Instant::now() + std::time::Duration::from_secs(20);
            app.poll_arena();
            while app.select_navigation_pending() {
                assert!(Instant::now() < limit, "the list did not load");
                std::thread::sleep(std::time::Duration::from_millis(5));
                app.poll_select_list();
            }
            assert!(
                matches!(app.select.select_items.get(app.select.selected_index),
                    Some(SelectItem::Chart(row)) if row.score_sha256() == Some(chart.sha256)),
                "room {generation}"
            );
        }
    });
}

/// A chart with a note at the start and one long after it.
fn import_long_chart(app: &mut WinitApp, beside: &std::path::Path) -> i64 {
    let path = beside.with_file_name("long.bms");
    std::fs::write(&path, "#TITLE Long\n#BPM 120\n#00011:01\n#10011:01\n").unwrap();
    crate::storage::import::import_chart_file(&mut app.boot.library_db, &path, None, None, 0)
        .unwrap()
        .chart_id
}

/// Opens a play of `chart_id` as the loading path leaves it before READY.
pub(in crate::app) fn open_play(
    app: &mut WinitApp,
    audio: &AudioRuntime,
    chart_id: i64,
    options: PlayStartOptions,
) {
    let prepared = crate::screens::play_start::prepare_play_session_for_chart_with_winit_input(
        &app.boot.library_db,
        &app.boot.app_config,
        &app.boot.profile_config,
        chart_id,
        options,
    )
    .unwrap();
    let started = open_prepared_winit_play_session(&app.boot.score_db, audio, prepared).unwrap();
    app.play.active_play = Some(started);
}

fn start_run(app: &mut WinitApp, chart_id: i64) -> &mut StartRun {
    let battle = &mut app.arena.session.as_mut().unwrap().battle;
    battle.start.insert(StartRun::new(AttemptId(3), 9, chart_id))
}

/// The host's deadline for the results counts real time.
#[test]
#[ignore = "requires audio output and its own Winit event loop"]
fn a_slowed_play_is_announced_with_the_time_it_takes() {
    with_select_app(|mut app, chart_id, _| {
        let port = join(&mut app);
        let audio = AudioRuntime::open(&app.boot.app_config.audio).unwrap();
        let options = PlayStartOptions { playback_rate_percent: 50, ..Default::default() };
        app.arena.session.as_mut().unwrap().battle.reservation = Some(Reservation {
            chart_id,
            sha256: String::new(),
            options: Box::new(options.clone()),
            planned: Default::default(),
            attempt_id: Some(AttemptId(3)),
        });
        start_run(&mut app, chart_id);
        open_play(&mut app, &audio, chart_id, options);
        let chart_end = app.play.active_play.as_ref().unwrap().running.session.chart.end_time.0;
        assert!(chart_end > 0);
        app.arena_announce_play();
        let commands = port.commands();
        let [ArenaCommand::PlayStart { start, .. }] = commands.as_slice() else {
            panic!("{commands:?}");
        };
        assert_eq!(start.sides, 1, "the sides of the loaded chart");
        assert_eq!(start.end_time_us, chart_end * 2);
    });
}

#[test]
#[ignore = "requires audio output and its own Winit event loop"]
fn the_room_is_left_over_a_play_only_while_reconnecting() {
    use crate::app::arena_flow::state::ArenaRelay;
    use bmz_arena_client::LinkStatus;

    with_select_app(|mut app, _, path| {
        app.arena.relay = ArenaRelay::from_env(Some("http://127.0.0.1:1".into()));
        let chart_id = import_long_chart(&mut app, path);
        let port = join(&mut app);
        let audio = AudioRuntime::open(&app.boot.app_config.audio).unwrap();
        open_play(&mut app, &audio, chart_id, PlayStartOptions::default());

        let show = |app: &mut WinitApp, reconnecting: bool| {
            let mut snapshot = crate::app::arena_flow::tests::room_snapshot(&["host", "me"]);
            snapshot.reconnecting = reconnecting;
            port.set_snapshot(snapshot);
            port.set_link(if reconnecting {
                LinkStatus::Reconnecting
            } else {
                LinkStatus::Connected
            });
            app.poll_arena();
            port.all_commands();
            let view = app.arena_ui_view().unwrap();
            let crate::ui::ArenaRoomView::Joined(joined) = view.room else {
                panic!("not in the room");
            };
            app.apply_arena_ui_action(crate::ui::ArenaUiAction::Leave);
            (joined.leave_blocked, port.commands())
        };
        let (blocked, commands) = show(&mut app, false);
        assert_eq!(blocked, Some("arena-leave-select-only"));
        assert!(commands.is_empty(), "{commands:?}");
        let (blocked, commands) = show(&mut app, true);
        assert_eq!(blocked, None);
        assert!(
            matches!(
                commands.as_slice(),
                [ArenaCommand::Action { action: bmz_arena::Action::Leave, .. }]
            ),
            "{commands:?}"
        );
    });
}

/// The screen is one gameplay wake old when the player stops: what the gameplay settled decides
/// how the play ended.
#[test]
#[ignore = "requires audio output and its own Winit event loop"]
fn a_stop_by_hand_ends_the_play_as_the_gameplay_settled_it() {
    with_select_app(|mut app, _, path| {
        let chart_id = import_long_chart(&mut app, path);
        let port = join(&mut app);
        let audio = AudioRuntime::open(&app.boot.app_config.audio).unwrap();
        // The gauge ran out before the stop arrived, or not.
        for gauge_ran_out in [true, false] {
            open_play(&mut app, &audio, chart_id, PlayStartOptions::default());
            app.play.play_ending = None;
            let running = &mut app.play.active_play.as_mut().unwrap().running;
            running.gameplay.configure_prepared(|session| {
                let note = session.chart.lane_notes.iter().flatten().next().unwrap().time;
                session.audio_clock.pause_at(note);
                advance_session_frame(session, &mut bmz_audio::queue::ScheduledSoundQueue::new());
                assert_eq!(session.state, PlayState::Playing);
                session.audio_clock.running = true;
            });
            running.start_gameplay_runtime(None, 0).unwrap();
            app.arena.session.as_mut().unwrap().battle.play = Some(LivePlay::new(PlayId(1)));
            if gauge_ran_out {
                let running = &mut app.play.active_play.as_mut().unwrap().running;
                assert!(running.gameplay.edit(|session| session.state = PlayState::Failed));
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            assert!(app.stop_play_like_escape("test"));
            let mut sent = Vec::new();
            let limit = Instant::now() + std::time::Duration::from_secs(5);
            while !sent.iter().any(|c| matches!(c, ArenaCommand::PlayEnd { .. })) {
                assert!(Instant::now() < limit, "no PlayEnd: {sent:?}");
                sent.extend(port.commands());
                app.consume_active_play();
                app.arena_check_play_end();
                std::thread::yield_now();
                sent.extend(port.commands());
            }
            let expected =
                if gauge_ran_out { PlayEndReason::Failed } else { PlayEndReason::Aborted };
            assert!(
                sent.contains(&ArenaCommand::PlayEnd { play_id: PlayId(1), reason: expected }),
                "gauge ran out {gauge_ran_out}: {sent:?}"
            );
            let results = sent.iter().filter(|c| matches!(c, ArenaCommand::Result(_))).count();
            assert_eq!(results, usize::from(gauge_ran_out), "{sent:?}");
        }
    });
}

/// READY of an animated STAGEFILE does not begin while the room has not released the start.
#[test]
#[ignore = "requires audio output and its own Winit event loop"]
fn an_animated_stagefile_waits_for_the_release_before_ready() {
    use bmz_render::assets::{AnimatedImage, RgbaImageAsset};

    with_select_app(|mut app, chart_id, _| {
        let port = join(&mut app);
        let audio = AudioRuntime::open(&app.boot.app_config.audio).unwrap();
        start_run(&mut app, chart_id).play_id = Some(PlayId(1));
        open_play(&mut app, &audio, chart_id, PlayStartOptions::default());
        let frames = [[255, 0, 0, 255], [0, 0, 255, 255]]
            .map(|color| {
                let frame = RgbaImageAsset { width: 2, height: 1, pixels: color.repeat(2) };
                (frame, std::time::Duration::from_millis(20))
            })
            .into();
        let animation = Arc::new(AnimatedImage::new(frames, None).unwrap());
        app.play.presentation.playback = crate::play_presentation::PresentationPlayback::new(
            crate::play_presentation::PresentationImages::from_stagefile(Some(animation)),
        );
        for _ in 0..3 {
            app.maybe_start_ready_phase();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            matches!(port.commands().as_slice(), [ArenaCommand::StartReady { .. }]),
            "the start did not reach the gate"
        );
        assert!(app.play.play_ready_sound_started_at.is_none());
        assert!(!app.play.presentation.playback.ready_complete(i64::MAX / 2), "READY was drawn");

        let battle = &mut app.arena.session.as_mut().unwrap().battle;
        battle.start.as_mut().unwrap().release(Instant::now(), 0);
        app.maybe_start_ready_phase();
        assert!(app.play.play_ready_sound_started_at.is_some());
        assert!(app.play.presentation.playback.ready_complete(i64::MAX / 2));
    });
}

/// The room waits for both sides after `StartReady`: the lane cover can be moved, but
/// neither holding E1 nor the second after it holds READY back.
#[test]
#[ignore = "requires audio output and its own Winit event loop"]
fn a_held_lane_cover_does_not_delay_a_released_arena_start() {
    with_select_app(|mut app, chart_id, _| {
        let port = join(&mut app);
        let audio = AudioRuntime::open(&app.boot.app_config.audio).unwrap();
        for let_go in [false, true] {
            start_run(&mut app, chart_id).play_id = Some(PlayId(1));
            app.play.active_play = None;
            app.play.play_ready_sound_started_at = None;
            app.play.play_ready_last_control_hold_at = None;
            open_play(&mut app, &audio, chart_id, PlayStartOptions::default());
            app.play.play_option_input =
                Some(play_option_input_for(&app.boot.profile_config.input, KeyMode::K7));
            app.maybe_start_ready_phase();
            assert!(matches!(port.commands().as_slice(), [ArenaCommand::StartReady { .. }]));

            let e1 = |app: &mut WinitApp, state| {
                let key = PhysicalKey::Code(KeyCode::KeyQ);
                let event = ControlInputEvent::keyboard_parts(key, state, false);
                app.input.track_control(&event);
                app.sync_play_control_holds_from_pressed_controls();
            };
            e1(&mut app, ElementState::Pressed);
            assert!(app.play.play_e1_held);
            if let_go {
                e1(&mut app, ElementState::Released);
            }
            let battle = &mut app.arena.session.as_mut().unwrap().battle;
            battle.start.as_mut().unwrap().release(Instant::now(), 0);
            app.maybe_start_ready_phase();
            assert!(app.play.play_ready_sound_started_at.is_some(), "let go: {let_go}");
            assert_eq!(app.play.play_e1_held, !let_go);
            e1(&mut app, ElementState::Released);
            port.commands();
        }
    });
}

/// A READY longer than the lead of the release is cut, so that every side reaches the chart's
/// time 0 together: both a long `playstart` of the skin and a long STAGEFILE animation.
#[test]
#[ignore = "requires audio output and its own Winit event loop"]
fn a_long_ready_ends_at_the_time_the_room_agreed_on() {
    use bmz_render::assets::{AnimatedImage, RgbaImageAsset};
    use bmz_render::skin::{SkinContext, default_skin_manifest};

    with_select_app(|mut app, chart_id, _| {
        let port = join(&mut app);
        let audio = AudioRuntime::open(&app.boot.app_config.audio).unwrap();
        for animated in [false, true] {
            start_run(&mut app, chart_id).play_id = Some(PlayId(1));
            app.play.active_play = None;
            app.play.play_ready_sound_started_at = None;
            app.play.presentation = Default::default();
            open_play(&mut app, &audio, chart_id, PlayStartOptions::default());
            let playstart = if animated { 0 } else { 5_000 };
            let document = serde_json::from_value(serde_json::json!({
                "type": 0, "w": 100, "h": 100, "playstart": playstart,
            }))
            .unwrap();
            app.renderer.set_play_skin_context(
                SkinContext::from_manifest_and_document(
                    default_skin_manifest(),
                    document,
                    Vec::new(),
                ),
                false,
            );
            if animated {
                let frame = RgbaImageAsset { width: 2, height: 1, pixels: [255; 8].into() };
                let delay = std::time::Duration::from_millis(2_500);
                let frames = vec![(frame.clone(), delay), (frame, delay)];
                let animation = Arc::new(AnimatedImage::new(frames, None).unwrap());
                app.play.presentation.playback =
                    crate::play_presentation::PresentationPlayback::new(
                        crate::play_presentation::PresentationImages::from_stagefile(Some(
                            animation,
                        )),
                    );
                // Loading plays its cycle before READY.
                app.play.presentation.playback.join_existing_scene();
                app.play.play_scene_started_at =
                    Instant::now() - std::time::Duration::from_secs(10);
            }
            app.maybe_start_ready_phase();
            port.commands();
            let battle = &mut app.arena.session.as_mut().unwrap().battle;
            battle.start.as_mut().unwrap().release(Instant::now(), 2_000);
            app.maybe_start_ready_phase();
            assert!(app.play.play_ready_sound_started_at.is_some());
            if animated {
                assert_near(app.play.presentation.extra_ready_hold_us, 2_000_000);
            } else {
                assert_eq!(app.play.presentation.extra_ready_hold_us, 0);
                let running = &app.play.active_play.as_ref().unwrap().running;
                assert!(running.gameplay.is_running());
                assert_near(running.gameplay.session.audio_clock.chart_zero_time_us, -2_000_000);
            }
        }
    });
}

/// Within the time the test itself takes.
fn assert_near(actual_us: i64, expected_us: i64) {
    assert!((actual_us - expected_us).abs() < 100_000, "{actual_us} != {expected_us}");
}

/// Both sides reach the chart's time 0 `lead_ms` after the release, whatever the rate of their
/// plays, the `playstart` of their skins and the frame the release was taken in.
#[test]
#[ignore = "requires audio output and its own Winit event loop"]
fn every_side_reaches_the_chart_start_at_the_agreed_time() {
    use bmz_core::time::TimeUs;
    use bmz_render::skin::{SkinContext, default_skin_manifest};

    with_select_app(|mut app, chart_id, _| {
        let port = join(&mut app);
        let audio = AudioRuntime::open(&app.boot.app_config.audio).unwrap();
        // (rate, playstart, ms of an animated STAGEFILE, ms since the release, chart time the
        // play starts at in us)
        let cases = [
            (100, 1_000, 0, 0, -1_000_000),
            (119, 1_000, 0, 0, -1_000_000),
            // A countdown slower than the lead is cut.
            (84, 2_000, 0, 0, -1_680_000),
            // The lead is shorter than `playstart`, also at a higher rate.
            (112, 5_000, 0, 0, -2_240_000),
            // The release was taken late: what is left of the lead.
            (100, 1_000, 0, 1_500, -500_000),
            (119, 1_000, 0, 1_500, -595_000),
            // The deadline has passed: at once, without a countdown.
            (112, 1_000, 0, 3_000, 0),
            // An animated STAGEFILE runs the countdown at 100 % whatever the rate.
            (119, 1_000, 1_600, 0, -1_000_000),
            (119, 1_000, 1_600, 1_500, -500_000),
        ];
        for (rate, playstart, animation_ms, late_ms, lead_us) in cases {
            let case = format!(
                "rate {rate}, playstart {playstart}, animation {animation_ms}, late {late_ms}"
            );
            start_run(&mut app, chart_id).play_id = Some(PlayId(1));
            app.play.active_play = None;
            app.play.play_ready_sound_started_at = None;
            app.play.presentation = Default::default();
            let options = PlayStartOptions { playback_rate_percent: rate, ..Default::default() };
            open_play(&mut app, &audio, chart_id, options);
            let document = serde_json::from_value(serde_json::json!({
                "type": 0, "w": 100, "h": 100, "playstart": playstart,
            }))
            .unwrap();
            app.renderer.set_play_skin_context(
                SkinContext::from_manifest_and_document(
                    default_skin_manifest(),
                    document,
                    Vec::new(),
                ),
                false,
            );
            if animation_ms > 0 {
                let frame = bmz_render::assets::RgbaImageAsset {
                    width: 2,
                    height: 1,
                    pixels: [255; 8].into(),
                };
                let delay = std::time::Duration::from_millis(animation_ms / 2);
                let frames = vec![(frame.clone(), delay), (frame, delay)];
                let animation =
                    Arc::new(bmz_render::assets::AnimatedImage::new(frames, None).unwrap());
                app.play.presentation.playback =
                    crate::play_presentation::PresentationPlayback::new(
                        crate::play_presentation::PresentationImages::from_stagefile(Some(
                            animation,
                        )),
                    );
                app.play.presentation.playback.join_existing_scene();
                app.play.play_scene_started_at =
                    Instant::now() - std::time::Duration::from_secs(10);
            }
            app.maybe_start_ready_phase();
            port.commands();
            let received = Instant::now() - std::time::Duration::from_millis(late_ms);
            let battle = &mut app.arena.session.as_mut().unwrap().battle;
            battle.start.as_mut().unwrap().release(received, 2_000);
            let deadline = received + std::time::Duration::from_millis(2_000);
            let called = Instant::now();
            let running = loop {
                app.maybe_start_ready_phase();
                let running = &app.play.active_play.as_ref().unwrap().running;
                if running.gameplay.is_running() {
                    break running;
                }
                assert!(called.elapsed().as_secs() < 5, "{case}: never started");
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            let clock = &running.gameplay.session.audio_clock;
            assert!(
                (clock.chart_zero_time_us - lead_us).abs() < 100_000,
                "{case}: starts at {}",
                clock.chart_zero_time_us
            );
            let zero = clock.time_to_instant(TimeUs(0)).unwrap();
            // A passed deadline cannot be met: the play starts at once.
            let due = deadline.max(called);
            let off = zero.max(due) - zero.min(due);
            assert!(off.as_millis() < 100, "{case}: {off:?} off the agreed time");
        }
    });
}

/// The room's notice about a failed load does not cover the reason of this machine.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn the_reason_of_a_failed_load_stays_on_screen() {
    with_select_app(|mut app, chart_id, _| {
        let port = join(&mut app);
        for told_first in [false, true] {
            start_run(&mut app, chart_id);
            app.show_play_load_error("the audio device is gone");
            let toast =
                |app: &WinitApp| app.smoke.left_overlay_toast.as_ref().unwrap().message.clone();
            let abort = ArenaEvent::AbortStart {
                attempt_id: AttemptId(3),
                reason: AbortReason { code: ErrorCode::LoadFailed, seat: None, stage: None },
            };
            if told_first {
                port.push(1, abort.clone());
            }
            app.poll_arena();
            assert!(toast(&app).contains("the audio device is gone"), "{}", toast(&app));
            if !told_first {
                port.push(1, abort);
                app.poll_arena();
                assert!(toast(&app).contains("the audio device is gone"), "{}", toast(&app));
            }
        }
    });
}

/// A negative FREQ is not sent to the room, and in the room no UI moves FREQ below 0. The
/// profile is only written by what the player does.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_negative_freq_is_not_decided_and_a_room_does_not_lower_it() {
    use crate::config::settings_registry::SettingsEntryId;
    use crate::select_detail_options::DetailOptionDef;

    with_select_app(|mut app, chart_id, _| {
        app.boot.profile_config.play.freq_semitones = -3;
        let port = join(&mut app);
        let mut snapshot = room_snapshot(&["me", "friend"]);
        snapshot.allowed.propose = Ok(());
        port.set_snapshot(snapshot);
        app.arena.session.as_mut().unwrap().snapshot = port.snapshot();
        let chart = app.boot.library_db.list_charts_by_ids(&[chart_id]).unwrap().remove(0);
        let mut row = select_chart_row(1);
        row.chart = Some(chart);
        app.select.select_items = vec![SelectItem::Chart(row)];
        app.select.selected_index = 0;

        app.smoke.left_overlay_toast = None;
        app.enter_or_play_selected();
        assert!(port.commands().is_empty());
        let battle = &app.arena.session.as_ref().unwrap().battle;
        assert!(battle.pending.is_none() && battle.reservation.is_none());
        assert!(!app.arena_select_locked());
        let toast = app.smoke.left_overlay_toast.take().expect("says why").message;
        assert!(toast.contains("-3"), "{toast}");
        assert_eq!(app.boot.profile_config.play.freq_semitones, -3);

        // The writers of FREQ on the select screen: the panel, the LR2 slider and the settings
        // folder. The BMZ menu is not run here.
        let freq = DetailOptionDef::for_setting(SettingsEntryId::Freq).unwrap();
        app.adjust_detail_setting(freq, -1);
        app.set_freq_from_lr2_pitch_slider(0.0);
        assert_eq!(app.boot.profile_config.play.freq_semitones, -3);
        app.begin_settings_edit(SettingsEntryId::Freq);
        app.adjust_settings_edit(-1);
        assert_eq!(app.boot.profile_config.play.freq_semitones, -3);
        app.adjust_settings_edit(1);
        assert_eq!(app.boot.profile_config.play.freq_semitones, -2);
        app.set_freq_from_lr2_pitch_slider(0.5);
        assert_eq!(app.boot.profile_config.play.freq_semitones, 0);
        app.adjust_settings_edit(-1);
        app.adjust_detail_setting(freq, -1);
        assert_eq!(app.boot.profile_config.play.freq_semitones, 0);
        app.select.settings_edit = None;

        app.enter_or_play_selected();
        let commands = port.commands();
        let [ArenaCommand::Action { action: Action::Propose { options, .. }, .. }] =
            commands.as_slice()
        else {
            panic!("{commands:?}");
        };
        assert_eq!(options.extras.freq, 0);
        assert!(app.arena_select_locked());

        port.push(1, ArenaEvent::Closed { reason: CloseReason::Left });
        app.poll_arena();
        assert!(app.arena.session.is_none());
        assert_eq!(app.boot.profile_config.play.freq_semitones, 0);
        app.adjust_detail_setting(freq, -1);
        assert_eq!(app.boot.profile_config.play.freq_semitones, -1, "outside a room");
    });
}

/// The result and the last result of the arena page stay as they were decided: a seat can be
/// left or taken and the tally reset, before the result arrives or while it is shown.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_result_keeps_the_names_and_the_tally_of_its_round() {
    use crate::app::arena_flow::lines::result_lines;
    use crate::i18n::AppLocale;
    use bmz_arena_proto::{
        AttemptView, MembershipId, Outcome, Participant, Phase, PlayId, Score, SeatResult, Standing,
    };

    with_select_app(|mut app, _, _| {
        let port = join(&mut app);
        let participants = [(1, 1), (2, 2)]
            .map(|(seat, id)| Participant { seat, membership_id: MembershipId(id) })
            .to_vec();
        let result = SeatResult {
            play_id: PlayId(1),
            ex: 307,
            max_ex: 400,
            rule_mode: "beatoraja".into(),
            ln_policy: "auto".into(),
            clear: None,
            forfeited: false,
            play: Default::default(),
        };
        let outcome = Outcome::Decided { winner: Some(1), forfeits: vec![] };
        let mut starting = room_snapshot(&["me", "friend"]);
        starting.room.phase = Phase::Starting;
        starting.room.attempt = Some(AttemptView {
            attempt_id: AttemptId(3),
            chart: Default::default(),
            rules_revision: 0,
            stage: None,
            players: vec![1, 2],
            outcome: None,
            participants: participants.clone(),
            picker: Some(1),
        });
        let show = |app: &mut WinitApp, snapshot: &bmz_arena::ArenaSnapshot| {
            port.set_snapshot(snapshot.clone());
            app.poll_arena();
        };
        let finished = ArenaEvent::RoundFinished {
            attempt_id: AttemptId(3),
            outcome: outcome.clone(),
            results: vec![(1, result.clone()), (2, result)],
            participants,
            standing: Some(Standing {
                round: 3,
                scores: vec![Score { seat: 1, wins: 0 }, Score { seat: 2, wins: 3 }],
            }),
        };
        let text = |app: &WinitApp| {
            let session = app.arena.session.as_ref().unwrap();
            let last = session.battle.last_round.as_ref().expect("a result");
            let snapshot = session.snapshot.as_deref().unwrap();
            result_lines(Localizer::new(AppLocale::En), snapshot, last)[..2]
                .join("\n")
                .replace(['\u{2068}', '\u{2069}'], "")
        };
        show(&mut app, &starting);
        let mut decided = starting.clone();
        decided.room.phase = Phase::Finished;
        decided.room.attempt.as_mut().unwrap().outcome = Some(outcome);
        decided.room.scores = vec![Score { seat: 1, wins: 1 }, Score { seat: 2, wins: 0 }];
        show(&mut app, &decided);

        // Before the result arrives the peer's seat is another one's, and the next match is on.
        let mut taken = decided.clone();
        taken.room.attempt.as_mut().unwrap().players = vec![1];
        taken.room.seats[1].name = "stranger".into();
        taken.room.scores = vec![Score { seat: 1, wins: 0 }];
        taken.room.round = 1;
        port.push(1, finished);
        show(&mut app, &taken);
        let shown = text(&app);
        assert!(shown.contains("Round 3"), "{shown}");
        assert!(shown.contains("total 0-3"), "{shown}");
        assert!(shown.contains("friend EX 307"), "{shown}");
        assert!(!shown.contains("stranger"), "{shown}");

        // A new match and an empty seat change nothing.
        let mut left = taken.clone();
        left.room.phase = Phase::Idle;
        left.room.attempt = None;
        left.room.seats.pop();
        show(&mut app, &left);
        assert_eq!(text(&app), shown);
    });
}

/// With E1 or E2 held KEY2 works the options, as before the decision: it takes nothing back.
#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_key_pressed_with_e1_or_e2_does_not_take_the_decision_back() {
    use crate::config::key_config::{KeyBindingSlot, KeyBindingTarget, apply_play_binding};
    use bmz_gameplay::input::backend::monotonic_timestamp_ns;

    with_select_app(|mut app, _, _| {
        let port = join(&mut app);
        port.set_snapshot(room_snapshot(&["me", "friend"]));
        app.input = AppInputRuntime::with_gamepad_slots(test_slots());
        app.ui.focused = true;
        app.boot.profile_config.input = crate::config::play_input::default_profile_input();
        for (action, keyboard, button) in [
            (InputActionConfig::E1, "LShift", "Button9"),
            (InputActionConfig::E2, "LControl", "Button10"),
        ] {
            for (slot, control) in
                [(KeyBindingSlot::KeyboardPrimary, keyboard), (KeyBindingSlot::Controller, button)]
            {
                let target = KeyBindingTarget::Action { action, slot };
                apply_play_binding(
                    &mut app.boot.profile_config.input,
                    KeyMode::K7,
                    target,
                    control,
                )
                .unwrap();
            }
        }
        app.select.select_keys = SceneInputResolver::from_profile(&app.boot.profile_config.input);

        let cases = [
            (None, false),
            (Some((KeyCode::ShiftLeft, "Button9")), true),
            (Some((KeyCode::ControlLeft, "Button10")), true),
        ];
        for gamepad in [false, true] {
            for (modifier, keeps) in cases {
                let session = app.arena.session.as_mut().unwrap();
                session.snapshot = port.snapshot();
                session.battle.pending = Some(crate::app::arena_flow::battle::Pending {
                    request_id: 100,
                    action: Action::Propose {
                        chart: Default::default(),
                        options: Default::default(),
                        ready: true,
                    },
                    retried: false,
                });
                port.commands();
                let press = |app: &mut WinitApp, key: KeyCode, button: &str, pressed: bool| {
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    let timestamp = DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns());
                    if gamepad {
                        app.route_gamepad_button_event(
                            &crate::input::gamepad::GamepadButtonEvent {
                                device_id: DeviceId(16),
                                name: button.into(),
                                pressed,
                                timestamp,
                                synthesized_analog_axis: false,
                            },
                        );
                    } else {
                        app.route_keyboard_input(&Stroke {
                            physical_key: PhysicalKey::Code(key),
                            state: if pressed {
                                ElementState::Pressed
                            } else {
                                ElementState::Released
                            },
                            repeat: false,
                            timestamp,
                            text: None,
                            native: false,
                        });
                    }
                };
                if let Some((key, button)) = modifier {
                    press(&mut app, key, button, true);
                }
                press(&mut app, KeyCode::KeyS, "Button2", true);
                let commands = port.commands();
                let taken_back = commands.iter().any(|command| {
                    matches!(command, ArenaCommand::Action { action: Action::Cancel { .. }, .. })
                });
                assert_eq!(taken_back, !keeps, "gamepad {gamepad}, {modifier:?}: {commands:?}");
                press(&mut app, KeyCode::KeyS, "Button2", false);
                if let Some((key, button)) = modifier {
                    press(&mut app, key, button, false);
                }
            }
        }
    });
}
