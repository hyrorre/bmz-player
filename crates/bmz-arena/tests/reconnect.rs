//! Dropped connections: a seat may return to its play, the host may return to the room.

mod common;

use std::time::Duration;

use bmz_arena::ArenaEvent;
use bmz_arena_proto::{ErrorCode, Outcome, PeerMessage, Phase, Scene, SeatLink};
use common::*;

fn outcome(net: &Net, seat: u8) -> Option<Outcome> {
    net.snapshot(seat).room.attempt.and_then(|a| a.outcome)
}

fn wins(net: &Net, seat: u8) -> u32 {
    net.snapshot(seat).room.scores.iter().map(|s| s.wins).sum()
}

fn link(net: &Net, seat: u8) -> SeatLink {
    net.snapshot(HOST).room.seats.iter().find(|s| s.seat == seat).expect("seat").link
}

fn playing() -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net
}

#[test]
fn guest_resumes_within_15s_and_the_round_counts() {
    let mut net = playing();
    net.disconnect(GUEST);
    net.advance(Duration::from_millis(14_900));
    net.resume(GUEST);
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Finished);
}

#[test]
fn guest_missing_past_15s_forfeits() {
    let mut net = playing();
    net.disconnect(GUEST);
    net.advance(Duration::from_millis(15_100));
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![GUEST] })
    );
    assert_eq!(net.node(HOST).sim.processed_notes, 200, "the host's play was not stopped");
    assert_eq!(net.count_events(HOST, |e| matches!(e, ArenaEvent::AbortStart { .. })), 0);
}

#[test]
fn disconnect_before_release_aborts_everyone() {
    let mut net = Net::duel();
    net.start_round();
    assert_eq!(net.phase(), Phase::Starting);
    net.disconnect(GUEST);
    // The guest drops its own wait by itself.
    assert!(net.node(GUEST).sim.is_clear());
    net.advance_secs(6);
    assert_eq!(net.phase(), Phase::Idle);
    assert_eq!(link(&net, GUEST), SeatLink::Unconfirmed);
    assert!(net.node(HOST).sim.is_clear());
    net.resume(GUEST);
    net.advance_secs(2);
    assert_eq!(link(&net, GUEST), SeatLink::Connected);
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0);
    net.advance_secs(30);
    net.assert_quiescent();
}

#[test]
fn host_resumes_within_15s() {
    let mut net = playing();
    net.disconnect(HOST);
    net.advance_secs(10);
    net.resume(HOST);
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Finished);
}

#[test]
fn host_back_between_15s_and_30s_forfeits() {
    let mut net = playing();
    net.disconnect(HOST);
    net.advance_secs(20);
    net.resume(HOST);
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(GUEST), forfeits: vec![HOST] })
    );
    assert_eq!(outcome(&net, GUEST), outcome(&net, HOST));
}

#[test]
fn everyone_disconnected_is_void() {
    let mut net = playing();
    net.disconnect(HOST);
    net.disconnect(GUEST);
    net.advance_secs(20);
    net.resume(HOST);
    net.advance_secs(30);
    assert!(matches!(outcome(&net, HOST), Some(Outcome::Void { .. })), "{:?}", outcome(&net, HOST));
    assert_eq!(wins(&net, HOST), 0);
}

#[test]
fn host_gone_for_30s_closes_the_room() {
    let mut net = playing();
    net.disconnect(HOST);
    net.advance_secs(31);
    for seat in [HOST, GUEST] {
        assert!(
            net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. })) >= 1,
            "seat {seat} was told that the room is closed"
        );
        assert_eq!(wins(&net, seat), 0);
        assert!(!matches!(outcome(&net, seat), Some(Outcome::Decided { .. })));
    }
}

#[test]
fn disconnect_after_the_result_keeps_the_outcome() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    let before = net.snapshot(HOST).room;
    net.disconnect(GUEST);
    net.advance_secs(5);
    net.resume(GUEST);
    net.advance_secs(30);
    let after = net.snapshot(HOST).room;
    assert_eq!(after.attempt.and_then(|a| a.outcome), before.attempt.and_then(|a| a.outcome));
    assert_eq!(after.scores, before.scores);
    assert_eq!(after.draws, before.draws);
    assert_eq!(after.history.len(), 1);
    assert_eq!(net.round_finished(GUEST), 1);
}

#[test]
fn next_round_is_applied_once() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("first");
    assert_eq!(net.next_round(), Err(ErrorCode::WrongPhase));
    assert_eq!(net.snapshot(HOST).room.round, 2);

    // Both seats go back to the select screen by themselves; a later NextRound changes nothing.
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    for seat in [HOST, GUEST] {
        net.set_scene(seat, Scene::Result);
        net.set_scene(seat, Scene::Select);
    }
    assert_eq!(net.snapshot(HOST).room.round, 2);
    assert_eq!(net.next_round(), Err(ErrorCode::WrongPhase));
    assert_eq!(net.snapshot(HOST).room.round, 2);
}

#[test]
fn lost_ready_is_not_restored_on_resume() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
    net.propose(GUEST, true).expect("propose");
    assert_eq!(net.phase(), Phase::Confirm);
    net.disconnect(GUEST);
    assert_eq!(net.phase(), Phase::Idle);
    let before = net.sent(GUEST, "ready").len() + net.sent(GUEST, "propose").len();
    net.advance_secs(3);
    net.resume(GUEST);
    net.advance_secs(3);
    assert_eq!(net.phase(), Phase::Idle);
    assert!(!net.snapshot(GUEST).locked);
    assert_eq!(net.sent(GUEST, "ready").len() + net.sent(GUEST, "propose").len(), before);
    assert!(net.snapshot(HOST).room.seats.iter().all(|s| !s.ready));
}

#[test]
fn old_generation_messages_are_ignored_after_abort() {
    let mut net = Net::duel();
    net.sim(HOST).report_status = false;
    net.sim(HOST).on_prepare = Resp::Reject(ErrorCode::NotInSelect);
    net.start_round();
    net.advance_secs(10);
    net.assert_quiescent();
    let old = net
        .log
        .iter()
        .find_map(|(_, _, m)| match m {
            PeerMessage::Prepare { attempt_id, .. } => Some(*attempt_id),
            _ => None,
        })
        .expect("a Prepare");
    net.inject(GUEST, HOST, PeerMessage::Load { attempt_id: old });
    net.inject(GUEST, HOST, PeerMessage::Release { attempt_id: old, lead_ms: 1000 });
    net.inject(HOST, GUEST, PeerMessage::Prepared { attempt_id: old });
    assert_eq!(net.start_charts(GUEST), 0);
    assert_eq!(net.release_starts(GUEST), 0);
    assert_eq!(net.start_charts(HOST), 0);
    net.advance_secs(30);
    net.assert_quiescent();
}
