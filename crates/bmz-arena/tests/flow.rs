//! The ordinary flow of a match: who picks, how a round ends, how a match ends.

mod common;

use bmz_arena::ArenaEvent;
use bmz_arena_proto::{ErrorCode, Outcome, Phase, SeatStart, StartStage};
use common::*;

/// Plays one round to the end with the given EX scores (host, guest).
fn play_round(net: &mut Net, host_ex: u32, guest_ex: u32) {
    net.sim(HOST).play = Play::Finish { ex: host_ex };
    net.sim(GUEST).play = Play::Finish { ex: guest_ex };
    net.start_round();
    net.advance_secs(30);
}

#[test]
fn a_round_runs_from_proposal_to_result() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    for seat in [HOST, GUEST] {
        assert_eq!(net.start_charts(seat), 1);
        assert_eq!(net.release_starts(seat), 1);
        assert!(net.node(seat).sim.started);
    }
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    let room = net.snapshot(HOST).room;
    assert!(matches!(
        room.attempt.and_then(|a| a.outcome),
        Some(Outcome::Decided { winner: None, .. })
    ));
    assert_eq!(room.draws, 1);
    assert_eq!(room.history.len(), 1);
    for seat in [HOST, GUEST] {
        assert_eq!(net.round_finished(seat), 1);
        let room = net.snapshot(seat).room;
        assert_eq!(room.phase, Phase::Finished);
        assert!(room.seats.iter().all(|s| s.result.is_some()));
        assert!(room.seats.iter().all(|s| s.start == Some(SeatStart::Started)));
    }
}

#[test]
fn picker_alternates_between_host_and_guest() {
    let mut net = Net::duel();
    let mut pickers = Vec::new();
    let session_before = net.snapshot(HOST).room.session_id;
    for round in 1..=3u32 {
        let room = net.snapshot(HOST).room;
        assert_eq!(room.round, round);
        pickers.push(room.picker);
        play_round(&mut net, 300, 200);
        assert_eq!(net.phase(), Phase::Finished);
        net.next_round().expect("next round");
    }
    assert_eq!(pickers, vec![HOST, GUEST, HOST]);
    // The match is over: the next selection starts a new one.
    let room = net.snapshot(HOST).room;
    assert_eq!(room.round, 1);
    assert_eq!(room.picker, HOST);
    assert_ne!(room.session_id, session_before);
    assert!(room.scores.iter().all(|s| s.wins == 0));
    assert_eq!(room.draws, 0);
    assert!(room.history.is_empty());
    // The guest got the new match too.
    assert_eq!(net.snapshot(GUEST).room.session_id, room.session_id);
}

#[test]
fn ex_decides_the_round() {
    let mut net = Net::duel();
    play_round(&mut net, 300, 200);
    let room = net.snapshot(GUEST).room;
    assert_eq!(
        room.attempt.and_then(|a| a.outcome),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
    assert_eq!(room.scores.iter().find(|s| s.seat == HOST).map(|s| s.wins), Some(1));
    net.next_round().expect("next");
    play_round(&mut net, 100, 100);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.draws, 1);
    assert_eq!(room.scores.iter().map(|s| s.wins).sum::<u32>(), 1);
    assert!(net.sim(HOST).history.iter().any(|e| matches!(
        e,
        ArenaEvent::RoundFinished { outcome: Outcome::Decided { winner: None, .. }, .. }
    )));
}

#[test]
fn stages_and_errors_are_exposed() {
    let mut net = Net::duel();
    assert_eq!(net.propose(HOST, true), Ok(()));
    assert_eq!(net.phase(), Phase::Confirm);
    // The picker cannot propose again.
    assert_eq!(net.propose(HOST, true), Err(ErrorCode::WrongPhase));
    let _ = StartStage::Loading;
}
