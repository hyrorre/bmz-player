//! App-level checks of the arena room: what does not start while in one, leaving it and the
//! answers to the network task. The task is replaced by [`FakePort`]; nothing is sent anywhere.

use bmz_arena::{ArenaCommand, ArenaEvent};
use bmz_arena_proto::{CloseReason, ErrorCode};
use winit::event::ElementState;
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::platform::windows::EventLoopBuilderExtWindows;

use super::*;
use crate::app::arena_flow::state::{ArenaPhase, ArenaPort, ArenaRuntime};
use crate::app::arena_flow::tests::FakePort;
use crate::app::input_runtime::ControlInputEvent;

fn with_select_app(test: impl FnOnce(Box<WinitApp>, i64, &std::path::Path)) {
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
    test(app, chart_id, &path);
}

fn join(app: &mut WinitApp) -> FakePort {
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
        let unavailable = Localizer::new(app.boot.profile_config.ui.locale())
            .text("toast-arena-battle-unavailable");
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
        ];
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
                if !status.can_start && status.reason == Some(ErrorCode::Unsupported)));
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
            [ArenaCommand::PrepareResult { ok: false, error: Some(ErrorCode::Unsupported), .. }]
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
        let unavailable = Localizer::new(app.boot.profile_config.ui.locale())
            .text("toast-arena-battle-unavailable");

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
