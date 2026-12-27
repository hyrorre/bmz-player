//! The play as the relay sees it: the `Tick`s of a play, and the end of it.

use std::time::Duration;

use bmz_arena::{ArenaCommand, ArenaEvent};
use bmz_arena_proto::{
    AttemptBody, AttemptId, ChartInfo, PeerMessage, PlayEndReason, PlayId, PlayStart, Tick, ToRelay,
};
use tokio::time::sleep;

use super::fake::*;
use crate::handle::ArenaHandle;
use crate::timing::Timing;

fn attempt_id() -> AttemptId {
    AttemptId(1)
}

fn play_id() -> PlayId {
    PlayId(1)
}

fn attempt(body: AttemptBody) -> PeerMessage {
    PeerMessage::Attempt { attempt_id: attempt_id(), body }
}

fn tick(time_us: i64) -> Tick {
    Tick {
        play_id: play_id(),
        time_us,
        ex: 0,
        combo: 0,
        max_combo: 0,
        past_notes: 0,
        gauge: 0.0,
        keys: 0,
        gauge_type: None,
    }
}

/// A chart without notes: the play is only about the messages around it.
fn start() -> PlayStart {
    PlayStart {
        played_ln: Default::default(),
        sides: 1,
        play_id: play_id(),
        chart: ChartInfo {
            sha256: "a".repeat(64),
            md5: "b".repeat(32),
            title: "t".into(),
            subtitle: String::new(),
            artist: "a".into(),
            key_mode: "7k".into(),
            level: None,
        },
        total_notes: 0,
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
        notes: Vec::new(),
    }
}

/// Takes the guest through its attempt until the release: the host prepares, loads and releases
/// it, and the player application reports each step.
async fn released(handle: &mut ArenaHandle, socket: &mut FakeSocket) {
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
    handle
        .command(ArenaCommand::PrepareResult { attempt_id: attempt_id(), ok: true, error: None })
        .unwrap();
    socket.host_says(attempt(AttemptBody::Load)).await;
    let start_id = loop {
        if let ArenaEvent::StartChart { start_id, .. } = next_event(handle).await {
            break start_id;
        }
    };
    handle
        .command(ArenaCommand::StartResult {
            attempt_id: attempt_id(),
            start_id,
            ok: true,
            error: None,
        })
        .unwrap();
    handle.command(ArenaCommand::PlayStart { attempt_id: attempt_id(), start: start() }).unwrap();
    handle
        .command(ArenaCommand::StartReady { attempt_id: attempt_id(), play_id: play_id() })
        .unwrap();
    socket.host_says(attempt(AttemptBody::Release { lead_ms: 0 })).await;
    while !matches!(next_event(handle).await, ArenaEvent::ReleaseStart { .. }) {}
}

fn play_started() -> ArenaCommand {
    ArenaCommand::PlayStarted { attempt_id: attempt_id(), play_id: play_id() }
}

fn finished() -> ArenaCommand {
    ArenaCommand::PlayEnd { play_id: play_id(), reason: PlayEndReason::Finished }
}

fn is_started(message: &ToRelay) -> bool {
    matches!(
        message,
        ToRelay::Send { body: PeerMessage::Attempt { body: AttemptBody::Started { .. }, .. }, .. }
    )
}

/// [`released`], and on until the room hears that the play started.
async fn playing(handle: &mut ArenaHandle, socket: &mut FakeSocket) {
    released(handle, socket).await;
    handle.command(play_started()).unwrap();
    socket.receive_until(is_started).await;
}

/// The `Started`, the `Tick`s (their times) and the `PlayEnd` up to the end of the play.
async fn play_messages(socket: &mut FakeSocket) -> Vec<String> {
    let mut seen = Vec::new();
    loop {
        let message = socket.receive().await;
        if is_started(&message) {
            seen.push("started".to_string());
        } else if let Some(tick) = sent_tick(&message) {
            seen.push(format!("tick {}", tick.time_us));
        } else if is_play_end(&message) {
            seen.push("end".to_string());
            return seen;
        }
    }
}

fn sent_tick(message: &ToRelay) -> Option<Tick> {
    match message {
        ToRelay::Send {
            body: PeerMessage::Attempt { body: AttemptBody::Tick(tick), .. }, ..
        } => Some(tick.clone()),
        _ => None,
    }
}

fn is_play_end(message: &ToRelay) -> bool {
    matches!(
        message,
        ToRelay::Send { body: PeerMessage::Attempt { body: AttemptBody::PlayEnd { .. }, .. }, .. }
    )
}

#[tokio::test]
async fn a_tick_of_a_play_is_sent_to_the_room() {
    let (_relay, mut handle, mut socket) = entered(2, timing()).await;
    playing(&mut handle, &mut socket).await;
    handle.command(ArenaCommand::Tick(tick(1000))).unwrap();
    let message = socket.receive_until(|m| sent_tick(m).is_some()).await;
    assert_eq!(sent_tick(&message).unwrap().time_us, 1000);
}

/// The last values of a play go out before its end, also when they are newer than the last
/// `Tick` that went out.
#[tokio::test]
async fn the_last_tick_goes_before_the_end_of_the_play() {
    let timing = Timing { tick_interval: Duration::from_secs(5), ..timing() };
    let (_relay, mut handle, mut socket) = entered(2, timing).await;
    playing(&mut handle, &mut socket).await;
    handle.command(ArenaCommand::Tick(tick(1000))).unwrap();
    socket.receive_until(|m| sent_tick(m).is_some()).await;
    // Within the interval of the `Tick` before: the newer one and the end come at once.
    handle.command(ArenaCommand::Tick(tick(2000))).unwrap();
    handle
        .command(ArenaCommand::PlayEnd { play_id: play_id(), reason: PlayEndReason::Finished })
        .unwrap();
    let mut last = None;
    loop {
        let message = socket.receive().await;
        if let Some(tick) = sent_tick(&message) {
            last = Some(tick.time_us);
        }
        if is_play_end(&message) {
            break;
        }
    }
    assert_eq!(last, Some(2000));
}

/// The task reads the `Tick` before it gets the `PlayStarted` of its play.
#[tokio::test]
async fn a_tick_ahead_of_its_play_is_sent_after_it_started() {
    let (_relay, mut handle, mut socket) = entered(2, timing()).await;
    released(&mut handle, &mut socket).await;
    handle.command(ArenaCommand::Tick(tick(1000))).unwrap();
    sleep(Duration::from_millis(50)).await;
    handle.command(play_started()).unwrap();
    handle.command(finished()).unwrap();
    assert_eq!(play_messages(&mut socket).await, ["started", "tick 1000", "end"]);
}

/// Whichever the task takes first of the two queues, the `Tick` is between the start and the end.
#[tokio::test]
async fn a_tick_given_with_the_start_and_the_end_is_never_lost() {
    for round in 0..64 {
        let (_relay, mut handle, mut socket) = entered(2, timing()).await;
        released(&mut handle, &mut socket).await;
        handle.command(play_started()).unwrap();
        handle.command(ArenaCommand::Tick(tick(1000))).unwrap();
        handle.command(finished()).unwrap();
        let seen = play_messages(&mut socket).await;
        assert_eq!(seen, ["started", "tick 1000", "end"], "round {round}");
    }
}

/// A guard: the `Tick` of another play is never sent.
#[tokio::test]
async fn a_tick_of_another_play_is_not_sent() {
    let (_relay, mut handle, mut socket) = entered(2, timing()).await;
    released(&mut handle, &mut socket).await;
    handle.command(ArenaCommand::Tick(Tick { play_id: PlayId(2), ..tick(1000) })).unwrap();
    sleep(Duration::from_millis(50)).await;
    handle.command(play_started()).unwrap();
    sleep(Duration::from_millis(50)).await;
    handle.command(ArenaCommand::Tick(tick(3000))).unwrap();
    sleep(Duration::from_millis(100)).await;
    handle.command(finished()).unwrap();
    assert_eq!(play_messages(&mut socket).await, ["started", "tick 3000", "end"]);
}

/// A guard: a play that never started shows no `Tick`.
#[tokio::test]
async fn a_tick_of_a_play_that_did_not_start_is_not_sent() {
    let (_relay, mut handle, mut socket) = entered(2, timing()).await;
    released(&mut handle, &mut socket).await;
    handle.command(ArenaCommand::Tick(tick(1000))).unwrap();
    sleep(Duration::from_millis(50)).await;
    handle
        .command(ArenaCommand::PlayEnd { play_id: play_id(), reason: PlayEndReason::Aborted })
        .unwrap();
    assert_eq!(play_messages(&mut socket).await, ["end"]);
}

#[tokio::test]
async fn a_second_play_started_does_not_send_the_tick_again() {
    let (_relay, mut handle, mut socket) = entered(2, timing()).await;
    playing(&mut handle, &mut socket).await;
    handle.command(ArenaCommand::Tick(tick(1000))).unwrap();
    socket.receive_until(|m| sent_tick(m).is_some()).await;
    handle.command(play_started()).unwrap();
    sleep(Duration::from_millis(200)).await;
    handle.command(finished()).unwrap();
    assert_eq!(play_messages(&mut socket).await, ["end"]);
}
