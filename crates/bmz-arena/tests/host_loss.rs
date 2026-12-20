//! The host's connection drops during a play: the four rows of the design's table for the host
//! (back within 15 s, back between 15 s and 30 s, gone for the 30 s hold, back with nobody else).

mod common;

use std::time::Duration;

use bmz_arena::{ArenaEvent, CloseReason};
use bmz_arena_proto::{ErrorCode, Outcome, Phase};
use common::*;

fn round_outcomes(net: &Net, seat: u8) -> Vec<Outcome> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn closed_with(net: &Net, seat: u8) -> Vec<CloseReason> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::Closed { reason } => Some(*reason),
            _ => None,
        })
        .collect()
}

/// A 60 s chart, both seats playing to the end; the host drops 1 s into it.
fn host_dropped() -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(HOST).song = Duration::from_secs(60);
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net.disconnect(HOST);
    net
}

#[test]
fn host_back_before_15s_plays_on_as_usual() {
    let mut net = host_dropped();
    net.advance_secs(10);
    net.resume(HOST);
    net.advance_secs(120);
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![Outcome::Decided { winner: Some(HOST), forfeits: vec![] }],
            "seat {seat}"
        );
    }
    assert!(closed_with(&net, GUEST).is_empty());
}

#[test]
fn host_back_between_15s_and_30s_forfeits_the_host() {
    let mut net = host_dropped();
    net.advance_secs(20);
    net.resume(HOST);
    net.advance_secs(120);
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![Outcome::Decided { winner: Some(GUEST), forfeits: vec![HOST] }],
            "seat {seat}"
        );
    }
}

#[test]
fn host_gone_for_the_30s_hold_voids_the_round_on_both_and_closes() {
    let mut net = host_dropped();
    net.advance_secs(31);
    assert_eq!(closed_with(&net, GUEST), vec![CloseReason::HostLost]);
    // The host's application is refused when it comes back, and ends the round the same way.
    net.resume(HOST);
    assert_eq!(closed_with(&net, HOST), vec![CloseReason::HostLost]);
    for seat in [HOST, GUEST] {
        let outcomes = round_outcomes(&net, seat);
        assert_eq!(outcomes.len(), 1, "seat {seat}: {outcomes:?}");
        match &outcomes[0] {
            Outcome::Void { reason } => assert_eq!(reason.code, ErrorCode::Disconnected),
            other => panic!("seat {seat}: {other:?}"),
        }
        assert!(net.snapshot(seat).room.scores.iter().all(|s| s.wins == 0), "seat {seat}");
    }
}

/// The host was away 15 s or longer and nobody else is connected when it comes back: nobody can
/// vouch for a result, so the round is void.
#[test]
fn host_back_with_nobody_else_voids_the_round() {
    let mut net = host_dropped();
    net.advance_secs(2);
    net.disconnect(GUEST);
    net.advance_secs(18);
    net.resume(HOST);
    net.advance_secs(5);
    match round_outcomes(&net, HOST).as_slice() {
        [Outcome::Void { reason }] => {
            assert_eq!(reason.code, ErrorCode::Disconnected);
            assert_eq!(reason.seat, Some(HOST));
        }
        other => panic!("{other:?}"),
    }
    assert!(net.snapshot(HOST).room.scores.iter().all(|s| s.wins == 0));
}
