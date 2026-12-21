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

// ---------------------------------------------------------------------------------------------
// Review 3, point 1 (answer 1): a seat taken over by another device while the host was cut
// ---------------------------------------------------------------------------------------------

fn decided(winner: Option<u8>, forfeits: Vec<u8>) -> Outcome {
    Outcome::Decided { winner, forfeits }
}

/// Round 1 is won by the guest, whose acknowledgement of the `Settled` never reaches the host
/// (the host keeps the note as owed). Round 2 is picked by the guest and is on: the host plays
/// for 20 s, the guest for 5 s.
fn second_round_under_way() -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 200 };
    net.sim(GUEST).play = Play::Finish { ex: 300 };
    net.drop_all_between(GUEST, HOST, "settled_ack");
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.round_outcomes(HOST), vec![decided(Some(GUEST), vec![])]);
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(HOST).song = Duration::from_secs(20);
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net
}

fn settled_of(
    net: &Net,
    from: u8,
    to: u8,
    attempt: u64,
    after: Option<std::time::Instant>,
) -> usize {
    net.log
        .iter()
        .zip(&net.log_at)
        .filter(|((f, recipient, m), at)| {
            *f == from
                && matches!(recipient, bmz_arena::Recipient::Seat(s) if *s == to)
                && matches!(m, bmz_arena_proto::PeerMessage::Settled { attempt_id, .. }
                    if attempt_id.0 == attempt)
                && after.is_none_or(|t| **at >= t)
        })
        .count()
}

/// The guest's application restarted while the host was cut: the host is told neither `Left` nor
/// `Joined`. The relay's `Welcome` shows another `membership_id` in the seat: the old seat left
/// (it forfeits) and a new one joined (it carries nothing of the old one).
#[test]
fn q1_a_seat_taken_over_while_the_host_was_cut_is_a_leave_and_a_join() {
    let mut net = second_round_under_way();
    net.disconnect(HOST);
    net.advance_secs(2);
    net.rejoin(GUEST);
    net.advance_secs(3);
    net.resume(HOST);
    let resumed_at = net.now;
    net.advance_secs(120);
    assert_eq!(net.round_outcomes(HOST).len(), 2);
    assert_eq!(net.round_outcomes(HOST)[1], decided(Some(HOST), vec![GUEST]));
    assert_eq!(net.round_finished(HOST), 2);
    let room = net.snapshot(HOST).room;
    let wins = room.scores.iter().find(|s| s.seat == GUEST).map(|s| s.wins);
    assert_eq!(wins, Some(0), "the win of the old guest is not the new one's");
    assert_eq!(room.picker, HOST, "the pick right of the old guest went to the host");
    // The old guest's owed note is not sent to the new one.
    assert_eq!(settled_of(&net, HOST, GUEST, 1, Some(resumed_at)), 0);
    // The new guest shows no result of the round it did not play.
    let shown = net.snapshot(GUEST).room;
    assert!(shown.seats.iter().find(|s| s.seat == GUEST).is_some_and(|s| s.result.is_none()));
    assert!(
        net.snapshot(HOST)
            .room
            .seats
            .iter()
            .find(|s| s.seat == GUEST)
            .is_some_and(|s| s.result.is_none()),
        "nor on the host"
    );
    // Its first request is not taken for a repeat of the old guest's request of the same number,
    // once its `Hello` came with a `Beat`.
    net.advance_secs(6);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
    net.propose(GUEST, true).expect("the new guest's request is its own");
}

#[test]
fn q1_a_take_over_with_the_host_away_16s_is_void() {
    let mut net = second_round_under_way();
    let first = net.attempt_id().expect("attempt");
    net.disconnect(HOST);
    net.advance_secs(2);
    net.rejoin(GUEST);
    net.advance_secs(14);
    net.resume(HOST);
    net.advance_secs(120);
    let outcomes = net.round_outcomes(HOST);
    assert_eq!(outcomes.len(), 2, "{outcomes:?}");
    let Outcome::Void { reason } = &outcomes[1] else { panic!("{outcomes:?}") };
    assert_eq!(
        (reason.code, reason.seat),
        (bmz_arena_proto::ErrorCode::Disconnected, Some(HOST)),
        "the host came back alone"
    );
    assert_eq!(net.round_finished(HOST), 2);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.round, 2, "the round is kept");
    assert_eq!(room.picker, HOST, "and the pick right, moved to the host with the old seat");
    assert_eq!(room.history.len(), 1);
    let _ = first;
}

/// A seat that resumed (the same `membership_id`) is not a new device.
#[test]
fn q1_a_resumed_seat_keeps_its_membership() {
    let mut net = second_round_under_way();
    net.disconnect(HOST);
    net.advance_secs(1);
    net.disconnect(GUEST);
    net.advance_secs(1);
    net.resume(GUEST);
    net.advance_secs(1);
    net.resume(HOST);
    net.advance_secs(120);
    assert_eq!(net.round_outcomes(HOST)[1], decided(Some(HOST), vec![]));
    let room = net.snapshot(HOST).room;
    assert_eq!(room.scores.iter().find(|s| s.seat == GUEST).map(|s| s.wins), Some(1));
    assert_eq!(room.picker, GUEST, "the pick right stays");
}

/// The round the host settles when it is back is told to the device that took the seat over too:
/// the new seat is in the table before the `Match` decides.
#[test]
fn q1_the_new_member_is_told_the_round_the_host_settled_on_its_return() {
    let mut net = second_round_under_way();
    net.disconnect(HOST);
    net.advance_secs(2);
    net.rejoin(GUEST);
    net.advance_secs(3);
    net.resume(HOST);
    net.advance_secs(30);
    assert_eq!(net.round_outcomes(HOST)[1], decided(Some(HOST), vec![GUEST]));
    assert!(
        net.round_outcomes(GUEST).contains(&decided(Some(HOST), vec![GUEST])),
        "the new member was told: {:?}",
        net.round_outcomes(GUEST)
    );
}

// ---------------------------------------------------------------------------------------------
// Review 4, point 2: the win of a guest that left is not given to whoever sits in the seat now
// ---------------------------------------------------------------------------------------------

/// 100 s, 200 notes. The guest's gauge runs out at note 40 (EX 75), the host quits at note 150.
fn guest_out_and_host_quits() -> Net {
    let mut net = Net::duel();
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(100);
        net.sim(seat).total_notes = 200;
    }
    net.sim(GUEST).play = Play::GaugeOut { notes: 40, ex: 75 };
    net.sim(HOST).play = Play::Quit { notes: 150 };
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Playing);
    let guest = net.snapshot(HOST).room.seats.into_iter().find(|s| s.seat == GUEST).expect("seat");
    assert_eq!(guest.result.map(|r| r.ex), Some(75), "the host holds the guest's result");
    net
}

fn guest_wins(net: &Net) -> Option<u32> {
    net.snapshot(HOST).room.scores.iter().find(|s| s.seat == GUEST).map(|s| s.wins)
}

fn assert_guest_win_not_counted(net: &Net) {
    let outcome = decided(Some(GUEST), vec![HOST]);
    assert_eq!(net.round_outcomes(HOST), vec![outcome.clone()]);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.history.len(), 1);
    assert_eq!(room.history[0].outcome, outcome, "the history keeps the win of the old guest");
    assert_eq!(room.scores.iter().find(|s| s.seat == HOST).map(|s| s.wins), Some(0));
    assert_eq!(room.draws, 0);
}

/// Review 4, point 2: the guest's result (EX 75) is in, the guest is cut and its seat is lost
/// after 31 s, a new device takes the seat (0 wins), then the host quits at note 150: the
/// round's win is in the history, not in the new device's tally.
#[test]
fn f2_a_win_of_the_guest_that_left_is_not_given_to_the_new_member() {
    let mut net = guest_out_and_host_quits();
    net.disconnect(GUEST);
    net.advance_secs(31);
    net.rejoin(GUEST);
    assert_eq!(guest_wins(&net), Some(0));
    net.advance_secs(80);
    assert_guest_win_not_counted(&net);
    assert_eq!(guest_wins(&net), Some(0), "the new member did not play the round");
}

/// The seat stays empty: no row is made for it, and whoever comes later starts from 0.
#[test]
fn f2_a_win_of_a_seat_that_stays_empty_makes_no_score() {
    let mut net = guest_out_and_host_quits();
    net.disconnect(GUEST);
    net.advance_secs(31);
    net.advance_secs(80);
    assert_eq!(net.round_outcomes(HOST), vec![decided(Some(GUEST), vec![HOST])]);
    assert_eq!(guest_wins(&net), None, "no row for an empty seat");
    net.rejoin(GUEST);
    assert_eq!(guest_wins(&net), Some(0));
}

/// The host was cut when the seat was taken over: it is told neither `Left` nor `Joined`, and the
/// win of the old guest is not the new one's either.
#[test]
fn f2_the_same_when_the_seat_was_taken_over_while_the_host_was_cut() {
    let mut net = guest_out_and_host_quits();
    net.disconnect(HOST);
    net.advance_secs(1);
    net.rejoin(GUEST);
    net.advance_secs(3);
    net.resume(HOST);
    net.advance_secs(80);
    assert_guest_win_not_counted(&net);
    assert_eq!(guest_wins(&net), Some(0));
}
