//! Large frames on slow links: what is on its way keeps the connection, and what stopped does
//! not.

use std::time::Duration;

use bmz_arena::{ArenaCommand, ArenaEvent};
use bmz_arena_proto::{
    AttemptBody, AttemptId, ChartInfo, LayoutNote, PeerMessage, PlayId, PlayStart, ToRelay,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::time::{Instant, sleep, sleep_until};

use super::fake::*;
use crate::endpoint::RelayUrl;
use crate::handle::{ArenaHandle, LinkStatus};
use crate::timing::Timing;

/// A stall of the machine of a second still leaves the other half of this.
const IDLE: Duration = Duration::from_secs(2);

fn short_idle() -> Timing {
    Timing { ping: Duration::from_millis(100), idle: IDLE, ..timing() }
}

/// The head and the body of a text frame of a server, to be written to the socket in pieces.
fn large_frame(size: usize) -> Vec<u8> {
    let text = format!(r#"{{"type":"something_new","pad":"{}"}}"#, "x".repeat(size));
    let mut frame = vec![0x81, 127];
    frame.extend_from_slice(&(text.len() as u64).to_be_bytes());
    frame.extend_from_slice(text.as_bytes());
    frame
}

/// Writes `frame` to the socket under the WebSocket, `pieces` of it over `time`.
async fn trickle(socket: &mut FakeSocket, frame: &[u8], pieces: usize, time: Duration) {
    for piece in frame.chunks(frame.len().div_ceil(pieces)) {
        sleep(time / u32::try_from(pieces).unwrap()).await;
        if socket.socket.get_mut().write_all(piece).await.is_err() {
            return;
        }
    }
}

/// The connection is the same and works: a `Beat` that is ahead is answered with a `Sync`.
async fn still_there(handle: &ArenaHandle, socket: &mut FakeSocket) {
    socket.host_says(PeerMessage::Beat { host_seq: 5 }).await;
    socket
        .receive_until(|m| matches!(m, ToRelay::Send { body: PeerMessage::Sync { .. }, .. }))
        .await;
    assert_eq!(handle.status().link, LinkStatus::Connected);
}

#[tokio::test]
async fn a_large_frame_that_arrives_slowly_keeps_the_connection() {
    let (_relay, handle, mut socket) = entered(2, short_idle()).await;
    let started = Instant::now();
    trickle(&mut socket, &large_frame(256 * 1024), 30, 3 * IDLE).await;
    not_before(started, 3 * IDLE);
    still_there(&handle, &mut socket).await;
}

#[tokio::test]
async fn a_large_frame_that_stops_arriving_gives_the_connection_up() {
    let (relay, handle, mut socket) = entered(2, short_idle()).await;
    let frame = large_frame(256 * 1024);
    socket.socket.get_mut().write_all(&frame[..frame.len() / 2]).await.unwrap();
    let stopped = Instant::now();
    let _socket = relay.resume(2).await;
    not_before(stopped, IDLE);
    link_is(&handle, LinkStatus::Connected).await;
}

#[tokio::test]
async fn a_frame_that_only_trickles_is_not_waited_for_forever() {
    let timing = Timing { frame_receive: Duration::from_secs(4), ..short_idle() };
    let (relay, handle, mut socket) = entered(2, timing).await;
    let started = Instant::now();
    let frame = large_frame(256 * 1024);
    // Never silent for `idle`, and whole only long after the limit of one frame.
    let _resumed = tokio::select! {
        () = trickle(&mut socket, &frame, 300, Duration::from_secs(30)) => panic!("kept"),
        resumed = relay.resume(2) => resumed,
    };
    not_before(started, Duration::from_secs(4));
    link_is(&handle, LinkStatus::Connected).await;
}

/// A relay whose socket holds little, so that a large frame stays on the sender's side.
async fn narrow_listener() -> (TcpListener, RelayUrl) {
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(16 * 1024).unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = socket.listen(16).unwrap();
    let url = RelayUrl::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    (listener, url)
}

/// Forwards to `relay`, taking what the device sends at `rate` bytes a second.
async fn slow_upload(relay: RelayUrl, rate: u32) -> RelayUrl {
    let (listener, url) = narrow_listener().await;
    let upstream =
        relay.rooms().trim_start_matches("http://").trim_end_matches("/rooms").to_string();
    tokio::spawn(async move {
        while let Ok((device, _)) = listener.accept().await {
            let server = TcpStream::connect(&upstream).await.unwrap();
            let (mut from_device, mut to_device) = device.into_split();
            let (mut from_server, mut to_server) = server.into_split();
            tokio::spawn(async move { tokio::io::copy(&mut from_server, &mut to_device).await });
            tokio::spawn(async move {
                let mut buffer = [0; 4096];
                let mut due = Instant::now();
                while let Ok(n @ 1..) = from_device.read(&mut buffer).await {
                    // Makes up for a coarse timer, but not for a long silence.
                    due = due.max(Instant::now() - Duration::from_millis(50));
                    due += Duration::from_secs(1) * u32::try_from(n).unwrap() / rate;
                    sleep_until(due).await;
                    if to_server.write_all(&buffer[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    url
}

fn play_start() -> PlayStart {
    let notes = (0..39_000)
        .map(|id| LayoutNote {
            id,
            time_us: 10_000_000 + i64::from(id) * 1_000,
            lane: 1,
            kind: 0,
            end_time_us: 0,
        })
        .collect();
    PlayStart {
        played_ln: Default::default(),
        sides: 1,
        play_id: PlayId(1),
        chart: ChartInfo {
            sha256: "a".repeat(64),
            md5: "b".repeat(32),
            title: "t".into(),
            subtitle: String::new(),
            artist: "a".into(),
            key_mode: "7k".into(),
            level: None,
        },
        total_notes: 39_000,
        arrange: "off".into(),
        arrange_2p: String::new(),
        double_option: "off".into(),
        seed: 1,
        ln_policy: "auto".into(),
        rule_mode: "beatoraja".into(),
        gauge: "normal".into(),
        srandom_algorithm: None,
        constant: false,
        extras: Default::default(),
        end_time_us: 60_000_000,
        lane_count: 8,
        scratch_lanes: vec![0],
        layout_hash: "c".repeat(64),
        lane_hash: None,
        branch_hash: "d".repeat(64),
        notes,
    }
}

/// The fake host leads the guest to the point where it sends its `PlayStart` of about 900 KB.
async fn send_a_large_frame(handle: &mut ArenaHandle, socket: &mut FakeSocket) {
    let attempt_id = AttemptId(1);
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
    while !matches!(next_event(handle).await, ArenaEvent::PrepareStart { .. }) {}
    handle.command(ArenaCommand::PrepareResult { attempt_id, ok: true, error: None }).unwrap();
    socket.host_says(attempt(AttemptBody::Load)).await;
    let start_id = loop {
        if let ArenaEvent::StartChart { start_id, .. } = next_event(handle).await {
            break start_id;
        }
    };
    handle
        .command(ArenaCommand::StartResult { attempt_id, start_id, ok: true, error: None })
        .unwrap();
    handle.command(ArenaCommand::PlayStart { attempt_id, start: play_start() }).unwrap();
}

fn is_play_start(message: &ToRelay) -> bool {
    matches!(
        message,
        ToRelay::Send {
            body: PeerMessage::Attempt { body: AttemptBody::PlayStart(start), .. },
            ..
        } if !start.notes.is_empty()
    )
}

/// About 900 KB at 150 kB/s: no `pong` comes for three times `idle`.
#[tokio::test]
async fn a_large_frame_that_leaves_slowly_keeps_the_connection() {
    let relay = FakeRelay::new().await;
    let url = slow_upload(relay.url.clone(), 150_000).await;
    let mut handle =
        ArenaHandle::spawn_timed(GENERATION, options(&url, join()), ids(), short_idle());
    let mut socket = relay.enter(2).await;
    link_is(&handle, LinkStatus::Connected).await;
    send_a_large_frame(&mut handle, &mut socket).await;
    let started = Instant::now();
    // Answers the `ping`s, as the relay does, once they get through.
    loop {
        match within("the large frame", futures_util::StreamExt::next(&mut socket.socket)).await {
            Some(Ok(message)) => {
                let text = message.into_text().unwrap();
                if text == "ping" {
                    socket.send_text("pong").await;
                } else if is_play_start(&serde_json::from_str(&text).unwrap()) {
                    break;
                }
            }
            other => panic!("the connection ended: {other:?}"),
        }
    }
    not_before(started, 2 * IDLE);
    // What follows is answered in time too.
    for _ in 0..15 {
        if within("a ping", socket.try_receive_raw()).await.as_deref() == Some("ping") {
            socket.send_text("pong").await;
        }
    }
    assert_eq!(handle.status().link, LinkStatus::Connected);
}

/// The relay stops reading in the middle of a large frame: the socket takes no more of it.
#[tokio::test]
async fn a_large_frame_that_stops_leaving_gives_the_connection_up() {
    let (listener, url) = narrow_listener().await;
    let relay = FakeRelay::on(listener, url);
    let mut handle =
        ArenaHandle::spawn_timed(GENERATION, options(&relay.url, join()), ids(), short_idle());
    let mut socket = relay.enter(2).await;
    link_is(&handle, LinkStatus::Connected).await;
    send_a_large_frame(&mut handle, &mut socket).await;
    let stopped = Instant::now();
    // Nothing more is read from the first connection.
    let _resumed = relay.resume(2).await;
    not_before(stopped, IDLE);
    link_is(&handle, LinkStatus::Connected).await;
}
