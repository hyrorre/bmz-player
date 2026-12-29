//! What the new mechanisms (Beat, resends, deadlines, holding early messages) do by themselves,
//! and section 9 of the design: the member waits for the host 30 s from when it dropped.
//!
//! Tests that start with `holds_` check what held from the start.

mod common;

use std::time::Duration;

use bmz_arena::{Action, ArenaEvent};
use bmz_arena_proto::{
    AttemptBody, ErrorCode, Outcome, Participant, PeerMessage, Phase, Scene, SeatLink,
};
use common::*;

fn link(net: &Net, seat: u8) -> SeatLink {
    net.snapshot(HOST).room.seats.iter().find(|s| s.seat == seat).expect("seat").link
}

fn closed(net: &Net, seat: u8) -> bool {
    net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. })) > 0
}

fn round_outcomes(net: &Net, seat: u8) -> Vec<Outcome> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Section 9: the member closes after 30 s without the host
// ---------------------------------------------------------------------------------------------

/// The host's link drops during a play and does not come back within the relay's 30 s hold; the
/// guest's own link is fine. The relay closes the room for the guest (`HostLost`); the host's
/// application learns it when it resumes (`HostLost`, the relay no longer keeps its seat).
///
/// Expected: both end the undecided round as void (and tell their players).
#[test]
fn guest_voids_the_undecided_round_when_the_host_is_gone() {
    let mut net = Net::duel();
    net.sim(HOST).song = Duration::from_secs(60);
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net.disconnect(HOST);
    net.advance_secs(40);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    net.resume(HOST);
    assert!(closed(&net, HOST), "precondition: the host closed");
    let host = round_outcomes(&net, HOST);
    let guest = round_outcomes(&net, GUEST);
    assert!(matches!(host.last(), Some(Outcome::Void { .. })), "host: {host:?}");
    assert_eq!(guest, host, "the guest's player was not told the round is void");
}

/// Holds: the guest's own link drops during a play for more than 15 s; the host decides the
/// guest's forfeit, and the guest that closes after 30 s does not announce anything else.
#[test]
fn holds_member_own_outage_does_not_contradict_the_host() {
    let mut net = Net::duel();
    net.sim(HOST).song = Duration::from_secs(60);
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(1);
    net.disconnect(GUEST);
    net.advance_secs(90);
    let host = round_outcomes(&net, HOST);
    assert!(matches!(host.last(), Some(Outcome::Decided { .. })), "host: {host:?}");
    for outcome in round_outcomes(&net, GUEST) {
        assert_eq!(Some(&outcome), host.last());
    }
}

// ---------------------------------------------------------------------------------------------
// Failed: giving up by itself
// ---------------------------------------------------------------------------------------------

/// The guest's load fails and its `StartFailed` is lost. The guest gives up after
/// `abort_confirm` (5 s), drops its reservation and sends `Sync`.
///
/// Expected (section 9 "開始・中止・結果には専用の送信枠と応答・再送"): the host learns of the
/// failure (a resend, or the guest's answer to the state that still shows it loading) and aborts
/// within a few seconds.
/// Without the fix: the `StartFailed` is sent once. The guest's `Sync` gets a `State` that still shows the
/// guest `loading`; the guest does nothing with it. The host waits for the load limit (60 s)
/// with its own player held on the DECIDE screen.
#[test]
fn a_lost_start_failed_is_not_waited_for_a_minute() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Fail(ErrorCode::LoadFailed);
    net.drop_next(GUEST, HOST, "start_failed");
    net.start_round();
    net.advance_secs(15);
    assert_ne!(
        net.phase(),
        Phase::Starting,
        "the host still waits for the guest's load 15 s after the guest gave up"
    );
}

/// Holds: the host's `Abort` reaches the guest only after the guest gave up by itself
/// (`Failed { reserved }` deadline): the player is told to drop the reservation once, the late
/// `Abort` is confirmed, and nothing is left.
#[test]
fn holds_late_abort_after_giving_up_is_harmless() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Fail(ErrorCode::LoadFailed);
    net.delay(HOST, GUEST, "abort", Duration::from_secs(7));
    net.start_round();
    net.advance_secs(30);
    let aborts = net.count_events(GUEST, |e| matches!(e, ArenaEvent::AbortStart { .. }));
    assert_eq!(aborts, 1);
    net.assert_quiescent();
    assert_eq!(link(&net, GUEST), SeatLink::Connected);
}

// ---------------------------------------------------------------------------------------------
// Abort resends to an unconfirmed seat
// ---------------------------------------------------------------------------------------------

/// The guest's player never confirms the abort (`start_cancelled`). The host marks seat 2
/// `Unconfirmed` when its wait for the confirmation ends and resends the `Abort` with every
/// `Beat`.
///
/// The guest's own wait for `start_cancelled` ends too, and its `LocalPlay` goes back to `Idle`
/// without answering. The resent `Abort` then finds the guest `Idle` with the attempt below its
/// `floor` and is answered with `Aborted` (the guest holds nothing of the attempt), which clears
/// the host's `owes`.
#[test]
fn an_unconfirmed_seat_is_confirmed_by_the_beat_resend_once_the_guest_let_go() {
    let mut net = Net::duel();
    net.sim(GUEST).ack_cancel = false;
    net.sim(HOST).on_prepare = Resp::Reject(ErrorCode::NotInSelect);
    // The answers of the guest are lost until its wait ended and the host marked it.
    net.drop_all_between(GUEST, HOST, "aborted");
    net.start_round();
    net.advance_secs(6);
    assert_eq!(link(&net, GUEST), SeatLink::Unconfirmed, "precondition");
    net.clear_drops();
    let sent_before = net
        .node(GUEST)
        .peers_sent
        .iter()
        .filter(|(_, m)| matches!(m, PeerMessage::Attempt { body: AttemptBody::Aborted, .. }))
        .count();
    assert_eq!(sent_before, 1, "the guest answered the Abort once (lost)");
    net.advance_secs(30);
    let cancelled = net
        .node(GUEST)
        .peers_sent
        .iter()
        .filter(|(_, m)| matches!(m, PeerMessage::Attempt { body: AttemptBody::Aborted, .. }))
        .count();
    assert_eq!(cancelled, 2, "the resent Abort is answered once more");
    assert_eq!(link(&net, GUEST), SeatLink::Connected);
    net.assert_quiescent();
}

// ---------------------------------------------------------------------------------------------
// Holding early messages
// ---------------------------------------------------------------------------------------------

/// The `Prepare` overtakes the `State` that shows the guest ready (held), and a copy of the same
/// `Prepare` arrives while the first one is held.
///
/// Expected: the copy is ignored like any duplicate, and the start goes on.
/// Without the fix: `prepare_with` keeps only one early `Prepare`; the copy finds the slot taken and is
/// answered with `StartFailed { wrong_attempt }`, and the host aborts the attempt.
#[test]
fn a_duplicate_of_a_held_prepare_does_not_abort() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    let attempt_id = net.attempt_id().expect("attempt");
    net.hold_between(HOST, GUEST, "state");
    net.act_nowait(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options()) });
    net.settle();
    let prepare = net.sent(HOST, "prepare").last().map(|m| (*m).clone()).expect("a prepare");
    net.inject(GUEST, HOST, prepare);
    net.release_held();
    net.advance_secs(20);
    assert!(net.aborts().is_empty(), "aborted: {:?}", net.aborts());
}

/// A `State` of the previous match (another `session_id`, lower `host_seq`) arrives late, right
/// after a `Beat` made the guest ask for the state (`resync`).
///
/// Expected: an older `State` is never taken.
/// Without the fix: with `resync` set, `member_on_state` takes any `State` of another session whose
/// `host_seq` differs, older ones included; the guest shows the previous match until the answer
/// to its `Sync` arrives. Only with delivery out of order (a relay with separate lanes).
#[test]
fn an_old_state_of_the_previous_match_is_not_taken_after_a_beat() {
    let mut options_ = NetOptions::default();
    options_.settings.rounds = 1;
    let mut net = Net::duel_with(options_);
    net.start_round();
    net.advance_secs(30);
    let old = net
        .log
        .iter()
        .rev()
        .find_map(|(from, _, m)| match m {
            PeerMessage::State(s) if *from == HOST => Some(s.clone()),
            _ => None,
        })
        .expect("a state");
    net.next_round().expect("next round (a new match)");
    let new = net.snapshot(GUEST).room;
    assert_ne!(new.session_id, old.session_id, "precondition: a new match");
    net.hold_between(HOST, GUEST, "state");
    net.inject(GUEST, HOST, PeerMessage::Beat { host_seq: new.host_seq + 1 });
    let mut stale = old.clone();
    stale.host_seq = old.host_seq.saturating_sub(1);
    net.inject(GUEST, HOST, PeerMessage::State(stale));
    let shown = net.snapshot(GUEST).room;
    net.release_held();
    assert_eq!(shown.session_id, new.session_id, "the guest went back to the previous match");
}

// ---------------------------------------------------------------------------------------------
// Regressions
// ---------------------------------------------------------------------------------------------

/// Holds: duplicates of every start message are harmless (again, with the new resends).
#[test]
fn holds_duplicated_start_messages_are_harmless() {
    let mut net = Net::duel();
    net.start_round();
    let attempt_id = net.attempt_id().expect("attempt");
    for kind in ["prepare", "load", "release"] {
        let m = net.sent(HOST, kind).last().map(|m| (*m).clone());
        if let Some(m) = m {
            net.inject(GUEST, HOST, m);
        }
    }
    net.advance_secs(1);
    for kind in ["prepare", "load", "release"] {
        let m = net.sent(HOST, kind).last().map(|m| (*m).clone());
        if let Some(m) = m {
            net.inject(GUEST, HOST, m);
        }
    }
    assert_eq!(net.attempt_id(), Some(attempt_id));
    net.advance_secs(30);
    assert!(matches!(
        net.snapshot(GUEST).room.attempt.and_then(|a| a.outcome),
        Some(Outcome::Decided { .. })
    ));
    assert_eq!(net.release_starts(GUEST), 1);
    assert_eq!(net.start_charts(GUEST), 1);
}

/// Holds: the cancel pressed while the proposal waits for its answer is sent once and only
/// after the proposal was accepted, also when the answer comes through a `Beat`.
#[test]
fn holds_queued_cancel_after_a_lost_answer() {
    let mut net2 = Net::duel();
    net2.set_scene(GUEST, Scene::Select);
    net2.propose(HOST, false).expect("propose");
    let attempt_id = net2.attempt_id().expect("attempt");
    net2.drop_next(HOST, GUEST, "action_result");
    net2.drop_next(HOST, GUEST, "state");
    let ready =
        net2.act_nowait(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options()) });
    let back = net2.act_nowait(GUEST, Action::Ready { attempt_id, ready: false, options: None });
    net2.advance_secs(12);
    assert_eq!(net2.result(GUEST, ready), Some(Ok(())));
    assert_eq!(net2.result(GUEST, back), Some(Ok(())));
    assert_eq!(net2.sent(GUEST, "ready").len(), 2);
    assert!(!net2.snapshot(HOST).room.seats.iter().any(|s| s.seat == GUEST && s.ready));
}

// ---------------------------------------------------------------------------------------------
// The 30 s of the host shortened by the member's own reconnection
// ---------------------------------------------------------------------------------------------

/// Found by the fuzz. The host
/// drops; while the relay keeps the room for it (30 s), the guest's own link drops and comes
/// back. The relay's `ConnectionResumed { connected: [] }` says the host is still away.
///
/// Expected (section 9, "ホスト切断時は中継が部屋を30秒間保持し、復帰を待ちます"): the guest keeps
/// waiting for the host until 30 s after the host dropped; the host is back at 15 s and the room
/// goes on.
/// Without the fix: `member_on_connection_resumed` ignores `connected` and replaces the host's 30 s with
/// the 5 s resync (+ one more `Sync`). The `Sync`s go to a host that is not there, and the guest
/// closes with `HostLost` 10 s after its own reconnection, while the host is still within its
/// 30 s. The host then loses the guest (`MemberLeft` in a real relay).
#[test]
fn own_reconnection_does_not_shorten_the_hosts_30_s() {
    let mut net = Net::duel();
    net.disconnect(HOST);
    net.advance_secs(2);
    net.disconnect(GUEST);
    net.advance_secs(1);
    net.resume(GUEST);
    net.advance_secs(12);
    net.resume(HOST);
    net.advance_secs(10);
    assert!(!closed(&net, GUEST), "the guest closed while the host was within its 30 s");
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
}

// ---------------------------------------------------------------------------------------------
// Review 3, point 5: a room that closes ends every released, unsettled attempt as void, once
// ---------------------------------------------------------------------------------------------

/// `(attempt id, outcome)` of every `RoundFinished` of the seat, in order, and where in the
/// history it is, with where `Closed` is.
fn finished_before_closed(net: &Net, seat: u8) -> Vec<(bmz_arena_proto::AttemptId, Outcome)> {
    let events = net.events(seat);
    let closed_at = events
        .iter()
        .position(|e| matches!(e, ArenaEvent::Closed { .. }))
        .expect("the room was closed");
    events
        .iter()
        .enumerate()
        .filter_map(|(at, e)| match e {
            ArenaEvent::RoundFinished { attempt_id, outcome, .. } => {
                assert!(at < closed_at, "seat {seat}: the round is given before `Closed`");
                Some((*attempt_id, outcome.clone()))
            }
            _ => None,
        })
        .collect()
}

fn void_disconnected() -> Outcome {
    Outcome::Void {
        reason: bmz_arena_proto::AbortReason {
            code: ErrorCode::Disconnected,
            seat: None,
            stage: None,
        },
    }
}

fn wait_until_released(net: &mut Net, seats: &[u8]) {
    for _ in 0..600 {
        if seats.iter().all(|seat| net.release_starts(*seat) > 0) {
            return;
        }
        net.advance_ms(50);
    }
    panic!("the seats {seats:?} were not released");
}

fn assert_one_void_round_on_both(net: &Net) {
    let host = finished_before_closed(net, HOST);
    let guest = finished_before_closed(net, GUEST);
    assert_eq!(host.len(), 1, "host: {host:?}");
    assert_eq!(guest.len(), 1, "guest: {guest:?}");
    assert_eq!(host[0].1, void_disconnected());
    assert_eq!(guest[0].1, void_disconnected());
    assert_eq!(host[0].0, guest[0].0, "the same attempt");
    let closed = |seat| {
        net.events(seat)
            .iter()
            .filter(|e| {
                matches!(e, ArenaEvent::Closed { reason: bmz_arena::CloseReason::HostLost })
            })
            .count()
    };
    assert_eq!((closed(HOST), closed(GUEST)), (1, 1));
}

/// The guest's start fails after the host was cut (the guest's `StartFailed` cannot be sent), so
/// its `LocalPlay` lets go of the attempt before the room closes. The attempt was released and
/// nobody settled it: it is void on both seats.
#[test]
fn a_guest_whose_start_failed_after_the_host_was_cut_still_gets_the_void_round() {
    let mut net = Net::duel();
    net.sim(GUEST).on_release = OnRelease::Silent;
    net.sim(HOST).on_release = OnRelease::Delayed(Duration::from_secs(1));
    net.start_round();
    wait_until_released(&mut net, &[HOST, GUEST]);
    net.disconnect(HOST);
    net.advance_secs(40);
    assert!(closed(&net, GUEST), "precondition: the guest's room closed");
    net.resume(HOST);
    assert!(closed(&net, HOST), "precondition: the host's room closed");
    assert_one_void_round_on_both(&net);
}

/// The guest's failure was reported but went down with the host's link.
#[test]
fn the_same_when_the_guests_failure_is_reported_but_lost_with_the_hosts_link() {
    let mut net = Net::duel();
    net.sim(GUEST).on_release = OnRelease::Fail(ErrorCode::LoadFailed);
    net.hold_between(GUEST, HOST, "start_failed");
    net.start_round();
    wait_until_released(&mut net, &[GUEST]);
    net.disconnect(HOST);
    net.advance_secs(40);
    net.resume(HOST);
    assert_one_void_round_on_both(&net);
}

/// The guest only knows from the state that the host released: the host's `Release` never came.
#[test]
fn a_guest_that_knows_the_release_only_from_the_state_gets_the_void_round() {
    let mut net = Net::duel();
    net.hold_between(HOST, GUEST, "release");
    net.start_round();
    for _ in 0..600 {
        let released = net
            .snapshot(GUEST)
            .room
            .attempt
            .is_some_and(|a| a.stage == Some(bmz_arena_proto::StartStage::Released));
        if released {
            break;
        }
        net.advance_ms(50);
    }
    let shown = net.snapshot(GUEST).room.attempt.and_then(|a| a.stage);
    assert_eq!(shown, Some(bmz_arena_proto::StartStage::Released), "precondition");
    net.disconnect(HOST);
    net.advance_secs(40);
    net.resume(HOST);
    assert_one_void_round_on_both(&net);
    assert_eq!(net.release_starts(GUEST), 0, "the guest was never released itself");
}

/// An attempt that was not released is not a round: nothing is given.
#[test]
fn no_void_round_for_an_attempt_that_was_not_released() {
    let mut net = Net::duel();
    net.sim(HOST).load = Load::Complete(Duration::from_secs(10));
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    net.disconnect(HOST);
    net.advance_secs(40);
    net.resume(HOST);
    for seat in [HOST, GUEST] {
        assert_eq!(net.round_finished(seat), 0, "seat {seat}");
        assert_eq!(
            net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. })),
            1,
            "seat {seat}"
        );
    }
}

/// A round settled before the room closed is not given a second time.
#[test]
fn no_second_round_finished_when_the_round_was_settled_before_the_room_closed() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    assert_eq!((net.round_finished(HOST), net.round_finished(GUEST)), (1, 1));
    net.leave(HOST);
    net.advance_secs(1);
    assert!(closed(&net, GUEST));
    assert_eq!((net.round_finished(HOST), net.round_finished(GUEST)), (1, 1));
}

// ---------------------------------------------------------------------------------------------
// Review 4, point 1: a round the host settled is kept when the host is gone before the `Settled`
// ---------------------------------------------------------------------------------------------

fn host_wins() -> Outcome {
    Outcome::Decided { winner: Some(HOST), forfeits: vec![] }
}

/// The round is over at both, the host's `Settled` to the guest is held back: the guest knows the
/// outcome only from the `State` (Finished, host wins).
fn settled_held_back(host_play: Play, guest_play: Play) -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = host_play;
    net.sim(GUEST).play = guest_play;
    net.hold_between(HOST, GUEST, "settled");
    net.start_round();
    net.advance_secs(40);
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Finished, "precondition: the guest knows");
    assert_eq!(round_outcomes(&net, GUEST), vec![], "precondition: no `Settled` reached it");
    assert!(net.held_count() >= 1, "precondition: the `Settled` is held back");
    net
}

fn host_wins_net() -> Net {
    let net = settled_held_back(Play::Finish { ex: 340 }, Play::Finish { ex: 280 });
    let shown = net.snapshot(GUEST).room.attempt.and_then(|a| a.outcome);
    assert_eq!(shown, Some(host_wins()), "precondition: the guest's `State` shows the outcome");
    net
}

fn rounds(net: &Net, seat: u8) -> Vec<(Outcome, Vec<(u8, bmz_arena_proto::SeatResult)>)> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, results, .. } => {
                Some((outcome.clone(), results.clone()))
            }
            _ => None,
        })
        .collect()
}

/// `RoundFinished` comes before `Closed` for the seat.
fn round_before_closed(net: &Net, seat: u8) -> bool {
    let events = net.events(seat);
    let round = events.iter().position(|e| matches!(e, ArenaEvent::RoundFinished { .. }));
    let closed = events.iter().position(|e| matches!(e, ArenaEvent::Closed { .. }));
    matches!((round, closed), (Some(r), Some(c)) if r < c)
}

/// Review 4, point 1: host 340 vs guest 280; the guest has the `State` (Finished, host wins) and
/// the host's link drops before the `Settled`. After 31 s the guest closes (`HostLost`), the host
/// closes when it is back: both give the host's win, once, before `Closed`, with equal results.
#[test]
fn f1_a_round_the_guest_saw_settled_is_kept_when_the_host_is_lost() {
    let mut net = host_wins_net();
    net.disconnect(HOST);
    net.advance_secs(31);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    net.resume(HOST);
    assert!(closed(&net, HOST), "precondition: the host closed");
    let host = rounds(&net, HOST);
    let guest = rounds(&net, GUEST);
    assert_eq!(host.len(), 1, "{host:?}");
    assert_eq!(guest.len(), 1, "{guest:?}");
    assert_eq!(host[0].0, host_wins());
    assert_eq!(guest[0].0, host_wins());
    assert_eq!(guest[0].1, host[0].1, "the results are the same");
    assert!(round_before_closed(&net, HOST) && round_before_closed(&net, GUEST));
    assert!(round_outcomes(&net, GUEST).iter().all(|o| !matches!(o, Outcome::Void { .. })));
}

/// The host is back after 2 s: the round is given once at both, and the later close adds none.
#[test]
fn f1_the_same_round_is_given_once_when_the_host_is_back_after_2s() {
    let mut net = host_wins_net();
    net.disconnect(HOST);
    net.advance_secs(2);
    net.resume(HOST);
    // The host's resend of the `Settled` is let through this time.
    net.advance_secs(10);
    net.release_held();
    net.advance_secs(10);
    assert_eq!(round_outcomes(&net, HOST), vec![host_wins()]);
    assert_eq!(round_outcomes(&net, GUEST), vec![host_wins()]);
    net.disconnect(HOST);
    net.advance_secs(31);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    assert_eq!(round_outcomes(&net, GUEST), vec![host_wins()]);
    assert_eq!(round_outcomes(&net, HOST), vec![host_wins()]);
}

/// A round that was void and that the guest's `State` shows so is kept as that void round, not
/// as a disconnection.
#[test]
fn f1_a_void_round_the_guest_saw_in_the_state_is_kept_too() {
    let mut net = settled_held_back(Play::Quit { notes: 20 }, Play::Quit { notes: 20 });
    let shown = net.snapshot(GUEST).room.attempt.and_then(|a| a.outcome);
    assert!(matches!(shown, Some(Outcome::Void { .. })), "precondition: {shown:?}");
    net.disconnect(HOST);
    net.advance_secs(31);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    net.resume(HOST);
    let host = round_outcomes(&net, HOST);
    let guest = round_outcomes(&net, GUEST);
    assert_eq!(guest.len(), 1, "{guest:?}");
    let Outcome::Void { reason } = &guest[0] else { panic!("{guest:?}") };
    assert_eq!((reason.code, reason.seat), (ErrorCode::Interrupted, None));
    assert_eq!(host.last(), guest.last(), "the same void round as the host's");
}

/// The host leaves (`HostLeft`) instead of dropping: the same.
#[test]
fn f1_the_same_when_the_host_leaves() {
    let mut net = host_wins_net();
    net.leave(HOST);
    net.advance_secs(1);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    assert_eq!(round_outcomes(&net, GUEST), vec![host_wins()]);
    assert!(round_before_closed(&net, GUEST));
}

// ---------------------------------------------------------------------------------------------
// Review 4, point 1 (fourth review, follow-up): the room moves on in the same step it decides
// ---------------------------------------------------------------------------------------------

/// Both are back on the select screen when the round is decided, so the host advances to the next
/// round in the same step: the first `State` that carries the outcome already shows `Idle`.
fn back_on_select(net: &mut Net, seat: u8) {
    net.set_scene(seat, Scene::Result);
    net.set_scene(seat, Scene::Select);
}

/// Both players are on the play screen.
fn on_play(net: &mut Net) {
    net.set_scene(HOST, Scene::Play);
    net.set_scene(GUEST, Scene::Play);
}

/// Review 4, point 1 (follow-up A): host `GaugeOut{20 notes, EX 30}`, guest `Finish{EX 300}`; the
/// host's `Settled` to the guest is held and the guest's `Result` to the host is late by 4 s.
/// Host back on select at +2 s, guest at +6.5 s, the late result decides the round at +11.5 s
/// and the host goes on to `Idle` (round 2) in that step. The host's link drops and stays down
/// 31 s: the guest closes (`HostLost`) with the host's win, not a void.
#[test]
fn f1_a_round_decided_while_both_are_back_on_select_is_kept_when_the_host_is_lost() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::GaugeOut { notes: 20, ex: 30 };
    net.sim(GUEST).play = Play::Finish { ex: 300 };
    net.hold_between(HOST, GUEST, "settled");
    net.delay(GUEST, HOST, "result", Duration::from_secs(4));
    net.start_round();
    on_play(&mut net);
    net.advance_ms(2_000);
    back_on_select(&mut net, HOST);
    net.advance_ms(4_500);
    back_on_select(&mut net, GUEST);
    net.advance_ms(5_000);
    net.advance_secs(1);
    let host_room = net.snapshot(HOST).room;
    assert_eq!(
        host_room.phase,
        Phase::Idle,
        "precondition: the host went on: {:?}",
        host_room.phase
    );
    assert_eq!(host_room.history.len(), 1, "precondition: the round was decided");
    assert!(net.held_count() >= 1, "precondition: the `Settled` is held back");
    assert_eq!(round_outcomes(&net, GUEST), vec![], "precondition: the guest was not told");
    net.disconnect(HOST);
    net.advance_secs(31);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    net.resume(HOST);
    let host = rounds(&net, HOST);
    let guest = rounds(&net, GUEST);
    assert_eq!(host.len(), 1, "{host:?}");
    assert_eq!(guest, host, "the guest gives the host's round, once");
    assert!(matches!(host[0].0, Outcome::Decided { winner: Some(w), .. } if w == GUEST));
    assert!(round_before_closed(&net, GUEST));
}

/// Review 4, point 1 (follow-up B): the guest's play ends without a result (`NoResult`); both
/// are back on the select screen within the 15 s result grace and the deadline decides the round;
/// the host then leaves (`HostLeft`) before the guest got the `Settled`.
#[test]
fn f1_a_round_decided_by_the_deadline_while_both_are_back_is_kept_when_the_host_leaves() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::NoResult { ex: 280 };
    net.hold_between(HOST, GUEST, "settled");
    net.start_round();
    on_play(&mut net);
    net.advance_ms(2_000);
    back_on_select(&mut net, HOST);
    net.advance_ms(1_000);
    back_on_select(&mut net, GUEST);
    net.advance_secs(20);
    let host_room = net.snapshot(HOST).room;
    assert_eq!(
        host_room.phase,
        Phase::Idle,
        "precondition: the host went on: {:?}",
        host_room.phase
    );
    assert_eq!(rounds(&net, HOST).len(), 1, "precondition: the host gave the round");
    assert_eq!(round_outcomes(&net, GUEST), vec![], "precondition: the guest was not told");
    net.leave(HOST);
    net.advance_secs(1);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    let host = rounds(&net, HOST);
    let guest = rounds(&net, GUEST);
    assert_eq!(guest, host, "the guest gives the host's round, once");
    assert!(round_before_closed(&net, GUEST));
}

/// A void round the host moved on from (it is not in the history) is kept as that void round by a
/// guest that missed the `Settled`: both quit, are back on select, and the host goes on at once.
#[test]
fn f1_a_void_round_the_room_moved_on_from_is_kept_when_the_host_is_lost() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 20 };
    net.sim(GUEST).play = Play::Quit { notes: 20 };
    net.hold_between(HOST, GUEST, "settled");
    net.start_round();
    on_play(&mut net);
    net.advance_ms(1_500);
    back_on_select(&mut net, HOST);
    back_on_select(&mut net, GUEST);
    net.advance_secs(20);
    let host_room = net.snapshot(HOST).room;
    assert_eq!(
        host_room.phase,
        Phase::Idle,
        "precondition: the host went on: {:?}",
        host_room.phase
    );
    assert!(host_room.history.is_empty(), "precondition: a void round is not in the history");
    let host = rounds(&net, HOST);
    assert_eq!(host.len(), 1, "precondition: the host gave the void round: {host:?}");
    assert!(
        matches!(&host[0].0, Outcome::Void { reason } if reason.code == ErrorCode::Interrupted)
    );
    assert_eq!(round_outcomes(&net, GUEST), vec![], "precondition: the guest was not told");
    net.disconnect(HOST);
    net.advance_secs(31);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    let guest = rounds(&net, GUEST);
    assert_eq!(guest, host, "the same void round, not a disconnection");
}

/// A device that took a seat over while the room is `Finished` never played the finished round:
/// when the host leaves it is not given a `RoundFinished` for that attempt (it gets none while the
/// host stays either).
#[test]
fn f1_a_new_member_is_not_given_a_round_it_did_not_see_when_the_host_leaves() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 300 };
    net.start_round();
    net.advance_secs(40);
    assert_eq!(net.phase(), Phase::Finished, "precondition: a drawn round is settled");
    net.set_scene(HOST, Scene::Result);
    net.rejoin(GUEST);
    net.advance_secs(1);
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Finished, "precondition: it sees Finished");
    assert_eq!(rounds(&net, GUEST), vec![], "precondition: none while the host stays");
    net.leave(HOST);
    net.advance_secs(1);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    assert_eq!(rounds(&net, GUEST), vec![], "a round it never played");
}

/// Review 5, point M: the same case as above (the guest saw the host's win in the `State` only,
/// the host is lost): the round the guest is given when the room closes names the same
/// participants as the host's own.
#[test]
fn gm_a_round_given_at_closing_names_the_same_participants() {
    let mut net = host_wins_net();
    let played: Vec<Participant> = [HOST, GUEST]
        .into_iter()
        .map(|seat| Participant { seat, membership_id: net.membership(seat) })
        .collect();
    net.disconnect(HOST);
    net.advance_secs(31);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    net.resume(HOST);
    assert!(closed(&net, HOST), "precondition: the host closed");
    assert_eq!(net.round_participants(HOST), vec![played.clone()]);
    assert_eq!(net.round_participants(GUEST), vec![played]);
}

// ---------------------------------------------------------------------------------------------
// Review 5, point 3: a round the guest learned was released from the `State` is kept
// ---------------------------------------------------------------------------------------------

fn guest_stage(net: &Net) -> Option<bmz_arena_proto::StartStage> {
    net.snapshot(GUEST).room.attempt.and_then(|a| a.stage)
}

/// The guest has seen the release in a `State` (and is cut right then, so the `Release` of the
/// host, which `hold_release` keeps back, is lost with the link); the host plays 5 s and settles
/// the attempt at its start deadline (10 s), as void when the guest never started, and goes to
/// `host_scene` after the play. The host's `Settled` to the guest is held back when `hold_settled`
/// is on. The guest is back 12 s after the release, and the host is lost 12 s later.
fn guest_cut_after_the_release_state(
    hold_release: bool,
    hold_settled: bool,
    host_scene: Scene,
) -> Net {
    let mut net = Net::duel();
    net.sim(HOST).song = Duration::from_secs(5);
    net.sim(GUEST).song = Duration::from_secs(5);
    if hold_release {
        net.hold_between(HOST, GUEST, "release");
    }
    net.start_round();
    for _ in 0..600 {
        let seen = if hold_release {
            guest_stage(&net) == Some(bmz_arena_proto::StartStage::Released)
        } else {
            net.release_starts(GUEST) > 0
        };
        if seen {
            break;
        }
        net.advance_ms(50);
    }
    if hold_release {
        assert_eq!(guest_stage(&net), Some(bmz_arena_proto::StartStage::Released), "precondition");
    } else {
        assert!(net.release_starts(GUEST) > 0, "precondition: the guest was released");
    }
    net.disconnect(GUEST);
    if hold_settled {
        net.hold_between(HOST, GUEST, "settled");
    }
    // The host's player leaves the select screen for its play and is in `host_scene` when it is
    // over (6 s later).
    net.set_scene(HOST, Scene::Play);
    net.advance_secs(6);
    net.set_scene(HOST, host_scene);
    net.advance_secs(6);
    net.resume(GUEST);
    net.advance_secs(1);
    net
}

/// Both seats were given the round once, before `Closed`, with the same content.
fn assert_the_same_round_given_once(net: &Net) {
    for seat in [HOST, GUEST] {
        assert_eq!(net.round_finished(seat), 1, "seat {seat}");
        assert!(round_before_closed(net, seat), "seat {seat}: before `Closed`");
        assert_eq!(
            net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. })),
            1,
            "seat {seat}"
        );
    }
    assert_eq!(rounds(net, GUEST), rounds(net, HOST), "outcome and results");
    let participants = net.round_participants(HOST);
    assert_eq!(participants.len(), 1);
    assert_eq!(participants[0].len(), 2, "both players are named");
    assert_eq!(net.round_participants(GUEST), participants, "the participants");
}

fn lose_the_host(net: &mut Net) {
    net.disconnect(HOST);
    net.advance_secs(31);
    assert!(closed(net, GUEST), "precondition: the guest closed");
    net.resume(HOST);
    assert!(closed(net, HOST), "precondition: the host closed");
}

/// Review 5, point 3 (the review's conditions): the guest saw the release in a `State` and was
/// cut before the `Release`; the host's start deadline (10 s) made the attempt void and the
/// room is back in select (`Idle`, `attempt: None`, `last_settled` set). The guest is back at 12
/// s and gets that `State` but not the `Settled`. When the host is lost afterwards both seats are
/// given the round once, with the same content. Before the change the guest was given none.
#[test]
fn g3_a_round_learned_released_from_the_state_is_given_when_the_room_closes() {
    let mut net = guest_cut_after_the_release_state(true, true, Scene::Select);
    assert_eq!(net.phase(), Phase::Idle, "precondition: the host went back to select");
    let host = net.snapshot(HOST).room;
    let guest = net.snapshot(GUEST).room;
    assert!(guest.attempt.is_none(), "precondition: the guest's room has moved on");
    assert!(host.last_settled.is_some());
    assert_eq!(guest.last_settled, host.last_settled, "precondition: the guest has the record");
    assert_eq!(net.round_finished(GUEST), 0, "precondition: no round was given yet");
    assert_eq!(net.release_starts(GUEST), 0, "precondition: the guest was never released");
    lose_the_host(&mut net);
    assert_the_same_round_given_once(&net);
    let outcome = net.round_outcomes(GUEST).remove(0);
    assert!(
        matches!(
            outcome,
            Outcome::Void {
                reason: bmz_arena_proto::AbortReason {
                    seat: Some(GUEST),
                    stage: Some(bmz_arena_proto::StartStage::Released),
                    ..
                }
            }
        ),
        "{outcome:?}"
    );
}

/// Review 5, point 3 (comparison): the host stays on its result screen (`Finished`), so the
/// guest's `State` still shows the attempt: the same, also before the change.
#[test]
fn g3_the_same_when_the_room_stays_finished() {
    let mut net = guest_cut_after_the_release_state(true, true, Scene::Result);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    assert_eq!(net.round_finished(GUEST), 0, "precondition");
    lose_the_host(&mut net);
    assert_the_same_round_given_once(&net);
}

/// Review 5, point 3 (comparison): the `Release` arrived (the guest gave its own `ReleaseStart`)
/// and the guest is cut right after: the same.
#[test]
fn g3_the_same_when_the_release_arrived() {
    let mut net = guest_cut_after_the_release_state(false, true, Scene::Select);
    assert!(net.release_starts(GUEST) > 0, "precondition");
    assert_eq!(net.round_finished(GUEST), 0, "precondition");
    lose_the_host(&mut net);
    assert_the_same_round_given_once(&net);
}

/// Review 5, point 3 (comparison): the `Settled` arrived: the guest gave the round then, and the
/// close adds no second one.
#[test]
fn g3_the_same_when_the_settled_arrived() {
    let mut net = guest_cut_after_the_release_state(true, false, Scene::Select);
    net.advance_secs(2);
    assert_eq!(net.round_finished(GUEST), 1, "precondition: the guest was given the round");
    lose_the_host(&mut net);
    assert_the_same_round_given_once(&net);
}

/// Review 5, point 3: a device that took the seat over while both played (it sees `Playing` with
/// its seat among the players, but the entry that began the attempt was another) is not given
/// the round when the host is lost. It is only told the room is closed.
#[test]
fn g3_a_device_that_took_the_seat_over_is_not_given_the_round() {
    let mut net = Net::duel();
    net.sim(HOST).song = Duration::from_secs(60);
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net.rejoin(GUEST);
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing, "precondition: the attempt is not settled");
    let shown = net.snapshot(GUEST).room.attempt.expect("the new device sees the attempt");
    assert!(shown.players.contains(&GUEST), "precondition: its seat is among the players");
    net.disconnect(HOST);
    net.advance_secs(31);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    assert_eq!(net.round_finished(GUEST), 0, "it did not play the round");
    assert_eq!(
        net.count_events(GUEST, |e| matches!(e, ArenaEvent::Closed { .. })),
        1,
        "it is told the room closed"
    );
}

/// The host is lost right after its last `State`: the round the guest keeps from it has the same
/// applied values and branch numbers as the host's.
#[test]
fn a12_a_round_kept_at_closing_has_the_applied_values() {
    let mut net = Net::duel();
    net.sim(HOST).options.rule_mode = "lr2".into();
    net.sim(HOST).rule_mode = "lr2".into();
    net.sim(GUEST).branch_hash = bmz_arena_proto::branch_hash(&[2], &[]);
    net.sim(GUEST).options.extras.freq = 3;
    net.hold_between(HOST, GUEST, "settled");
    net.start_round();
    net.advance_secs(40);
    assert_eq!(round_outcomes(&net, GUEST), vec![], "precondition: no `Settled` reached it");
    net.disconnect(HOST);
    net.advance_secs(31);
    net.resume(HOST);
    assert!(closed(&net, HOST) && closed(&net, GUEST), "precondition: the room is closed");
    let host = rounds(&net, HOST);
    let guest = rounds(&net, GUEST);
    assert_eq!(guest.len(), 1, "{guest:?}");
    assert_eq!(guest[0].1, host[0].1);
    let play_of = |seat: u8| guest[0].1.iter().find(|(s, _)| *s == seat).expect("result").1.play;
    assert_eq!((play_of(HOST).branch, play_of(GUEST).branch), (0, 1));
    assert_eq!(play_of(GUEST).extras.freq, 3);
}
