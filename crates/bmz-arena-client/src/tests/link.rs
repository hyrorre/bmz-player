//! The connection: deadlines, `ping`, frames that cannot be read, losing it and resuming.

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand};
use bmz_arena_proto::{CloseReason, FromRelay, PeerMessage, RoomId, Scene, ToRelay};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

use super::fake::*;
use crate::connection::{self, Connection, Wire};
use crate::handle::{ArenaHandle, EndReason, LinkStatus};
use crate::timing::Timing;

fn status(scene: Scene) -> ArenaCommand {
    ArenaCommand::Status(bmz_arena::PlayerStatus {
        scene,
        can_start: true,
        reason: None,
        extras: Default::default(),
    })
}

fn is_status(message: &ToRelay) -> bool {
    matches!(message, ToRelay::Send { body: PeerMessage::Status { .. }, .. })
}

#[test]
fn the_times_and_limits_of_the_player() {
    let t = Timing::default();
    let s = Duration::from_secs;
    assert_eq!(
        (t.connect, t.http, t.join_wait, t.ping, t.idle, t.give_up, t.leave_flush),
        (s(5), s(5), s(10), s(2), s(4), s(35), s(2))
    );
    assert_eq!(t.frame_receive, s(22));
    assert_eq!(t.stall, Duration::from_millis(500));
    assert_eq!(t.backoff, [Duration::from_millis(500), s(1), s(2)]);
    assert!(t.tick_interval >= Duration::from_secs(1) / 30);
    assert!(t.beat < s(5));
    assert_eq!(
        (t.command_queue, t.progress_queue, t.display_queue, t.write_frames, t.write_bytes),
        (256, 256, 4096, 512, 4 * 1024 * 1024)
    );
}

#[tokio::test]
async fn a_deadline_of_the_session_is_met_without_any_input() {
    let mut timing = timing();
    timing.session.heartbeat = Duration::from_secs(1);
    let started = Instant::now();
    let (_relay, _handle, mut socket) = entered(1, timing).await;
    socket
        .receive_until(|m| matches!(m, ToRelay::Send { body: PeerMessage::Beat { .. }, .. }))
        .await;
    not_before(started, Duration::from_secs(1));
}

#[tokio::test]
async fn a_session_that_asks_to_disconnect_is_resumed() {
    let mut timing = timing();
    timing.session.resync = Duration::from_millis(200);
    let (relay, handle, mut socket) = entered(2, timing).await;
    handle.command(ArenaCommand::Sync).unwrap();
    socket
        .receive_until(|m| matches!(m, ToRelay::Send { body: PeerMessage::Sync { .. }, .. }))
        .await;
    // Not answered: the session gives the connection up.
    assert!(socket.try_receive().await.is_none());
    let _socket = relay.resume(2).await;
    link_is(&handle, LinkStatus::Connected).await;
}

#[tokio::test]
async fn a_lost_connection_is_resumed_after_half_a_second() {
    let timing = Timing { backoff: Timing::default().backoff, ..timing() };
    let (relay, handle, socket) = entered(2, timing).await;
    let lost = Instant::now();
    drop(socket);
    link_is(&handle, LinkStatus::Reconnecting).await;
    until("the snapshot", || handle.snapshot().unwrap().reconnecting).await;
    let mut socket = relay.accept().await;
    not_before(lost, Duration::from_millis(500));
    socket.expect_resume(2).await;
    // Commands are taken meanwhile and do not wait for the connection.
    handle.command(status(Scene::Select)).unwrap();
    socket.send(&FromRelay::Welcome(welcome(2, true))).await;
    link_is(&handle, LinkStatus::Connected).await;
    until("the snapshot", || !handle.snapshot().unwrap().reconnecting).await;
    socket.receive_until(is_status).await;
}

#[tokio::test]
async fn attempts_that_fail_are_tried_again() {
    let (relay, handle, socket) = entered(2, timing()).await;
    drop(socket);
    // A connection that ends without an answer, twice.
    for _ in 0..2 {
        let mut socket = relay.accept().await;
        socket.expect_resume(2).await;
    }
    let _socket = relay.resume(2).await;
    link_is(&handle, LinkStatus::Connected).await;
}

/// Two `Resume`s on their way at once could arrive in the other order, and the relay would close
/// the connection that was already resumed.
#[tokio::test]
async fn one_attempt_to_resume_ends_before_the_next_starts() {
    let join_wait = Duration::from_millis(600);
    let (relay, handle, socket) = entered(2, Timing { join_wait, ..timing() }).await;
    drop(socket);
    let mut first = relay.accept().await;
    first.expect_resume(2).await;
    let early = timeout(Duration::from_millis(400), relay.accept()).await;
    assert!(early.is_err(), "a second attempt while the first waits for its answer");
    let mut second = relay.resume(2).await;
    assert!(first.try_receive().await.is_none(), "the first attempt is still open");
    link_is(&handle, LinkStatus::Connected).await;
    // The answer the first attempt waited for comes too late to count.
    let late = serde_json::to_string(&FromRelay::Closed { reason: CloseReason::ResumeRefused });
    let _ = first.socket.send(Message::Text(late.unwrap())).await;
    handle.command(status(Scene::Select)).unwrap();
    second.receive_until(is_status).await;
    assert_eq!(handle.status().link, LinkStatus::Connected);
}

#[tokio::test]
async fn what_becomes_of_the_old_connection_does_not_reach_the_new_one() {
    let (relay, handle, mut old) = entered(2, timing()).await;
    // Given up by the task: the relay's side of it stays open.
    old.socket.send(Message::Binary(vec![0])).await.unwrap();
    let mut new = relay.resume(2).await;
    link_is(&handle, LinkStatus::Connected).await;
    let closed = serde_json::to_string(&FromRelay::Closed { reason: CloseReason::Kicked });
    let _ = old.socket.send(Message::Text(closed.unwrap())).await;
    let _ = old.socket.close(None).await;
    drop(old);
    let again = timeout(Duration::from_millis(300), relay.accept()).await;
    assert!(again.is_err(), "the task reconnected");
    handle.command(status(Scene::Select)).unwrap();
    new.receive_until(is_status).await;
    assert_eq!(handle.status().link, LinkStatus::Connected);
}

/// The window thread loads a chart or a skin and does not look at the handle meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_blocked_thread_of_the_handle_does_not_stop_the_pings() {
    let timing =
        Timing { ping: Duration::from_millis(50), idle: Duration::from_millis(400), ..timing() };
    let (_relay, handle, mut socket) = entered(2, timing).await;
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    let relay = tokio::spawn(async move {
        let mut pings = 0;
        loop {
            tokio::select! {
                _ = &mut stopped => return pings,
                message = socket.socket.next() => match message {
                    Some(Ok(Message::Text(text))) if text == "ping" => {
                        pings += 1;
                        socket.send_text("pong").await;
                    }
                    Some(Ok(_)) => {}
                    _ => return pings,
                },
            }
        }
    });
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(handle.status().link, LinkStatus::Connected);
    stop.send(()).expect("the connection ended");
    let pings = relay.await.unwrap();
    assert!(pings >= 5, "{pings}");
}

#[tokio::test]
async fn a_refused_resume_closes() {
    let (relay, mut handle, socket) = entered(2, timing()).await;
    drop(socket);
    let mut socket = relay.accept().await;
    socket.expect_resume(2).await;
    socket.send(&FromRelay::Closed { reason: CloseReason::ResumeRefused }).await;
    closed(&mut handle, CloseReason::ResumeRefused).await;
    ended(&handle, EndReason::Closed(CloseReason::ResumeRefused)).await;
}

#[tokio::test]
async fn resuming_is_given_up() {
    let give_up = Duration::from_millis(600);
    let (relay, mut handle, socket) = entered(2, Timing { give_up, ..timing() }).await;
    let lost = Instant::now();
    drop(relay);
    drop(socket);
    closed(&mut handle, CloseReason::RelayError).await;
    not_before(lost, give_up);
    ended(&handle, EndReason::Closed(CloseReason::RelayError)).await;
}

#[tokio::test]
async fn a_handle_dropped_while_disconnected_resumes_to_leave() {
    let (relay, handle, socket) = entered(2, timing()).await;
    drop(socket);
    link_is(&handle, LinkStatus::Reconnecting).await;
    drop(handle);
    let mut socket = relay.resume(2).await;
    assert_eq!(socket.receive().await, ToRelay::Leave);
}

#[tokio::test]
async fn leaving_while_disconnected_resumes_to_leave() {
    let (relay, mut handle, socket) = entered(2, timing()).await;
    drop(socket);
    until("the snapshot", || handle.snapshot().unwrap().reconnecting).await;
    let expected_revision = handle.snapshot().unwrap().revision;
    handle
        .command(ArenaCommand::Action { request_id: 1, expected_revision, action: Action::Leave })
        .unwrap();
    closed(&mut handle, CloseReason::Left).await;
    let mut socket = relay.resume(2).await;
    assert_eq!(socket.receive().await, ToRelay::Leave);
}

#[tokio::test]
async fn pings_are_answered_and_keep_the_connection() {
    let timing =
        Timing { ping: Duration::from_millis(100), idle: Duration::from_secs(1), ..timing() };
    let (_relay, handle, mut socket) = entered(2, timing).await;
    let started = Instant::now();
    let mut pings = 0;
    while started.elapsed() < Duration::from_millis(2500) {
        let message = within("a ping", socket.socket.next()).await;
        if let Message::Text(text) = message.unwrap().unwrap()
            && text == "ping"
        {
            pings += 1;
            socket.send_text("pong").await;
        }
    }
    assert!(pings >= 3, "{pings}");
    assert_eq!(handle.status().link, LinkStatus::Connected);
}

#[tokio::test]
async fn a_silent_connection_is_given_up() {
    let idle = Duration::from_millis(300);
    let timing = Timing { ping: Duration::from_millis(50), idle, ..timing() };
    let (relay, handle, mut socket) = entered(2, timing).await;
    let started = Instant::now();
    while socket.try_receive().await.is_some() {}
    assert!(socket.pings >= 1);
    not_before(started, idle - Duration::from_millis(50));
    let _socket = relay.resume(2).await;
    until("the resumed link", || handle.status().link == LinkStatus::Connected).await;
}

#[tokio::test]
async fn busy_queues_do_not_starve_the_pings() {
    let timing = Timing { ping: Duration::from_millis(50), ..timing() };
    let (_relay, handle, socket) = entered(2, timing).await;
    let FakeSocket { socket, .. } = socket;
    let (mut sink, mut stream) = socket.split();
    let started = Instant::now();
    let flood = async {
        while started.elapsed() < Duration::from_secs(1) {
            for _ in 0..20 {
                let _ = handle.command(ArenaCommand::Sync);
                let unknown = r#"{"type":"something_new"}"#.to_string();
                sink.feed(Message::Text(unknown)).await.unwrap();
            }
            sink.flush().await.unwrap();
            tokio::task::yield_now().await;
        }
    };
    let count = async {
        let mut pings = 0;
        while started.elapsed() < Duration::from_secs(1) {
            let message = within("a message", stream.next()).await.unwrap().unwrap();
            if matches!(message, Message::Text(text) if text == "ping") {
                pings += 1;
            }
        }
        pings
    };
    let ((), pings) = tokio::join!(flood, count);
    assert!(pings >= 3, "{pings}");
}

#[tokio::test]
async fn a_message_with_an_unreadable_body_is_dropped_alone() {
    let (_relay, handle, mut socket) = entered(2, timing()).await;
    for body in [
        r#"{"type":"beat"}"#,
        r#"{"type":"state","phase":5}"#,
        r#"{"type":"status","scene":"\ud800"}"#,
        "7",
    ] {
        socket.send_text(format!(r#"{{"type":"msg","from":1,"conn":1,"body":{body}}}"#)).await;
    }
    // Still the same connection: a `Beat` that is ahead is answered with a `Sync`.
    socket.host_says(PeerMessage::Beat { host_seq: 5 }).await;
    socket
        .receive_until(|m| matches!(m, ToRelay::Send { body: PeerMessage::Sync { .. }, .. }))
        .await;
    assert_eq!(handle.status().link, LinkStatus::Connected);
}

#[tokio::test]
async fn a_frame_with_an_unreadable_envelope_gives_the_connection_up() {
    for frame in ["{oops", r#"{"type":"msg","from":"1","conn":1,"body":{}}"#, r#"{"type":"up"}"#] {
        let (relay, handle, mut socket) = entered(2, timing()).await;
        socket.send_text(frame).await;
        while socket.try_receive().await.is_some() {}
        let _socket = relay.resume(2).await;
        link_is(&handle, LinkStatus::Connected).await;
    }
}

#[tokio::test]
async fn a_binary_frame_gives_the_connection_up() {
    let (relay, handle, mut socket) = entered(2, timing()).await;
    socket.socket.send(Message::Binary(vec![1])).await.unwrap();
    while socket.try_receive().await.is_some() {}
    let _socket = relay.resume(2).await;
    link_is(&handle, LinkStatus::Connected).await;
}

#[tokio::test]
async fn a_full_write_queue_gives_the_connection_up_and_it_comes_back() {
    let timing = Timing { write_frames: 4, ..timing() };
    let (relay, handle, mut socket) = entered(2, timing).await;
    socket
        .receive_until(|m| matches!(m, ToRelay::Send { body: PeerMessage::Hello { .. }, .. }))
        .await;
    // Queued at once: on this single thread the writer does not run between them.
    for i in 0..50 {
        let scene = if i % 2 == 0 { Scene::Play } else { Scene::Select };
        handle.command(status(scene)).unwrap();
    }
    let mut received = 0;
    while socket.try_receive().await.is_some() {
        received += 1;
    }
    assert!(received < 50, "{received}");
    let mut socket = relay.resume(2).await;
    link_is(&handle, LinkStatus::Connected).await;
    handle.command(status(Scene::Play)).unwrap();
    socket.receive_until(is_status).await;
}

/// The relay does not read while a large frame is written to it.
#[tokio::test]
async fn frames_arrive_while_a_large_one_is_being_written() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = async {
        let (tcp, _) = listener.accept().await.unwrap();
        accept_async(tcp).await.unwrap()
    };
    let (client, mut server) =
        tokio::join!(connection::open(&url, Duration::from_secs(20)), server);
    let limit = 24 * 1024 * 1024;
    let mut connection = Connection::new(client.unwrap(), 8, limit);
    let large = "x".repeat(12 * 1024 * 1024);
    assert!(connection.send(large.clone()));
    // Over the limit of bytes while the first is not written.
    assert!(!connection.send("y".repeat(13 * 1024 * 1024)));
    server.send(Message::Text("pong".into())).await.unwrap();
    match within("the frame", connection.next()).await {
        Wire::Message(Ok(Message::Text(text))) => assert_eq!(text, "pong"),
        _ => panic!("no frame"),
    }
    // The large frame is still on its way.
    assert!(!connection.send("y".repeat(13 * 1024 * 1024)));
    let read = async { server.next().await.unwrap().unwrap() };
    let pump = async {
        loop {
            sleep(Duration::from_millis(5)).await;
            let _ = timeout(Duration::from_millis(5), connection.next()).await;
        }
    };
    tokio::select! {
        message = within("the large frame", read) => assert_eq!(message.len(), large.len()),
        () = pump => {}
    }
}

#[tokio::test]
async fn the_room_id_of_a_join_is_trimmed() {
    let relay = FakeRelay::new().await;
    let room = crate::handle::RoomTarget::Join { room: RoomId(format!("  {ROOM}\n")) };
    let _handle = crate::handle::ArenaHandle::spawn_timed(
        GENERATION,
        options(&relay.url, room),
        ids(),
        timing(),
    );
    let mut socket = relay.accept().await;
    assert_eq!(socket.path, "/rooms/ABCDEFGH/ws");
    assert!(matches!(socket.receive().await, ToRelay::Join { .. }));
}

/// Whole messages that keep arriving keep the connection, though together they take longer than
/// one frame may: the limit is on the message that is not whole yet.
#[tokio::test]
async fn whole_messages_keep_the_connection_past_the_time_of_one_frame() {
    let timing = Timing { frame_receive: Duration::from_secs(1), ..timing() };
    let (_relay, handle, mut socket) = entered(2, timing).await;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(3) {
        // A whole text message; the errors come only once the task has given the socket up.
        let _ = socket.socket.send(Message::Text("pong".into())).await;
        sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(handle.status().link, LinkStatus::Connected);
    socket.host_says(PeerMessage::Beat { host_seq: 5 }).await;
    socket
        .receive_until(|m| matches!(m, ToRelay::Send { body: PeerMessage::Sync { .. }, .. }))
        .await;
}

/// A session deadline is met when it falls due, also when nothing else wakes the task: the other
/// wake-ups are a minute apart here.
#[tokio::test]
async fn a_session_deadline_is_met_when_it_falls_due_not_at_the_next_wake_up() {
    let mut timing = Timing { beat: Duration::from_secs(60), ..timing() };
    timing.session.heartbeat = Duration::from_secs(1);
    let started = Instant::now();
    let (_relay, _handle, mut socket) = entered(1, timing).await;
    socket
        .receive_until(|m| matches!(m, ToRelay::Send { body: PeerMessage::Beat { .. }, .. }))
        .await;
    not_before(started, Duration::from_secs(1));
}

async fn next_ping(socket: &mut FakeSocket) {
    within("a ping", async {
        loop {
            match socket.try_receive_raw().await {
                Some(text) if text == "ping" => return,
                Some(_) => {}
                None => panic!("the connection ended"),
            }
        }
    })
    .await;
}

/// The interval of the connection that was lost is not carried over: the first `ping` after a
/// resume is due a whole interval after it.
#[tokio::test]
async fn the_first_ping_after_a_resume_is_due_a_whole_interval_later() {
    let ping = Duration::from_secs(1);
    let timing = Timing { ping, backoff: Timing::default().backoff, ..timing() };
    let (relay, handle, socket) = entered(2, timing).await;
    drop(socket);
    link_is(&handle, LinkStatus::Reconnecting).await;
    let mut socket = relay.accept().await;
    socket.expect_resume(2).await;
    let resumed = Instant::now();
    socket.send(&FromRelay::Welcome(welcome(2, true))).await;
    link_is(&handle, LinkStatus::Connected).await;
    next_ping(&mut socket).await;
    not_before(resumed, ping);
}

/// The other threads look as soon as the status says `Connected` again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resumed_link_is_not_shown_before_its_snapshot() {
    let (relay, handle, mut socket) = entered(2, timing()).await;
    for round in 0..50 {
        drop(socket);
        link_is(&handle, LinkStatus::Reconnecting).await;
        socket = relay.accept().await;
        socket.expect_resume(2).await;
        socket.send(&FromRelay::Welcome(welcome(2, true))).await;
        // No wait between the two looks.
        let since = Instant::now();
        while handle.status().link != LinkStatus::Connected {
            assert!(since.elapsed() < Duration::from_secs(20), "round {round}: not resumed");
            std::hint::spin_loop();
        }
        assert!(!handle.snapshot().unwrap().reconnecting, "round {round}");
    }
}

/// The first `Hello` does not fit the write queue: the entry starts out reconnecting.
#[tokio::test]
async fn a_connection_lost_by_the_first_poll_is_shown_as_reconnecting() {
    let relay = FakeRelay::new().await;
    let timing = Timing { write_bytes: 10, ..timing() };
    let options = options(&relay.url, join());
    let handle = ArenaHandle::spawn_timed(GENERATION, options, ids(), timing);
    let _socket = relay.enter(1).await;
    until("the room", || handle.status().room_id.is_some()).await;
    assert_eq!(handle.status().link, LinkStatus::Reconnecting);
    assert!(handle.snapshot().unwrap().reconnecting);
}

/// Spins, without a wait, until the status says `Reconnecting`.
fn spin_until_reconnecting(handle: &ArenaHandle, round: usize) {
    let since = Instant::now();
    while handle.status().link != LinkStatus::Reconnecting {
        assert!(since.elapsed() < Duration::from_secs(20), "round {round}: not lost");
        std::hint::spin_loop();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_link_is_not_shown_before_its_snapshot() {
    let (relay, handle, mut socket) = entered(2, timing()).await;
    for round in 0..50 {
        drop(socket);
        spin_until_reconnecting(&handle, round);
        assert!(handle.snapshot().unwrap().reconnecting, "round {round}");
        socket = relay.resume(2).await;
        link_is(&handle, LinkStatus::Connected).await;
    }
}

/// As [`a_connection_lost_by_the_first_poll_is_shown_as_reconnecting`], looking at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_lost_by_the_first_poll_is_shown_with_its_room_and_snapshot() {
    for round in 0..50 {
        let relay = FakeRelay::new().await;
        let timing = Timing { write_bytes: 10, ..timing() };
        let options = options(&relay.url, join());
        let handle = ArenaHandle::spawn_timed(GENERATION, options, ids(), timing);
        let _socket = relay.enter(1).await;
        spin_until_reconnecting(&handle, round);
        assert!(handle.status().room_id.is_some(), "round {round}");
        assert!(handle.snapshot().unwrap().reconnecting, "round {round}");
    }
}
