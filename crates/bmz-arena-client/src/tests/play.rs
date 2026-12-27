//! The play as the relay sees it: the `Tick`s of a play, and the end of it.

use std::time::Duration;

use bmz_arena::{ArenaCommand, ArenaEvent};
use bmz_arena_proto::{
    AttemptBody, AttemptId, ChartInfo, PeerMessage, PlayEndReason, PlayId, PlayStart, Tick, ToRelay,
};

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

/// Takes the guest through its attempt until the play is on: the host prepares, loads and
/// releases it, and the player application reports each step.
async fn playing(handle: &mut ArenaHandle, socket: &mut FakeSocket) {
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
    handle
        .command(ArenaCommand::PlayStarted { attempt_id: attempt_id(), play_id: play_id() })
        .unwrap();
    // The play is on once the room hears it started: a `Tick` queued before that is not taken.
    socket
        .receive_until(|m| {
            matches!(
                m,
                ToRelay::Send {
                    body: PeerMessage::Attempt { body: AttemptBody::Started { .. }, .. },
                    ..
                }
            )
        })
        .await;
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
