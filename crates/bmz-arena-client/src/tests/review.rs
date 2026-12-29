//! Cases that are easy to get wrong: a link that died without a word, an answer that is not
//! ours, a task that stood still, and the edges of the limits.

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent};
use bmz_arena_proto::{CloseReason, FromRelay, ToRelay};
use futures_util::{SinkExt, StreamExt};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

use super::fake::*;
use crate::endpoint::RelayUrl;
use crate::handle::{ArenaHandle, EndReason, EntryError, LinkStatus, RoomTarget};
use crate::timing::Timing;

fn short_flush() -> Timing {
    Timing { leave_flush: Duration::from_millis(500), ..timing() }
}

fn leave(handle: &ArenaHandle, request_id: u64) {
    let expected_revision = handle.snapshot().unwrap().revision;
    handle
        .command(ArenaCommand::Action { request_id, expected_revision, action: Action::Leave })
        .unwrap();
}

async fn no_more_connections(relay: &FakeRelay) {
    let another = timeout(Duration::from_secs(1), relay.accept()).await;
    assert!(another.is_err(), "another connection");
}

/// Nothing is read from the first connection and nothing closes it: the `Leave` written to it
/// may never arrive.
#[tokio::test]
async fn a_leave_the_relay_does_not_answer_is_sent_again() {
    let (relay, handle, _dead) = entered(2, short_flush()).await;
    drop(handle);
    let mut socket = relay.resume(2).await;
    assert_eq!(socket.receive().await, ToRelay::Leave);
}

#[tokio::test]
async fn a_leave_of_the_session_that_is_not_answered_is_sent_again() {
    let (relay, mut handle, _dead) = entered(2, short_flush()).await;
    leave(&handle, 1);
    closed(&mut handle, CloseReason::Left).await;
    let mut socket = relay.resume(2).await;
    assert_eq!(socket.receive().await, ToRelay::Leave);
}

#[tokio::test]
async fn a_leave_that_is_not_answered_after_resuming_is_sent_once_more() {
    let (relay, handle, socket) = entered(2, short_flush()).await;
    drop(socket);
    link_is(&handle, LinkStatus::Reconnecting).await;
    drop(handle);
    let mut unanswered = relay.resume(2).await;
    assert_eq!(unanswered.receive().await, ToRelay::Leave);
    let mut socket = relay.accept().await;
    socket.expect_resume(2).await;
    // The first `Leave` had arrived after all.
    socket.send(&FromRelay::Closed { reason: CloseReason::ResumeRefused }).await;
    no_more_connections(&relay).await;
}

/// The relay gave the connection up for its own reason: the `Leave` did not reach it.
#[tokio::test]
async fn a_close_for_another_reason_is_not_the_answer_to_a_leave() {
    let (relay, handle, mut socket) = entered(2, timing()).await;
    drop(handle);
    socket.receive_until(|m| *m == ToRelay::Leave).await;
    let idle = CloseFrame { code: 4009.into(), reason: "".into() };
    socket.socket.close(Some(idle)).await.unwrap();
    while socket.try_receive().await.is_some() {}
    let mut socket = relay.resume(2).await;
    assert_eq!(socket.receive().await, ToRelay::Leave);
}

#[tokio::test]
async fn a_room_the_relay_closed_is_not_resumed_to_leave_it() {
    let (relay, mut handle, _socket_stays_open) = {
        let (relay, handle, mut socket) = entered(2, short_flush()).await;
        socket.send(&FromRelay::Closed { reason: CloseReason::HostLeft }).await;
        (relay, handle, socket)
    };
    closed(&mut handle, CloseReason::HostLeft).await;
    ended(&handle, EndReason::Closed(CloseReason::HostLeft)).await;
    no_more_connections(&relay).await;
}

#[tokio::test]
async fn a_welcome_that_is_not_for_the_seat_resumed_is_a_failed_attempt() {
    let (relay, handle, socket) = entered(2, timing()).await;
    drop(socket);
    for wrong in [welcome(2, false), welcome(1, true)] {
        let mut socket = relay.accept().await;
        socket.expect_resume(2).await;
        socket.send(&FromRelay::Welcome(wrong)).await;
        while socket.try_receive().await.is_some() {}
        assert_eq!(handle.status().link, LinkStatus::Reconnecting);
    }
    let _socket = relay.resume(2).await;
    link_is(&handle, LinkStatus::Connected).await;
}

/// Answers the `ping`s of the task for as long as it lives.
fn answering(socket: FakeSocket) -> JoinHandle<()> {
    let (mut sink, mut stream) = socket.socket.split();
    tokio::spawn(async move {
        while let Some(Ok(message)) = stream.next().await {
            if matches!(&message, Message::Text(text) if text == "ping")
                && sink.send(Message::Text("pong".into())).await.is_err()
            {
                break;
            }
        }
    })
}

fn stall_timing() -> Timing {
    Timing {
        ping: Duration::from_millis(500),
        idle: Duration::from_secs(2),
        stall: Duration::from_millis(500),
        ..timing()
    }
}

/// The single thread of the test is the task's: sleeping on it stops the task, as a suspended
/// computer would.
#[tokio::test]
async fn a_task_that_stood_still_asks_before_it_gives_up() {
    let (_relay, handle, socket) = entered(2, stall_timing()).await;
    let relay_side = answering(socket);
    sleep(Duration::from_millis(700)).await;
    std::thread::sleep(Duration::from_secs(3));
    sleep(Duration::from_millis(500)).await;
    assert_eq!(handle.status().link, LinkStatus::Connected);
    relay_side.abort();
}

#[tokio::test]
async fn stalls_again_and_again_do_not_keep_a_dead_connection() {
    let (_relay, handle, _dead) = entered(2, stall_timing()).await;
    for _ in 0..4 {
        std::thread::sleep(Duration::from_secs(3));
        sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(handle.status().link, LinkStatus::Reconnecting);
}

/// A `ping` between the fragments of a message is not the end of it.
#[tokio::test]
async fn control_frames_do_not_renew_the_time_of_a_message() {
    let timing = Timing {
        ping: Duration::from_millis(100),
        idle: Duration::from_secs(2),
        frame_receive: Duration::from_secs(3),
        ..timing()
    };
    let (relay, _handle, mut socket) = entered(2, timing).await;
    let raw = socket.socket.get_mut();
    // The first fragment of a text message that is never finished.
    raw.write_all(&[0x01, 1, b'{']).await.unwrap();
    let pings = async {
        loop {
            sleep(Duration::from_millis(300)).await;
            if raw.write_all(&[0x89, 0]).await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::select! {
        () = pings => {}
        _ = relay.resume(2) => {}
    }
}

#[tokio::test]
async fn an_oversized_answer_for_a_room_is_not_read() {
    let relay = FakeRelay::new().await;
    let options = options(&relay.url, RoomTarget::Create { capacity: 2 });
    let handle = ArenaHandle::spawn_timed(GENERATION, options, ids(), timing());
    let body =
        format!(r#"{{"room_id":"ABCDEFGH","host_ticket":"t","pad":"{}"}}"#, "x".repeat(20 * 1024));
    relay.http("200 OK", &body).await;
    ended(&handle, EndReason::Entry(EntryError::BadResponse)).await;
}

/// Whichever of the two addresses of `localhost` the relay listens on.
#[tokio::test]
async fn localhost_is_reached_without_delay() {
    for address in ["127.0.0.1:0", "[::1]:0"] {
        // A computer without IPv6 has only the first.
        let Ok(listener) = TcpListener::bind(address).await else { continue };
        let port = listener.local_addr().unwrap().port();
        let url = RelayUrl::parse(&format!("http://localhost:{port}")).unwrap();
        let relay = FakeRelay::on(listener, url.clone());
        let started = Instant::now();
        let _handle = ArenaHandle::spawn_timed(GENERATION, options(&url, join()), ids(), timing());
        let _socket = relay.accept().await;
        // A refused connection takes about 2 seconds on Windows.
        assert!(started.elapsed() < Duration::from_millis(1500), "{address}");
    }
}

#[tokio::test]
async fn a_full_event_queue_still_takes_the_close_and_the_answer_to_leave() {
    let (_relay, mut handle, mut socket) = entered(2, timing()).await;
    for request_id in 0..256 {
        handle
            .command(ArenaCommand::Action {
                request_id,
                expected_revision: 1000,
                action: Action::NextRound,
            })
            .unwrap();
    }
    sleep(Duration::from_millis(200)).await;
    leave(&handle, 999);
    socket.expect_leave().await;
    ended(&handle, EndReason::Closed(CloseReason::Left)).await;
    let events: Vec<_> = std::iter::from_fn(|| handle.try_event()).map(|e| e.event).collect();
    assert_eq!(events.len(), 258);
    assert_eq!(events[256], ArenaEvent::Closed { reason: CloseReason::Left });
    assert!(matches!(events[257], ArenaEvent::ActionResult { request_id: 999, ok: true, .. }));
}

#[tokio::test]
async fn a_task_that_is_still_giving_the_seat_back_shows_that_it_is_alive() {
    let timing = Timing { beat: Duration::from_millis(50), ..timing() };
    let (relay, mut handle, socket) = entered(2, timing).await;
    drop((relay, socket));
    until("the snapshot", || handle.snapshot().unwrap().reconnecting).await;
    leave(&handle, 1);
    closed(&mut handle, CloseReason::Left).await;
    sleep(Duration::from_secs(2)).await;
    assert!(handle.is_running());
    assert!(handle.stalled_for() < Duration::from_millis(1500), "{:?}", handle.stalled_for());
}
