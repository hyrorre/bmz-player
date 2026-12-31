//! The play as the relay sees it: the `Tick`s of a play, and the end of it.

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent};
use bmz_arena_proto::{
    AttemptBody, AttemptId, ChartInfo, CloseReason, FromRelay, PeerMessage, PlayEndReason, PlayId,
    PlayResult, PlayStart, Tick, ToRelay,
};
use tokio::time::sleep;

use super::fake::*;
use crate::handle::{ArenaHandle, EndReason, LinkStatus};
use crate::timing::Timing;

fn attempt_id() -> AttemptId {
    AttemptId(1)
}

fn play_id() -> PlayId {
    PlayId(1)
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
    released_as(handle, socket, 1).await;
}

/// [`released`] with `n` as the number of the attempt and of its play.
async fn released_as(handle: &mut ArenaHandle, socket: &mut FakeSocket, n: u64) {
    let (attempt_id, play_id) = (AttemptId(n), PlayId(n));
    prepare_and_load(handle, socket, attempt_id).await;
    handle
        .command(ArenaCommand::PlayStart { attempt_id, start: PlayStart { play_id, ..start() } })
        .unwrap();
    handle.command(ArenaCommand::StartReady { attempt_id, play_id }).unwrap();
    socket.expect_report(attempt_id, AttemptBody::StartReady { play_id }).await;
    socket
        .host_says(PeerMessage::Attempt { attempt_id, body: AttemptBody::Release { lead_ms: 0 } })
        .await;
    while !matches!(next_event(handle).await, ArenaEvent::ReleaseStart { .. }) {}
}

fn play_started() -> ArenaCommand {
    ArenaCommand::PlayStarted { attempt_id: attempt_id(), play_id: play_id() }
}

fn finished() -> ArenaCommand {
    ArenaCommand::PlayEnd { play_id: play_id(), reason: PlayEndReason::Finished }
}

fn result(play_id: PlayId) -> ArenaCommand {
    ArenaCommand::Result(PlayResult {
        play_id,
        ex: 0,
        max_combo: 0,
        bp: 0,
        counts: [0; 6],
        clear: 0,
        gauge: 0.0,
        score_rate: 0.0,
    })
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

fn is_result(message: &ToRelay) -> bool {
    matches!(
        message,
        ToRelay::Send { body: PeerMessage::Attempt { body: AttemptBody::Result(_), .. }, .. }
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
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

/// A late end must leave the current play's pending sample in place until its own end.
async fn check_tick_flush(end: impl Fn(PlayId) -> ArenaCommand) -> ToRelay {
    let timing = Timing { tick_interval: Duration::from_secs(5), ..timing() };
    let (_relay, mut handle, mut socket) = entered(2, timing).await;
    playing(&mut handle, &mut socket).await;
    handle.command(ArenaCommand::Tick(tick(1000))).unwrap();
    assert_eq!(sent_tick(&socket.receive().await), Some(tick(1000)));

    handle.command(ArenaCommand::Tick(tick(2000))).unwrap();
    handle.command(end(PlayId(2))).unwrap();
    // Sync goes through the same command queue. Any premature Tick would arrive before it.
    handle.command(ArenaCommand::Sync).unwrap();
    let next = socket.receive().await;
    assert!(matches!(next, ToRelay::Send { body: PeerMessage::Sync { .. }, .. }), "{next:?}");

    handle.command(end(play_id())).unwrap();
    assert_eq!(sent_tick(&socket.receive().await), Some(tick(2000)));
    socket.receive().await
}

#[tokio::test]
async fn only_the_current_play_end_flushes_the_pending_tick() {
    let end = check_tick_flush(|play_id| ArenaCommand::PlayEnd {
        play_id,
        reason: PlayEndReason::Finished,
    })
    .await;
    assert!(is_play_end(&end), "{end:?}");
}

#[tokio::test]
async fn only_the_current_result_flushes_the_pending_tick() {
    let end = check_tick_flush(result).await;
    assert!(is_result(&end), "{end:?}");
}

#[tokio::test]
async fn shutdown_flushes_the_last_tick_before_play_end_or_result() {
    for with_play_end in [false, true] {
        let timing = Timing { tick_interval: Duration::from_secs(5), ..timing() };
        let (_relay, mut handle, mut socket) = entered(2, timing).await;
        playing(&mut handle, &mut socket).await;
        handle.command(ArenaCommand::Tick(tick(1000))).unwrap();
        assert_eq!(sent_tick(&socket.receive().await), Some(tick(1000)));

        // Do not yield until shutdown has dropped both senders.
        handle.command(ArenaCommand::Tick(tick(2000))).unwrap();
        if with_play_end {
            handle.command(finished()).unwrap();
        }
        handle.command(result(play_id())).unwrap();
        let relay_side = async {
            assert_eq!(sent_tick(&socket.receive().await), Some(tick(2000)));
            if with_play_end {
                assert!(is_play_end(&socket.receive().await));
            }
            assert!(is_result(&socket.receive().await));
            socket.expect_leave().await;
        };
        tokio::join!(handle.shutdown(Duration::from_secs(20)), relay_side);
    }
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

/// The session ignores a late `PlayStarted` of an earlier play, and so does the task.
#[tokio::test]
async fn a_late_play_started_of_an_earlier_play_does_not_stop_the_ticks() {
    let (_relay, mut handle, mut socket) = entered(2, timing()).await;
    released_as(&mut handle, &mut socket, 2).await;
    handle
        .command(ArenaCommand::PlayStarted { attempt_id: AttemptId(2), play_id: PlayId(2) })
        .unwrap();
    socket.receive_until(is_started).await;
    handle.command(play_started()).unwrap();
    // The command is taken before the `Tick` is given.
    sleep(Duration::from_millis(50)).await;
    handle.command(ArenaCommand::Tick(Tick { play_id: PlayId(2), ..tick(1000) })).unwrap();
    let message = socket.receive_until(|m| sent_tick(m).is_some()).await;
    assert_eq!(sent_tick(&message).unwrap().time_us, 1000);
}

/// Loses `socket` and returns the connection that waits for the answer to its `Resume`.
async fn lost(relay: &FakeRelay, handle: &ArenaHandle, socket: FakeSocket) -> FakeSocket {
    drop(socket);
    link_is(handle, LinkStatus::Reconnecting).await;
    let mut socket = relay.accept().await;
    socket.expect_resume(2).await;
    socket
}

async fn resumed(handle: &ArenaHandle, socket: &mut FakeSocket) {
    socket.send(&FromRelay::Welcome(welcome(2, true))).await;
    link_is(handle, LinkStatus::Connected).await;
}

#[tokio::test]
async fn a_tick_given_while_disconnected_is_not_sent_after_the_resume() {
    // Long, so that the `Tick` given while disconnected still waits for its turn at the resume.
    let interval = Duration::from_millis(500);
    let (relay, mut handle, mut socket) =
        entered(2, Timing { tick_interval: interval, ..timing() }).await;
    playing(&mut handle, &mut socket).await;
    handle.command(ArenaCommand::Tick(tick(1000))).unwrap();
    socket.receive_until(|m| sent_tick(m).is_some()).await;
    drop(socket);
    link_is(&handle, LinkStatus::Reconnecting).await;
    handle.command(ArenaCommand::Tick(tick(2000))).unwrap();
    let mut socket = relay.resume(2).await;
    link_is(&handle, LinkStatus::Connected).await;
    sleep(interval * 2).await;
    handle.command(ArenaCommand::Tick(tick(3000))).unwrap();
    let message = socket.receive_until(|m| sent_tick(m).is_some()).await;
    assert_eq!(sent_tick(&message).unwrap().time_us, 3000);
}

/// A guard: a released play can start across a resume, and the `Tick` given ahead of it is kept.
#[tokio::test]
async fn a_tick_ahead_of_its_play_is_kept_over_a_resume() {
    let (relay, mut handle, mut socket) = entered(2, timing()).await;
    released(&mut handle, &mut socket).await;
    handle.command(ArenaCommand::Tick(tick(1000))).unwrap();
    sleep(Duration::from_millis(50)).await;
    let mut socket = lost(&relay, &handle, socket).await;
    resumed(&handle, &mut socket).await;
    handle.command(play_started()).unwrap();
    handle.command(finished()).unwrap();
    assert_eq!(play_messages(&mut socket).await, ["started", "tick 1000", "end"]);
}

/// The wait for `PlayStarted` overflows the events in the same turn in which the connection is due
/// to be taken as lost: the seat is still given back.
#[tokio::test]
async fn an_overflow_at_the_idle_deadline_still_gives_the_seat_back() {
    // `stall` is long, so that the sleep below is not forgiven.
    let mut timing =
        Timing { idle: Duration::from_secs(3), stall: Duration::from_secs(60), ..timing() };
    timing.session.started = Duration::from_secs(2);
    let (relay, mut handle, mut socket) = entered(2, timing).await;
    released(&mut handle, &mut socket).await;
    // As many events as may wait: the next one is too many.
    for request_id in 0..256 {
        let action = Action::NextRound;
        handle
            .command(ArenaCommand::Action { request_id, expected_revision: 1000, action })
            .unwrap();
    }
    sleep(Duration::from_millis(200)).await;
    assert_eq!(handle.status().link, LinkStatus::Connected);
    // The single thread of the test is the task's: both deadlines pass before it runs again.
    std::thread::sleep(Duration::from_millis(3500));
    link_is(&handle, LinkStatus::Ended(EndReason::EventQueueFull)).await;
    loop {
        match socket.try_receive().await {
            Some(ToRelay::Leave) => break,
            Some(_) => {}
            None => {
                let mut socket = relay.resume(2).await;
                assert_eq!(socket.receive().await, ToRelay::Leave);
                break;
            }
        }
    }
    // The overflow came from the deadline, after the refused actions.
    for _ in 0..256 {
        assert!(matches!(next_event(&mut handle).await, ArenaEvent::ActionResult { .. }));
    }
    let closed = ArenaEvent::Closed { reason: CloseReason::RelayError };
    assert_eq!(next_event(&mut handle).await, closed);
}
