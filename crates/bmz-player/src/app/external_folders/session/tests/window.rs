//! One Winit event loop per test process. The chart database and profile are temporary.
use super::*;
use crate::app::tests::arena::{join, propose_chart, with_select_app};
use crate::app::tests::{finish_select_list_load, select_chart_row};
use crate::app::{ChartJumpTarget, SelectMove, SessionMode, in_settings_stack};
use bmz_arena_proto::{AttemptId, Phase};
use bmz_gameplay::input::backend::{DeviceTimestamp, monotonic_timestamp_ns};

fn send_edit(client: &Client, edit: Edit) -> oneshot::Receiver<Response> {
    let (reply, result) = oneshot::channel();
    client.requests.try_send(Request { edit, reply }).unwrap();
    result
}

fn edit(app: &mut WinitApp, client: &mut Client, edit: Edit) -> u64 {
    let mut result = send_edit(client, edit);
    app.poll_select_list();
    client.deliver_reply();
    result.try_recv().unwrap().unwrap()
}

fn start(app: &mut WinitApp) -> Client {
    let (session, mut client) = channel();
    app.integrations.external_folders = Some(session);
    assert_eq!(edit(app, &mut client, Edit::Register(definition())), 1);
    finish_select_list_load(app);
    assert_eq!(app.select.select_items[0].display_name(), "練習");
    app.select.selected_index = 0;
    app.enter_or_play_selected();
    finish_select_list_load(app);
    assert_eq!(app.select.folder_stack.len(), 1);
    assert_eq!(client.event().event, "folder.opened");
    assert_eq!(client.event().focus.item, "pick");
    app.render_current_scene(None);
    client
}

fn browse(app: &mut WinitApp) {
    for _ in 0..2 {
        app.enter_or_play_selected();
        finish_select_list_load(app);
    }
    assert_eq!(app.select.folder_stack.len(), 3);
    app.select.selected_index =
        app.select.select_items.iter().position(|row| matches!(row, SelectItem::Chart(_))).unwrap();
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn continuous_label_updates_allow_confirmation_before_a_slow_refresh_finishes() {
    with_select_app(|mut app, _, _| {
        let mut client = start(&mut app);
        app.move_selection(SelectMove::Next);
        app.reload_select_items();
        let buffered = DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns());
        // Deliberately withhold the worker's completion while accepting one edit per frame.
        for revision in 2..=33 {
            let mut update = definition();
            update.items[2].title = Some(format!("Status {revision}"));
            let mut result = send_edit(&client, Edit::Update(update));
            app.poll_external_folders();
            client.deliver_reply();
            assert_eq!(result.try_recv(), Ok(Ok(revision)));
            assert!(app.select.list_loader.loading());
            app.enter_or_play_selected();
            for expected in ["folder.selection_changed", "folder.activated"] {
                let event = client.event();
                assert_eq!(event.event, expected);
                assert_eq!((event.focus.item.as_str(), event.focus.revision), ("reset", revision));
            }
            assert_eq!(app.select.select_items[2].display_name(), format!("Status {revision}"));
        }
        finish_select_list_load(&mut app);
        assert_eq!(app.select.select_items[2].display_name(), "Status 33");
        assert_eq!(app.select.selected_index, 1);
        assert!(client.outgoing.is_empty());
        app.render_current_scene(None);
        assert!(!app.select_navigation_blocks_buffered_input(buffered));
        app.move_selection(SelectMove::First);
        assert_eq!(edit(&mut app, &mut client, Edit::Update(definition())), 34);
        assert_eq!(client.event().focus.item, "pick");
        app.enter_or_play_selected();
        finish_select_list_load(&mut app);
        assert!(in_picker(&app.select.folder_stack));
        assert!(!app.play_launch_busy());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn removing_the_selected_tail_cannot_activate_the_unchanged_row_above_it() {
    with_select_app(|mut app, _, _| {
        let mut client = start(&mut app);
        app.move_selection(SelectMove::Last);
        app.poll_select_list();
        assert_eq!(client.event().focus.item, "repeat");
        app.render_current_scene(None);
        let mut update = definition();
        update.items.truncate(2);
        assert_eq!(edit(&mut app, &mut client, Edit::Update(update)), 2);
        assert_eq!(app.select.selected_index, 1);
        assert_eq!(client.event().focus.item, "reset");
        // The reset row is unchanged at index 1 but was not the selected row.
        app.enter_or_play_selected();
        assert!(client.outgoing.is_empty());
        app.render_current_scene(None);
        app.enter_or_play_selected();
        let event = client.event();
        assert_eq!(event.event, "folder.activated");
        assert_eq!(event.focus.item, "reset");
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_late_refresh_cannot_move_the_cursor_off_a_new_menu_entry() {
    with_select_app(|mut app, _, _| {
        let mut client = start(&mut app);
        app.reload_select_items();
        let mut update = definition();
        update.items.push(Entry {
            kind: Kind::Action,
            item: "new".into(),
            title: Some("New".into()),
            sha256: None,
        });
        let mut result = send_edit(&client, Edit::Update(update));
        app.poll_external_folders();
        client.deliver_reply();
        assert_eq!(result.try_recv(), Ok(Ok(2)));
        assert_eq!(client.event().focus.revision, 2);
        app.move_selection(SelectMove::Last);
        app.render_current_scene(None);
        finish_select_list_load(&mut app);
        assert_eq!(app.select.selected_index, 4);
        app.enter_or_play_selected();
        for expected in ["folder.selection_changed", "folder.activated"] {
            let event = client.event();
            assert_eq!(event.event, expected);
            assert_eq!((event.focus.item.as_str(), event.focus.revision), ("new", 2));
        }
        assert!(client.outgoing.is_empty());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_failed_root_refresh_retries_a_registration_without_another_edit() {
    with_select_app(|mut app, _, _| {
        let (session, mut client) = channel();
        app.integrations.external_folders = Some(session);
        let library = app.boot.app_paths.library_db.clone();
        app.boot.app_paths.library_db = library.with_file_name("missing.db");
        assert_eq!(edit(&mut app, &mut client, Edit::Register(definition())), 1);
        assert!(app.select.list_loader.loading());
        // Only the first worker captured the missing database.
        app.boot.app_paths.library_db = library;
        finish_select_list_load(&mut app);
        assert!(app.select.select_items.iter().all(|row| row.display_name() != "練習"));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.select.list_loader.loading() {
            app.poll_select_list();
            assert!(Instant::now() < deadline, "no retry after the failed registration refresh");
            std::thread::sleep(Duration::from_millis(1));
        }
        finish_select_list_load(&mut app);
        assert_eq!(app.select.select_items[0].display_name(), "練習");
        assert!(client.outgoing.is_empty());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn menu_edits_preserve_focus_and_do_not_reload_an_unrelated_list() {
    with_select_app(|mut app, _, _| {
        let mut client = start(&mut app);
        app.move_selection(SelectMove::Next);
        app.enter_or_play_selected();
        assert_eq!(client.event().focus.item, "reset");
        assert_eq!(client.event().event, "folder.activated");
        let other = Definition { folder: "other".into(), ..definition() };
        assert_eq!(edit(&mut app, &mut client, Edit::Register(other)), 2);
        assert!(!app.select.list_loader.loading());
        app.enter_or_play_selected();
        assert_eq!(client.event().focus.revision, 1);

        let mut update = definition();
        update.title = "Training".into();
        update.items.swap(0, 1);
        assert_eq!(edit(&mut app, &mut client, Edit::Update(update)), 3);
        assert!(!app.select.list_loader.loading());
        assert_eq!(app.select.selected_index, 0);
        assert_eq!(app.select.entered_folder_titles, [Some("Training".into())]);
        let changed = client.event();
        assert_eq!(changed.event, "folder.selection_changed");
        assert_eq!((changed.focus.item.as_str(), changed.focus.revision), ("reset", 3));
        app.enter_or_play_selected(); // The previous frame showed a different item at index 0.
        assert!(client.outgoing.is_empty());
        let buffered = DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns());
        app.render_current_scene(None);
        assert!(app.select_navigation_blocks_buffered_input(buffered));
        app.enter_or_play_selected();
        assert_eq!(client.event().event, "folder.activated");

        app.open_key_config_from_select();
        finish_select_list_load(&mut app);
        assert!(in_settings_stack(&app.select.folder_stack));
        app.exit_folder();
        finish_select_list_load(&mut app);
        assert_eq!(app.select.selected_index, 0);
        app.move_selection(SelectMove::Next);
        browse(&mut app);
        assert_eq!(client.event().focus.item, "pick");
        let mut update = definition();
        update.items[0].title = Some("Choose".into());
        assert_eq!(edit(&mut app, &mut client, Edit::Update(update)), 4);
        assert!(!app.select.list_loader.loading());
        assert_eq!(app.select.entered_folder_titles[1].as_deref(), Some("Choose"));
        assert_eq!(client.event().focus.revision, 4);
        app.enter_or_play_selected();
        let deadline = Instant::now() + Duration::from_secs(10);
        while client.outgoing.is_empty() {
            app.poll_select_list();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let activated = client.event();
        assert_eq!(activated.event, "folder.activated");
        assert_eq!(activated.title.as_deref(), Some("Original"));
        finish_select_list_load(&mut app);
        assert_eq!(app.select.folder_stack.len(), 1);
        assert_eq!(app.select.selected_index, 0);
        assert!(!app.play_launch_busy());
        drop(client);
        app.poll_select_list();
        finish_select_list_load(&mut app);
        assert!(app.select.folder_stack.is_empty());
        assert!(app.integrations.external_folders.is_none());
        assert!(!app.play_launch_busy());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn skin_confirmations_leave_the_session_mode_and_play_state_untouched() {
    with_select_app(|mut app, _, _| {
        let mut client = start(&mut app);
        app.set_session_mode(SessionMode::Autoplay);
        app.move_selection(SelectMove::Next);
        app.poll_select_list();
        assert_eq!(client.event().focus.item, "reset");
        for event in [15, 16, 315] {
            app.execute_select_skin_event(event, 1);
            let activated = client.event();
            assert_eq!(activated.event, "folder.activated");
            assert_eq!(activated.focus.item, "reset");
            assert_eq!(app.select.session_mode, SessionMode::Autoplay);
            assert_eq!(app.boot.profile_config.play.session_mode, Some(SessionMode::Autoplay));
            assert!(app.select.session_mode_once.is_none());
            assert!(!app.play_launch_busy());
        }
        assert!(client.outgoing.is_empty());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_late_browse_result_cannot_confirm_a_different_cursor_or_leave_the_folder() {
    with_select_app(|mut app, _, _| {
        let client = start(&mut app);
        browse(&mut app);
        app.select.select_items.push(SelectItem::Chart(select_chart_row(99)));
        app.enter_or_play_selected();
        // Queue the reply, then move before the window thread polls it.
        let (tx, rx) = oneshot::channel();
        let session = app.integrations.external_folders.as_mut().unwrap();
        session.pending.as_mut().unwrap().rx = rx;
        assert!(
            tx.send(Ok(ChartInfo {
                sha256: "ab".repeat(32),
                title: "Old selection".into(),
                length_ms: 100,
                has_bms_random: false,
            }))
            .is_ok()
        );
        app.move_selection(SelectMove::Next);
        app.poll_select_list();
        assert!(client.outgoing.is_empty());
        assert!(!app.select_navigation_pending());
        assert_eq!(app.select.folder_stack.len(), 3);
        assert!(app.integrations.external_folders.as_ref().unwrap().pending.is_none());
        assert!(!app.play_launch_busy());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_room_owns_select_until_leave_and_external_edits_survive() {
    with_select_app(|mut app, _, _| {
        let mut client = start(&mut app);
        browse(&mut app);
        let hash = app.selected_chart_row().unwrap().score_sha256().unwrap();
        assert!(!app.chart_jump_complete(ChartJumpTarget::Hash(hash)));
        app.enter_or_play_selected();
        assert!(app.integrations.external_folders.as_ref().unwrap().pending.is_some());
        app.arena_drop_pending_starts();
        assert!(app.integrations.external_folders.as_ref().unwrap().pending.is_none());
        let port = join(&mut app);
        app.enter_or_play_selected();
        assert!(!app.select_navigation_pending());
        app.poll_select_list();
        assert!(app.select.list_loader.loading());
        assert_eq!(client.event().event, "folder.closed");
        // The proposal matches the old cursor, but the picker is about to disappear.
        let mut snapshot = propose_chart(&port, AttemptId(3), hash);
        app.poll_arena();
        finish_select_list_load(&mut app);
        app.poll_arena();
        finish_select_list_load(&mut app);
        assert!(!in_tool_folder(&app.select.folder_stack));
        assert!(app.chart_jump_complete(ChartJumpTarget::Hash(hash)));
        let update = Definition { title: "Updated".into(), ..definition() };
        assert_eq!(edit(&mut app, &mut client, Edit::Update(update)), 2);
        assert!(!app.select.list_loader.loading());
        snapshot.room.phase = Phase::Idle;
        snapshot.room.attempt = None;
        port.set_snapshot(snapshot);
        app.poll_arena();
        finish_select_list_load(&mut app);
        assert!(app.select.folder_stack.is_empty());
        assert!(app.select.select_items.iter().all(|item| item.display_name() != "Updated"));
        assert!(client.outgoing.is_empty());
        app.arena.session = None;
        app.poll_select_list();
        finish_select_list_load(&mut app);
        assert_eq!(app.select.select_items[0].display_name(), "Updated");
        assert!(client.outgoing.is_empty());
        assert!(!app.play_launch_busy());
    });
}
