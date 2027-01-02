//! One Winit event loop per test process. No room or companion network is used.
use super::*;
use crate::app::SelectItem;
use crate::app::arena_flow::battle::StartRun;
use crate::app::arena_flow::state::{ArenaPhase, ArenaRuntime, LeaveRequest};
use crate::app::arena_flow::tests::FakePort;
use crate::app::input_runtime::ControlInputEvent;
use crate::app::tests::arena::with_select_app;
use crate::app::tests::{finish_select_list_load, select_chart_row};
use winit::event::ElementState;
use winit::keyboard::{KeyCode, PhysicalKey};

fn dispatch(app: &mut WinitApp, action: Action) -> oneshot::Receiver<Outcome> {
    let (reply, response) = oneshot::channel();
    Request { action, reply }.dispatch(app);
    response
}

fn expect(app: &mut WinitApp, action: Action, outcome: Outcome) {
    assert_eq!(dispatch(app, action).try_recv().unwrap(), outcome);
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_room_takes_priority_over_a_pending_request_until_it_is_left() {
    with_select_app(|mut app, chart_id, _| {
        let (events, rx) = playback::channel();
        app.integrations.playback = Some(events);
        let hash = app.boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
        let id = AttemptId(1);
        expect(&mut app, Action::CanStart, Outcome::Available(true));
        let mut pending = dispatch(&mut app, Action::Play(id, hash));
        expect(&mut app, Action::CanStart, Outcome::Available(false));

        app.arena_drop_pending_starts();
        assert_eq!(pending.try_recv().unwrap(), Outcome::Busy);
        app.arena.session = Some(ArenaRuntime::new(Box::new(FakePort::default()), 1));
        let unavailable = |app: &mut WinitApp| {
            expect(app, Action::CanStart, Outcome::Available(false));
            expect(app, Action::Play(AttemptId(2), hash), Outcome::Busy);
            expect(app, Action::Select(hash), Outcome::Busy);
            expect(app, Action::Release(id, 0), Outcome::Stale);
            expect(app, Action::Cancel(id), Outcome::Stale);
            assert!(!app.play_launch_busy());
        };
        unavailable(&mut app); // entering
        let session = app.arena.session.as_mut().unwrap();
        session.phase = ArenaPhase::Joined;
        session.battle.start = Some(StartRun::new(id, 1, chart_id));
        unavailable(&mut app);
        app.arena.session.as_mut().unwrap().reconnecting_since = Some(Instant::now());
        unavailable(&mut app);
        let session = app.arena.session.as_mut().unwrap();
        session.reconnecting_since = None;
        session.leaving = Some(LeaveRequest { request_id: 4, retried: false });
        unavailable(&mut app);
        let start = app.arena.session.take().unwrap().battle.start.unwrap();
        assert_eq!(start.attempt_id, id);
        assert!(start.deadline().is_none());
        assert!(rx.is_empty());
        expect(&mut app, Action::CanStart, Outcome::Available(true));
        expect(&mut app, Action::Play(id, hash), Outcome::Stale);

        // User input before verification finishes wins even if the file matched.
        let mut pending = dispatch(&mut app, Action::Play(AttemptId(2), hash));
        app.select.selection_generation += 1;
        app.poll_play_control();
        assert_eq!(pending.try_recv().unwrap(), Outcome::Busy);
        assert!(!app.play_launch_busy());
    });
}

fn wait_for_navigation(app: &mut WinitApp, hash: [u8; 32]) -> oneshot::Receiver<Outcome> {
    let response = dispatch(app, Action::Select(hash));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.select_navigation_pending() {
        app.poll_play_control();
        assert!(app.control.pending.is_some());
        assert!(Instant::now() < deadline, "verification did not complete");
        std::thread::sleep(Duration::from_millis(1));
    }
    response
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn a_late_list_cannot_move_the_cursor_after_escape_or_disconnect() {
    with_select_app(|mut app, chart_id, _| {
        let (events, rx) = playback::channel();
        app.integrations.playback = Some(events);
        let hash = app.boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
        let before = app.select.folder_stack.clone();
        app.select.select_items.clear();

        let mut pending = wait_for_navigation(&mut app, hash);
        let escape = ControlInputEvent::keyboard_parts(
            PhysicalKey::Code(KeyCode::Escape),
            ElementState::Pressed,
            false,
        );
        assert!(app.route_select_navigation_control(&escape, true));
        assert_eq!(pending.try_recv().unwrap(), Outcome::Busy);
        assert!(!app.select_navigation_pending());
        assert_eq!(app.select.folder_stack, before);

        // Poll the completed list *before* the control job, just as a redraw does.
        let mut pending = wait_for_navigation(&mut app, hash);
        drop(rx);
        finish_select_list_load(&mut app);
        assert_eq!(pending.try_recv().unwrap(), Outcome::Busy);
        assert_eq!(app.select.folder_stack, before);
        assert!(app.selected_chart_row().is_none());
    });
}

#[test]
#[ignore = "requires an isolated Winit event loop and offscreen GPU; run alone with --ignored"]
fn selection_moves_to_the_verified_copy_when_the_current_file_was_replaced() {
    with_select_app(|mut app, chart_id, path| {
        let (events, _rx) = playback::channel();
        app.integrations.playback = Some(events);
        let hash = app.boot.library_db.chart_sha256_by_chart_id(chart_id).unwrap().unwrap();
        let mut row = select_chart_row(chart_id as usize);
        row.chart.as_mut().unwrap().sha256 = hash;
        app.select.select_items = vec![SelectItem::Chart(row)];
        app.select.selected_index = 0;
        std::fs::write(path, "#TITLE Changed\n#BPM 160\n#00012:01\n").unwrap();
        let mut pending = wait_for_navigation(&mut app, hash);
        finish_select_list_load(&mut app);
        app.poll_play_control();
        assert_eq!(pending.try_recv().unwrap(), Outcome::Selected);
        let chart = app.selected_chart_row().unwrap().chart.as_ref().unwrap();
        assert_eq!(chart.sha256, hash);
        assert_ne!(chart.chart_id, chart_id);
    });
}
