//! A relay of which the test plays every step, and helpers to wait for the handle.

use std::time::Duration;

use bmz_arena::{ArenaCommand, ArenaEvent, IdSource};
use bmz_arena_proto::{
    AttemptBody, AttemptId, CloseReason, Conn, FromRelay, MembershipId, PeerMessage, Recipient,
    RoomId, RoomRules, RoomSettings, Seat, SeatInfo, ToRelay, Welcome,
};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::{WebSocketStream, accept_hdr_async};

use crate::endpoint::RelayUrl;
use crate::handle::{ArenaHandle, ArenaOptions, EndReason, LinkStatus, RoomTarget};
use crate::timing::Timing;

/// Only reached when something is wrong.
const LIMIT: Duration = Duration::from_secs(20);
pub const ROOM: &str = "ABCDEFGH";
pub const TOKEN: &str = "resume-token";
pub const GENERATION: u64 = 7;
const SHORT_BACKOFF: &[Duration] = &[Duration::from_millis(50)];

pub async fn within<T>(what: &str, future: impl Future<Output = T>) -> T {
    timeout(LIMIT, future).await.unwrap_or_else(|_| panic!("timed out: {what}"))
}

/// Long times, so that nothing happens that a test did not ask for.
pub fn timing() -> Timing {
    let long = Duration::from_secs(60);
    let mut timing = Timing {
        http: LIMIT,
        connect: LIMIT,
        join_wait: LIMIT,
        ping: long,
        idle: long,
        backoff: SHORT_BACKOFF,
        ..Timing::default()
    };
    // The host's `Beat` and the answers of requests stay out of the way too.
    timing.session.heartbeat = long;
    timing.session.action = long;
    timing.session.resync = long;
    timing
}

pub fn ids() -> IdSource {
    let mut next = 0;
    Box::new(move || {
        next += 1;
        next
    })
}

pub fn options(relay: &RelayUrl, room: RoomTarget) -> ArenaOptions {
    ArenaOptions {
        relay: relay.clone(),
        room,
        name: "tester".into(),
        version: "test".into(),
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
    }
}

pub fn join() -> RoomTarget {
    RoomTarget::Join { room: RoomId(ROOM.into()) }
}

/// The `Welcome` of `seat` in a room of two hosted by seat 1, the other seat taken.
pub fn welcome(seat: Seat, resumed: bool) -> Welcome {
    let other = 3 - seat;
    Welcome {
        seat,
        conn: Conn(if resumed { 10 } else { u64::from(seat) }),
        membership_id: MembershipId(u64::from(seat)),
        token: TOKEN.into(),
        host: 1,
        capacity: 2,
        resumed,
        seats: vec![SeatInfo {
            seat: other,
            name: "other".into(),
            conn: Conn(u64::from(other)),
            membership_id: MembershipId(u64::from(other)),
            down_ms: None,
            lapsed_conn: None,
        }],
    }
}

pub struct FakeRelay {
    listener: TcpListener,
    pub url: RelayUrl,
}

impl FakeRelay {
    pub async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = RelayUrl::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        Self { listener, url }
    }

    pub fn on(listener: TcpListener, url: RelayUrl) -> Self {
        Self { listener, url }
    }

    /// Answers one `POST /rooms` and returns the request.
    pub async fn http(&self, status: &str, body: &str) -> String {
        within("a request for a room", async {
            let (mut tcp, _) = self.listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.ends_with(b"}") {
                let n = tcp.read(&mut buffer).await.unwrap();
                assert!(n > 0, "the request ended early");
                request.extend_from_slice(&buffer[..n]);
            }
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            tcp.write_all(response.as_bytes()).await.unwrap();
            String::from_utf8(request).unwrap()
        })
        .await
    }

    /// Takes the next WebSocket connection.
    pub async fn accept(&self) -> FakeSocket {
        within("a connection", async {
            let (tcp, _) = self.listener.accept().await.unwrap();
            let mut path = String::new();
            #[allow(clippy::result_large_err)]
            let callback = |request: &Request, response: Response| {
                path = request.uri().path().to_string();
                Ok(response)
            };
            let socket = accept_hdr_async(tcp, callback).await.unwrap();
            FakeSocket { socket, path, pings: 0 }
        })
        .await
    }

    /// Accepts the entry of a handle as `seat`.
    pub async fn enter(&self, seat: Seat) -> FakeSocket {
        let mut socket = self.accept().await;
        assert!(matches!(socket.receive().await, ToRelay::Join { .. }));
        socket.send(&FromRelay::Welcome(welcome(seat, false))).await;
        socket
    }

    /// Accepts a `Resume` of `seat`.
    pub async fn resume(&self, seat: Seat) -> FakeSocket {
        let mut socket = self.accept().await;
        socket.expect_resume(seat).await;
        socket.send(&FromRelay::Welcome(welcome(seat, true))).await;
        socket
    }
}

pub struct FakeSocket {
    pub socket: WebSocketStream<TcpStream>,
    pub path: String,
    /// `ping`s received so far.
    pub pings: u32,
}

impl FakeSocket {
    /// The next message that is not a `ping`; `None` when the connection ended.
    pub async fn try_receive(&mut self) -> Option<ToRelay> {
        within("a message of the task", async {
            loop {
                match self.socket.next().await {
                    Some(Ok(Message::Text(text))) if text == "ping" => self.pings += 1,
                    Some(Ok(Message::Text(text))) => {
                        return Some(serde_json::from_str(&text).unwrap());
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
                    Some(Ok(_)) => {}
                }
            }
        })
        .await
    }

    /// The next text frame as it is; `None` when the connection ended.
    pub async fn try_receive_raw(&mut self) -> Option<String> {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Text(text))) => return Some(text),
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
                Some(Ok(_)) => {}
            }
        }
    }

    pub async fn receive(&mut self) -> ToRelay {
        self.try_receive().await.expect("the connection ended")
    }

    /// Reads until the message `find` wants.
    pub async fn receive_until(&mut self, find: impl Fn(&ToRelay) -> bool) -> ToRelay {
        loop {
            let message = self.receive().await;
            if find(&message) {
                return message;
            }
        }
    }

    pub async fn expect_resume(&mut self, seat: Seat) {
        let expected =
            ToRelay::Resume { room: RoomId(ROOM.into()), seat, token: TOKEN.to_string() };
        assert_eq!(self.receive().await, expected);
    }

    /// The seat is given back: a `Leave` arrives.
    pub async fn expect_leave(&mut self) {
        self.receive_until(|m| *m == ToRelay::Leave).await;
        // Closes, as the relay does.
        let _ = self.socket.close(None).await;
        while self.try_receive().await.is_some() {}
    }

    pub async fn send(&mut self, message: &FromRelay) {
        self.send_text(serde_json::to_string(message).unwrap()).await;
    }

    pub async fn send_text(&mut self, text: impl Into<String>) {
        self.socket.send(Message::Text(text.into())).await.unwrap();
    }

    /// A message of the host (seat 1, conn 1).
    pub async fn host_says(&mut self, body: PeerMessage) {
        self.send(&FromRelay::Msg { from: 1, conn: Conn(1), body }).await;
    }

    /// Waits for the guest's report to the host for this attempt.
    pub async fn expect_report(&mut self, attempt_id: AttemptId, body: AttemptBody) {
        let body = PeerMessage::Attempt { attempt_id, body };
        let report = ToRelay::Send { to: Recipient::Seat(1), body };
        self.receive_until(|message| message == &report).await;
    }
}

/// Takes the guest from the host's `Prepare` through the player's `StartResult`.
pub async fn prepare_and_load(
    handle: &mut ArenaHandle,
    socket: &mut FakeSocket,
    attempt_id: AttemptId,
) {
    let attempt = |body| PeerMessage::Attempt { attempt_id, body };
    socket
        .host_says(attempt(AttemptBody::Prepare {
            sha256: "a".repeat(64),
            rules_revision: 0,
            players: vec![1, 2],
            seed: 1,
            bms_random_seed: 1,
        }))
        .await;
    while !matches!(
        next_event(handle).await,
        ArenaEvent::PrepareStart { attempt_id: id, .. } if id == attempt_id
    ) {}
    handle.command(ArenaCommand::PrepareResult { attempt_id, ok: true, error: None }).unwrap();
    // Queuing a command does not mean the task has processed it. Wait as the host would.
    socket.expect_report(attempt_id, AttemptBody::Prepared).await;
    socket.host_says(attempt(AttemptBody::Load)).await;
    let start_id = loop {
        if let ArenaEvent::StartChart { attempt_id: id, start_id, .. } = next_event(handle).await
            && id == attempt_id
        {
            break start_id;
        }
    };
    handle
        .command(ArenaCommand::StartResult { attempt_id, start_id, ok: true, error: None })
        .unwrap();
}

pub async fn until(what: &str, mut condition: impl FnMut() -> bool) {
    within(what, async {
        while !condition() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

pub async fn link_is(handle: &ArenaHandle, link: LinkStatus) {
    until("the status of the link", || handle.status().link == link).await;
}

pub async fn ended(handle: &ArenaHandle, reason: EndReason) {
    link_is(handle, LinkStatus::Ended(reason)).await;
    until("the end of the task", || !handle.is_running()).await;
}

pub async fn next_event(handle: &mut ArenaHandle) -> ArenaEvent {
    within("an event", async {
        loop {
            if let Some(event) = handle.try_event() {
                assert_eq!(event.link_generation, GENERATION);
                return event.event;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
}

pub async fn closed(handle: &mut ArenaHandle, reason: CloseReason) {
    let expected = ArenaEvent::Closed { reason };
    while next_event(handle).await != expected {}
}

/// A handle that entered the fake relay as `seat`.
pub async fn entered(seat: Seat, timing: Timing) -> (FakeRelay, ArenaHandle, FakeSocket) {
    let relay = FakeRelay::new().await;
    let handle = ArenaHandle::spawn_timed(GENERATION, options(&relay.url, join()), ids(), timing);
    let socket = relay.enter(seat).await;
    link_is(&handle, LinkStatus::Connected).await;
    (relay, handle, socket)
}

/// Checks that something took at least `floor` (with room for the coarse timer).
pub fn not_before(since: Instant, floor: Duration) {
    let elapsed = since.elapsed();
    assert!(elapsed + Duration::from_millis(30) >= floor, "after only {elapsed:?}");
}
