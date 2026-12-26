//! Entering a room and giving the seat back.

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent};
use bmz_arena_proto::{CloseReason, FromRelay, PROTOCOL, PeerMessage, Recipient, RoomId, ToRelay};
use tokio::net::TcpListener;
use tokio::time::Instant;

use super::fake::*;
use crate::endpoint::RelayUrl;
use crate::handle::{ArenaHandle, EndReason, EntryError, LinkStatus, RoomTarget};
use crate::timing::Timing;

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
