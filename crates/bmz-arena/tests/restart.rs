//! Restarts of the player application: the relay sees a seat leave and (for a member) enter
//! again; the host's application cannot come back to its room.

mod common;

use std::time::Duration;

use bmz_arena::{ArenaEvent, CloseReason};
use bmz_arena_proto::{Outcome, Phase};
use common::*;

fn closed_with(net: &Net, seat: u8) -> Vec<CloseReason> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::Closed { reason } => Some(*reason),
            _ => None,
        })
        .collect()
}

fn round_outcomes(net: &Net, seat: u8) -> Vec<Outcome> {
    let mut all: Vec<Outcome> = net
        .node(seat)
        .earlier
        .iter()
        .chain(net.events(seat))
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect();
    all.shrink_to_fit();
    all
}

fn playing() -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(HOST).song = Duration::from_secs(60);
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net
}

/// The host's application ends in the middle of a play: its seat is kept 30 s, then the room
/// closes. The unsettled round is void for the guest.
#[test]
fn host_restart_closes_the_room_and_voids_the_round() {
    let mut net = playing();
    net.kill_host();
    net.advance_secs(20);
    assert!(closed_with(&net, GUEST).is_empty(), "the room is kept for 30 s");
    net.advance_secs(11);
    assert_eq!(closed_with(&net, GUEST), vec![CloseReason::HostLost]);
    let outcomes = round_outcomes(&net, GUEST);
    assert_eq!(outcomes.len(), 1, "{outcomes:?}");
    assert!(matches!(outcomes[0], Outcome::Void { .. }), "{:?}", outcomes[0]);
    assert!(net.snapshot(GUEST).room.scores.iter().all(|s| s.wins == 0));
}

#[test]
fn host_restart_in_select_closes_the_room() {
    let mut net = Net::duel();
    net.kill_host();
    net.advance_secs(31);
    assert_eq!(closed_with(&net, GUEST), vec![CloseReason::HostLost]);
    assert!(round_outcomes(&net, GUEST).is_empty(), "no round was open");
}

/// A member's application ends during a play: the relay says `Left` and `Joined`; the old seat
/// forfeits and the host settles at once.
#[test]
fn member_restart_during_a_play_is_a_forfeit() {
    let mut net = playing();
    net.rejoin(GUEST);
    net.advance_secs(90);
    assert_eq!(
        round_outcomes(&net, HOST),
        vec![Outcome::Decided { winner: Some(HOST), forfeits: vec![GUEST] }],
    );
    // The new application has no part of the old round.
    assert!(round_outcomes(&net, GUEST).iter().all(|o| matches!(o, Outcome::Decided { .. })));
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
}

#[test]
fn member_restart_during_loading_aborts_everyone() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Complete(Duration::from_secs(10));
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    net.rejoin(GUEST);
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Idle);
    net.assert_quiescent();
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0);
    // The new application can play the round.
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
}

#[test]
fn member_restart_in_select_then_a_round() {
    let mut net = Net::duel();
    net.rejoin(GUEST);
    net.advance_secs(1);
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    assert_eq!(net.round_finished(HOST), 1);
    assert_eq!(net.round_finished(GUEST), 1);
}

/// The request numbers of the new application start again; the host forgot the old log with the
/// old seat, so they are not taken for repeats.
#[test]
fn requests_of_the_old_application_are_forgotten() {
    let mut net = Net::duel();
    // The host proposes without being ready; the guest's acceptance is its request 1.
    net.propose(HOST, false).expect("propose");
    net.decide(GUEST).expect("the guest accepts");
    net.back(GUEST).expect("and takes it back");
    net.rejoin(GUEST);
    net.advance_secs(1);
    net.assert_quiescent_in(Phase::Idle);
    // The same numbers, from the new application.
    net.propose(HOST, false).expect("propose again");
    net.decide(GUEST).expect("a new acceptance is not a repeat of the old one");
    net.back(GUEST).expect("and taken back again");
}

/// An idle room sends nothing but the host's `Beat`.
#[test]
fn a_quiet_room_only_beats() {
    let mut net = Net::duel();
    net.advance_secs(1);
    let before = net.log.len();
    net.advance_secs(60);
    let kinds: Vec<String> = net.log[before..].iter().map(|(_, _, m)| kind_of(m)).collect();
    assert!(!kinds.is_empty(), "the host beats");
    assert!(kinds.iter().all(|k| k == "beat"), "{kinds:?}");
}
