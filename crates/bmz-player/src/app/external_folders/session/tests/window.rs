//! One Winit event loop per test process. The chart database and profile are temporary.
use super::*;
use crate::app::tests::arena::{join, propose_chart, with_select_app};
use crate::app::tests::{finish_select_list_load, select_chart_row};
use crate::app::{ChartJumpTarget, SelectMove, SessionMode, in_settings_stack};
use bmz_arena_proto::{AttemptId, Phase};

fn edit(app: &mut WinitApp, client: &Client, edit: Edit) -> u64 {
    let (reply, mut result) = oneshot::channel();
    client.requests.try_send(Request { edit, reply }).unwrap();
    app.poll_select_list();
    result.try_recv().unwrap().unwrap()
}

fn start(app: &mut WinitApp) -> Client {
    let (session, mut client) = channel();
    app.integrations.external_folders = Some(session);
    assert_eq!(edit(app, &client, Edit::Register(definition())), 1);
    finish_select_list_load(app);
    assert_eq!(app.select.select_items[0].display_name(), "練習");
    app.select.selected_index = 0;
    app.enter_or_play_selected();
    finish_select_list_load(app);
    assert_eq!(app.select.folder_stack.len(), 1);
    assert_eq!(client.events.try_recv().unwrap().event, "folder.opened");
    assert_eq!(client.events.try_recv().unwrap().focus.item, "pick");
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
fn menu_edits_preserve_focus_and_do_not_reload_an_unrelated_list() {
    with_select_app(|mut app, _, _| {
        let mut client = start(&mut app);
        app.move_selection(SelectMove::Next);
        app.enter_or_play_selected();
        assert_eq!(client.events.try_recv().unwrap().focus.item, "reset");
        assert_eq!(client.events.try_recv().unwrap().event, "folder.activated");
        let other = Definition { folder: "other".into(), ..definition() };
        assert_eq!(edit(&mut app, &client, Edit::Register(other)), 2);
        assert!(!app.select.list_loader.loading());
        app.enter_or_play_selected();
        assert_eq!(client.events.try_recv().unwrap().focus.revision, 1);

        let mut update = definition();
        update.title = "Training".into();
        update.items.swap(0, 1);
        assert_eq!(edit(&mut app, &client, Edit::Update(update)), 3);
        app.enter_or_play_selected(); // The old label must not run the new action.
        assert!(client.events.is_empty());
        finish_select_list_load(&mut app);
        assert_eq!(app.select.selected_index, 0);
        assert_eq!(app.select.entered_folder_titles, [Some("Training".into())]);
        let changed = client.events.try_recv().unwrap();
        assert_eq!(changed.event, "folder.selection_changed");
        assert_eq!((changed.focus.item.as_str(), changed.focus.revision), ("reset", 3));

        app.open_key_config_from_select();
        finish_select_list_load(&mut app);
        assert!(in_settings_stack(&app.select.folder_stack));
        app.exit_folder();
        finish_select_list_load(&mut app);
        assert_eq!(app.select.selected_index, 0);
        app.move_selection(SelectMove::Next);
        browse(&mut app);
        assert_eq!(client.events.try_recv().unwrap().focus.item, "pick");
        let mut update = definition();
        update.items[0].title = Some("Choose".into());
        assert_eq!(edit(&mut app, &client, Edit::Update(update)), 4);
        assert!(!app.select.list_loader.loading());
        assert_eq!(app.select.entered_folder_titles[1].as_deref(), Some("Choose"));
        assert_eq!(client.events.try_recv().unwrap().focus.revision, 4);
        app.enter_or_play_selected();
        let deadline = Instant::now() + Duration::from_secs(10);
        while client.events.is_empty() {
            app.poll_select_list();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let activated = client.events.try_recv().unwrap();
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
        assert_eq!(client.events.try_recv().unwrap().focus.item, "reset");
        for event in [15, 16, 315] {
            app.execute_select_skin_event(event, 1);
            let activated = client.events.try_recv().unwrap();
            assert_eq!(activated.event, "folder.activated");
            assert_eq!(activated.focus.item, "reset");
            assert_eq!(app.select.session_mode, SessionMode::Autoplay);
            assert_eq!(app.boot.profile_config.play.session_mode, Some(SessionMode::Autoplay));
            assert!(app.select.session_mode_once.is_none());
            assert!(!app.play_launch_busy());
        }
        assert!(client.events.is_empty());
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
        assert!(client.events.is_empty());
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
        assert_eq!(client.events.try_recv().unwrap().event, "folder.closed");
        // The proposal matches the old cursor, but the picker is about to disappear.
        let mut snapshot = propose_chart(&port, AttemptId(3), hash);
        app.poll_arena();
        finish_select_list_load(&mut app);
        app.poll_arena();
        finish_select_list_load(&mut app);
        assert!(!in_tool_folder(&app.select.folder_stack));
        assert!(app.chart_jump_complete(ChartJumpTarget::Hash(hash)));
        let update = Definition { title: "Updated".into(), ..definition() };
        assert_eq!(edit(&mut app, &client, Edit::Update(update)), 2);
        assert!(!app.select.list_loader.loading());
        snapshot.room.phase = Phase::Idle;
        snapshot.room.attempt = None;
        port.set_snapshot(snapshot);
        app.poll_arena();
        finish_select_list_load(&mut app);
        assert!(app.select.folder_stack.is_empty());
        assert!(app.select.select_items.iter().all(|item| item.display_name() != "Updated"));
        assert!(client.events.is_empty());
        app.arena.session = None;
        app.poll_select_list();
        finish_select_list_load(&mut app);
        assert_eq!(app.select.select_items[0].display_name(), "Updated");
        assert!(client.events.is_empty());
        assert!(!app.play_launch_busy());
    });
}
