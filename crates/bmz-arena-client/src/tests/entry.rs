//! Entering a room and giving the seat back.

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent};
use bmz_arena_proto::{CloseReason, FromRelay, PROTOCOL, PeerMessage, Recipient, RoomId, ToRelay};
use tokio::net::TcpListener;
use tokio::time::{Instant, sleep, timeout};

use super::fake::*;
use crate::endpoint::RelayUrl;
use crate::handle::{ArenaHandle, EndReason, EntryError, LinkStatus, RoomTarget};
use crate::timing::Timing;

async fn no_more_connections(relay: &FakeRelay) {
    let another = timeout(Duration::from_secs(1), relay.accept()).await;
    assert!(another.is_err(), "another connection");
}

fn spawn(relay: &RelayUrl, room: RoomTarget, timing: Timing) -> ArenaHandle {
    ArenaHandle::spawn_timed(GENERATION, options(relay, room), ids(), timing)
}

#[tokio::test]
async fn creates_a_room_and_enters_it_as_the_host() {
    let relay = FakeRelay::new().await;
    let handle = spawn(&relay.url, RoomTarget::Create { capacity: 2 }, timing());
    assert!(handle.snapshot().is_none());
    assert_eq!(handle.status().link, LinkStatus::Connecting);
    let request = relay.http("200 OK", r#"{"room_id":"ABCDEFGH","host_ticket":"ticket-1"}"#).await;
    assert!(request.starts_with("POST /rooms HTTP/1.1"), "{request}");
    assert!(request.ends_with(r#"{"capacity":2}"#), "{request}");
    let mut socket = relay.accept().await;
    assert_eq!(socket.path, "/rooms/ABCDEFGH/ws");
    assert_eq!(
        socket.receive().await,
        ToRelay::Join {
            room: RoomId(ROOM.into()),
            name: "tester".into(),
            protocol: PROTOCOL,
            ticket: Some("ticket-1".into()),
        }
    );
    socket.send(&FromRelay::Welcome(welcome(1, false))).await;
    // The first poll: `Hello` and the first `State`.
    assert!(matches!(
        socket.receive().await,
        ToRelay::Send { to: Recipient::All, body: PeerMessage::Hello { .. } }
    ));
    socket.receive_until(|m| matches!(m, ToRelay::Send { body: PeerMessage::State(_), .. })).await;
    link_is(&handle, LinkStatus::Connected).await;
    assert_eq!(handle.status().room_id, Some(RoomId(ROOM.into())));
    let snapshot = handle.snapshot().unwrap();
    assert!(snapshot.is_host);
    assert_eq!(snapshot.room.seats.len(), 2);
}

#[tokio::test]
async fn joins_as_a_guest_and_then_does_what_was_queued() {
    let relay = FakeRelay::new().await;
    let mut handle = spawn(&relay.url, join(), timing());
    handle
        .command(ArenaCommand::Action {
            request_id: 1,
            expected_revision: 99,
            action: Action::NextRound,
        })
        .unwrap();
    let mut socket = relay.accept().await;
    assert!(matches!(socket.receive().await, ToRelay::Join { ticket: None, .. }));
    socket.send(&FromRelay::Welcome(welcome(2, false))).await;
    assert!(matches!(
        socket.receive().await,
        ToRelay::Send { body: PeerMessage::Hello { .. }, .. }
    ));
    let event = next_event(&mut handle).await;
    assert!(matches!(event, ArenaEvent::ActionResult { request_id: 1, ok: false, .. }));
    assert_eq!(handle.snapshot().unwrap().my_seat, 2);
    assert!(!handle.snapshot().unwrap().is_host);
}

#[tokio::test]
async fn a_refused_entry_tells_why() {
    for reason in [CloseReason::Full, CloseReason::NotFound, CloseReason::VersionMismatch] {
        let relay = FakeRelay::new().await;
        let mut handle = spawn(&relay.url, join(), timing());
        let mut socket = relay.accept().await;
        socket.receive().await;
        socket.send(&FromRelay::Closed { reason }).await;
        ended(&handle, EndReason::Entry(EntryError::Refused(reason))).await;
        assert!(handle.try_event().is_none());
        assert_eq!(handle.command(ArenaCommand::Sync).unwrap_err(), crate::CommandError::Stopped);
    }
}

#[tokio::test]
async fn an_answer_that_is_not_one_of_a_relay_ends_the_entry() {
    let relay = FakeRelay::new().await;
    let handle = spawn(&relay.url, join(), timing());
    let mut socket = relay.accept().await;
    socket.receive().await;
    socket.send_text("not json").await;
    ended(&handle, EndReason::Entry(EntryError::BadResponse)).await;

    // A relay that is closed, and an answer without a room.
    for (status, body) in [("503 Service Unavailable", "{}"), ("200 OK", "{}")] {
        let handle = spawn(&relay.url, RoomTarget::Create { capacity: 2 }, timing());
        relay.http(status, body).await;
        ended(&handle, EndReason::Entry(EntryError::BadResponse)).await;
    }
    // A room id that would change the path.
    let handle = spawn(&relay.url, RoomTarget::Create { capacity: 2 }, timing());
    relay.http("200 OK", r#"{"room_id":"../x","host_ticket":"t"}"#).await;
    ended(&handle, EndReason::Entry(EntryError::BadResponse)).await;
}

#[tokio::test]
async fn a_room_id_that_cannot_be_one_is_not_asked_for() {
    let relay = FakeRelay::new().await;
    let room = RoomTarget::Join { room: RoomId("ab/../cd".into()) };
    let handle = spawn(&relay.url, room, timing());
    ended(&handle, EndReason::Entry(EntryError::Refused(CloseReason::NotFound))).await;
}

#[tokio::test]
async fn a_relay_that_is_not_there_is_unreachable() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = RelayUrl::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    drop(listener);
    for room in [join(), RoomTarget::Create { capacity: 2 }] {
        let handle = spawn(&url, room, timing());
        ended(&handle, EndReason::Entry(EntryError::Unreachable)).await;
    }
}

#[tokio::test]
async fn a_seat_given_after_the_wait_is_given_back() {
    let relay = FakeRelay::new().await;
    let timing = Timing { join_wait: Duration::from_millis(100), ..timing() };
    let started = Instant::now();
    let handle = spawn(&relay.url, join(), timing);
    let mut socket = relay.accept().await;
    socket.receive().await;
    link_is(&handle, LinkStatus::Ended(EndReason::Entry(EntryError::NoResponse))).await;
    not_before(started, Duration::from_millis(100));
    socket.send(&FromRelay::Welcome(welcome(2, false))).await;
    socket.expect_leave().await;
    until("the end of the task", || !handle.is_running()).await;
    // Confirmed: nothing is tried again.
    no_more_connections(&relay).await;
}

#[tokio::test]
async fn a_handle_dropped_while_entering_gives_the_seat_back() {
    let relay = FakeRelay::new().await;
    let handle = spawn(&relay.url, join(), timing());
    let mut socket = relay.accept().await;
    socket.receive().await;
    drop(handle);
    socket.send(&FromRelay::Welcome(welcome(2, false))).await;
    // Nothing of a session is sent first.
    assert_eq!(socket.receive().await, ToRelay::Leave);
    let _ = socket.socket.close(None).await;
    while socket.try_receive().await.is_some() {}
    no_more_connections(&relay).await;
}

#[tokio::test]
async fn a_dropped_handle_gives_the_seat_back() {
    for seat in [1, 2] {
        let (_relay, handle, mut socket) = entered(seat, timing()).await;
        drop(handle);
        socket.expect_leave().await;
    }
}

#[tokio::test]
async fn shutdown_waits_for_the_leave_to_be_written() {
    let (_relay, handle, mut socket) = entered(2, timing()).await;
    let relay_side = async {
        socket.expect_leave().await;
    };
    tokio::join!(handle.shutdown(Duration::from_secs(20)), relay_side);
}

#[tokio::test]
async fn leaving_sends_leave_and_closes() {
    let (_relay, mut handle, mut socket) = entered(2, timing()).await;
    let expected_revision = handle.snapshot().unwrap().revision;
    handle
        .command(ArenaCommand::Action { request_id: 5, expected_revision, action: Action::Leave })
        .unwrap();
    socket.expect_leave().await;
    closed(&mut handle, CloseReason::Left).await;
    let event = next_event(&mut handle).await;
    assert!(matches!(event, ArenaEvent::ActionResult { request_id: 5, ok: true, .. }));
    assert!(handle.snapshot().unwrap().leaving);
    ended(&handle, EndReason::Closed(CloseReason::Left)).await;
}

#[tokio::test]
async fn a_room_closed_by_the_relay_ends_the_task() {
    let (_relay, mut handle, mut socket) = entered(2, timing()).await;
    socket.send(&FromRelay::Closed { reason: CloseReason::HostLeft }).await;
    closed(&mut handle, CloseReason::HostLeft).await;
    ended(&handle, EndReason::Closed(CloseReason::HostLeft)).await;
}

/// A handle dropped while the answer to `Join` is awaited. The relay does not answer the `Leave`
/// of the connection that was entered: `shutdown` ends when the task does.
async fn give_up_entering(timing: Timing) -> (FakeRelay, FakeSocket, tokio::task::JoinHandle<()>) {
    let relay = FakeRelay::new().await;
    let handle = spawn(&relay.url, join(), timing);
    let mut socket = relay.accept().await;
    socket.receive().await;
    let ending = tokio::spawn(handle.shutdown(Duration::from_secs(60)));
    // The handle is dropped by the first poll of `shutdown`.
    tokio::task::yield_now().await;
    socket.send(&FromRelay::Welcome(welcome(2, false))).await;
    assert_eq!(socket.receive().await, ToRelay::Leave);
    (relay, socket, ending)
}

fn short_flush() -> Timing {
    Timing { leave_flush: Duration::from_millis(300), ..timing() }
}

#[tokio::test]
async fn a_leave_of_a_dropped_entry_that_is_not_answered_is_sent_again() {
    let (relay, _dead, ending) = give_up_entering(short_flush()).await;
    let mut socket = relay.resume(2).await;
    socket.expect_leave().await;
    within("the end of the task", ending).await.unwrap();
    no_more_connections(&relay).await;
}

#[tokio::test]
async fn a_leave_of_a_late_welcome_that_is_not_answered_is_sent_again() {
    let relay = FakeRelay::new().await;
    // Also how long an answer to `Resume` is waited for.
    let timing = Timing { join_wait: Duration::from_secs(1), ..short_flush() };
    let handle = spawn(&relay.url, join(), timing);
    let mut dead = relay.accept().await;
    dead.receive().await;
    let status = LinkStatus::Ended(EndReason::Entry(EntryError::NoResponse));
    link_is(&handle, status).await;
    dead.send(&FromRelay::Welcome(welcome(2, false))).await;
    assert_eq!(dead.receive().await, ToRelay::Leave);
    let mut socket = relay.resume(2).await;
    socket.expect_leave().await;
    until("the end of the task", || !handle.is_running()).await;
    assert_eq!(handle.status().link, status);
}

#[tokio::test]
async fn a_refused_resume_ends_the_giving_back_of_a_dropped_entry() {
    let (relay, _dead, ending) = give_up_entering(short_flush()).await;
    let mut socket = relay.accept().await;
    socket.expect_resume(2).await;
    socket.send(&FromRelay::Closed { reason: CloseReason::ResumeRefused }).await;
    within("the end of the task", ending).await.unwrap();
    no_more_connections(&relay).await;
}

/// The attempts are one at a time and stop `give_up` after the `Leave` went unanswered.
#[tokio::test]
async fn giving_back_a_dropped_entry_is_given_up() {
    let timing = Timing {
        join_wait: Duration::from_secs(1),
        give_up: Duration::from_secs(4),
        ..short_flush()
    };
    let (relay, _dead, ending) = give_up_entering(timing).await;
    let started = Instant::now();
    let mut first = relay.accept().await;
    first.expect_resume(2).await;
    let mut second = relay.accept().await;
    assert!(first.try_receive().await.is_none(), "the first attempt was still open");
    second.expect_resume(2).await;
    within("the end of the task", ending).await.unwrap();
    // `give_up` counts from just before `started`.
    not_before(started, Duration::from_secs(3));
}

#[tokio::test]
async fn a_task_that_gives_a_late_seat_back_shows_that_it_is_alive() {
    let relay = FakeRelay::new().await;
    let timing = Timing {
        join_wait: Duration::from_secs(1),
        give_up: Duration::from_secs(4),
        beat: Duration::from_millis(50),
        ..short_flush()
    };
    let handle = spawn(&relay.url, join(), timing);
    let mut dead = relay.accept().await;
    dead.receive().await;
    link_is(&handle, LinkStatus::Ended(EndReason::Entry(EntryError::NoResponse))).await;
    dead.send(&FromRelay::Welcome(welcome(2, false))).await;
    let mut socket = relay.accept().await;
    socket.expect_resume(2).await;
    sleep(Duration::from_secs(2)).await;
    assert!(handle.is_running());
    assert!(handle.stalled_for() < Duration::from_millis(1500), "{:?}", handle.stalled_for());
    until("the end of the task", || !handle.is_running()).await;
}

/// The snapshot shown when the room is entered is as new as the `State` already sent.
#[tokio::test]
async fn the_first_snapshot_of_a_host_has_the_first_state() {
    let relay = FakeRelay::new().await;
    let handle = spawn(&relay.url, RoomTarget::Create { capacity: 2 }, timing());
    relay.http("200 OK", r#"{"room_id":"ABCDEFGH","host_ticket":"ticket-1"}"#).await;
    let mut socket = relay.accept().await;
    socket.receive().await;
    socket.send(&FromRelay::Welcome(welcome(1, false))).await;
    let sent = host_seq_of(&mut socket).await;
    link_is(&handle, LinkStatus::Connected).await;
    assert_eq!(handle.snapshot().unwrap().room.host_seq, sent);
}

/// The `host_seq` of the next `State` the task sends.
async fn host_seq_of(socket: &mut FakeSocket) -> u64 {
    let message = socket
        .receive_until(|m| matches!(m, ToRelay::Send { body: PeerMessage::State(_), .. }))
        .await;
    match message {
        ToRelay::Send { body: PeerMessage::State(state), .. } => state.host_seq,
        other => panic!("{other:?}"),
    }
}

/// A guard: whoever sees `Connected` finds a snapshot and the room.
#[tokio::test]
async fn a_connected_status_comes_with_the_snapshot_and_the_room() {
    for seat in [1, 2] {
        let (_relay, handle, _socket) = entered(seat, timing()).await;
        assert!(handle.snapshot().is_some(), "seat {seat}");
        assert_eq!(handle.status().room_id, Some(RoomId(ROOM.into())), "seat {seat}");
    }
}

/// A guard: the snapshot of a host that resumed matches the last `State` it sent.
#[tokio::test]
async fn the_snapshot_of_a_resumed_host_has_its_last_state() {
    let (relay, handle, socket) = entered(1, timing()).await;
    drop(socket);
    let mut socket = relay.resume(1).await;
    let sent = host_seq_of(&mut socket).await;
    link_is(&handle, LinkStatus::Connected).await;
    sleep(Duration::from_millis(100)).await;
    assert_eq!(handle.snapshot().unwrap().room.host_seq, sent);
}
