//! The note that tells every seat how an attempt ended: kept by the host until each seat
//! acknowledged it, taken by a seat even after the next selection began, and turned into one
//! `RoundFinished` per attempt however often it arrives.

mod common;

use std::time::Duration;

use bmz_arena::{ArenaEvent, Recipient, Timeouts};
use bmz_arena_proto::{
    AttemptId, Conn, Outcome, Participant, PeerMessage, Phase, Scene, Seat, SeatResult,
};
use common::*;

type Finished = (AttemptId, Outcome, Vec<(Seat, SeatResult)>, Vec<Participant>);

fn finished(net: &Net, seat: Seat) -> Vec<Finished> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { attempt_id, outcome, results, participants, .. } => {
                Some((*attempt_id, outcome.clone(), results.clone(), participants.clone()))
            }
            _ => None,
        })
        .collect()
}

/// Runs the clock until the host decided (and no longer).
fn until_finished(net: &mut Net) {
    for _ in 0..1000 {
        if net.phase() == Phase::Finished {
            return;
        }
        net.advance_ms(100);
    }
    panic!("the round never finished");
}

fn settled_to(net: &Net, seat: Seat) -> usize {
    net.log
        .iter()
        .filter(|(from, to, m)| {
            *from == HOST && *to == Recipient::Seat(seat) && kind_of(m) == "settled"
        })
        .count()
}

/// Round 1 is decided while the host's `Settled` note to the guest is lost once. `auto` goes on
/// to the next selection by both players returning to SELECT, otherwise by `next_round()`.
fn lost_note_then_next_selection(auto: bool) -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.start_round();
    net.advance_secs(1);
    net.set_scene(HOST, Scene::Result);
    net.set_scene(GUEST, Scene::Result);
    net.drop_all_between(HOST, GUEST, "settled");
    until_finished(&mut net);
    net.clear_drops();
    assert_eq!(net.round_finished(HOST), 1);
    assert_eq!(net.round_finished(GUEST), 0, "precondition: the note to the guest was lost");
    if auto {
        net.set_scene(HOST, Scene::Select);
        net.set_scene(GUEST, Scene::Select);
    } else {
        net.next_round().expect("next round");
        net.set_scene(HOST, Scene::Select);
        net.set_scene(GUEST, Scene::Select);
    }
    assert_eq!(net.phase(), Phase::Idle, "precondition: the next selection began");
    net
}

fn check_note_taken_after_the_next_selection(auto: bool) {
    let mut net = lost_note_then_next_selection(auto);
    let picker = net.snapshot(HOST).room.picker;
    net.decide(picker).expect("propose attempt 2");
    assert_eq!(net.phase(), Phase::Confirm);
    let second = net.attempt_id().expect("attempt 2");
    // The next `Beat` carries the note again.
    net.advance_secs(6);
    let host = finished(&net, HOST);
    let guest = finished(&net, GUEST);
    assert_eq!(host.len(), 1);
    assert_eq!(guest, host, "the guest got attempt 1's outcome once, with the host's content");
    // Attempt 2 is not touched.
    assert_eq!(net.phase(), Phase::Confirm);
    assert_eq!(net.attempt_id(), Some(second));
    assert_eq!(net.snapshot(GUEST).room.attempt.map(|a| a.attempt_id), Some(second));
    assert!(net.snapshot(GUEST).room.notice.is_none() || net.snapshot(HOST).room.notice.is_none());
}

#[test]
fn s2_settled_is_taken_after_the_next_selection_began_manual() {
    check_note_taken_after_the_next_selection(false);
}

#[test]
fn s2_settled_is_taken_after_the_next_selection_began() {
    check_note_taken_after_the_next_selection(true);
}

#[test]
fn s2_a_resent_settled_is_acked_again_without_a_second_round_finished() {
    let mut net = Net::duel();
    net.drop_next(GUEST, HOST, "settled_ack");
    net.start_round();
    until_finished(&mut net);
    net.advance_ms(100);
    assert_eq!(net.round_finished(GUEST), 1);
    assert_eq!(net.sent(GUEST, "settled_ack").len(), 1, "the first ack was lost");
    // Two heartbeats: the note is sent again once, acknowledged again, and then left alone.
    net.advance(Timeouts::default().heartbeat * 2 + Duration::from_secs(1));
    assert_eq!(net.round_finished(GUEST), 1, "no second RoundFinished");
    assert_eq!(net.sent(GUEST, "settled_ack").len(), 2, "the resent note is acknowledged again");
    let notes = settled_to(&net, GUEST);
    assert_eq!(notes, 2, "the note and one resend");
    net.advance(Timeouts::default().heartbeat * 3);
    assert_eq!(settled_to(&net, GUEST), notes, "nothing is sent after the acknowledgement");
}

#[test]
fn s2_settled_of_an_old_connection_is_not_acked() {
    let mut net = Net::duel();
    net.drop_all_between(GUEST, HOST, "settled_ack");
    net.start_round();
    net.advance_secs(30);
    let attempt_id = net.attempt_id().expect("attempt");
    let before = settled_to(&net, GUEST);
    // An acknowledgement of an old connection of the guest does not release the note.
    net.inject_stale(HOST, GUEST, Conn(77), PeerMessage::SettledAck { attempt_id });
    net.advance(Timeouts::default().heartbeat * 2 + Duration::from_secs(1));
    assert!(settled_to(&net, GUEST) >= before + 2, "the note is still sent with every Beat");
    // One of the current connection does.
    net.inject(HOST, GUEST, PeerMessage::SettledAck { attempt_id });
    let after = settled_to(&net, GUEST);
    net.advance(Timeouts::default().heartbeat * 3);
    assert_eq!(settled_to(&net, GUEST), after, "released by the acknowledgement");
}

#[test]
fn settled_is_emitted_once_per_attempt() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    let attempt_id = net.attempt_id().expect("attempt");
    let record = net
        .log
        .iter()
        .find_map(|(_, to, m)| match m {
            PeerMessage::Settled { record, .. } if *to == Recipient::Seat(GUEST) => {
                Some(record.clone())
            }
            _ => None,
        })
        .expect("the note");
    for _ in 0..3 {
        net.inject(GUEST, HOST, PeerMessage::Settled { attempt_id, record: record.clone() });
    }
    net.advance_secs(20);
    assert_eq!(net.round_finished(HOST), 1);
    assert_eq!(net.round_finished(GUEST), 1);
    assert_eq!(finished(&net, GUEST), finished(&net, HOST));
    // The next attempt is another `RoundFinished`.
    net.next_round().expect("next round");
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.round_finished(GUEST), 2);
    assert_eq!(net.round_finished(HOST), 2);
}

#[test]
fn a_left_seat_is_not_waited_for() {
    let mut net = Net::duel();
    net.drop_all_between(HOST, GUEST, "settled");
    net.start_round();
    until_finished(&mut net);
    let sent = net.count_sent("settled");
    assert_eq!(sent, 1, "the note was sent (and lost)");
    net.leave(GUEST);
    net.advance(Timeouts::default().heartbeat * 3);
    assert_eq!(net.count_sent("settled"), sent, "no note to a seat that left");
}

/// A round, and the rounds each seat had won by it.
type Tally = (u32, Vec<(Seat, u32)>);

/// What a seat was told of them with each `RoundFinished`.
fn standings(net: &Net, seat: Seat) -> Vec<Option<Tally>> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { standing, .. } => Some(standing.as_ref().map(|s| {
                (s.round, s.scores.iter().map(|score| (score.seat, score.wins)).collect())
            })),
            _ => None,
        })
        .collect()
}

/// The guest is away from before the last round of a match is decided until the next match is
/// on: it is told the round and the tally of that attempt, not those of the room it comes back to.
#[test]
fn a_return_in_the_next_match_keeps_the_round_and_the_tally() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    for _ in 0..2 {
        net.start_round();
        net.advance_secs(30);
        assert_eq!(net.phase(), Phase::Finished);
        for seat in [HOST, GUEST] {
            net.set_scene(seat, Scene::Result);
            net.set_scene(seat, Scene::Select);
        }
    }
    assert_eq!(net.snapshot(HOST).room.round, 3);

    net.sim(HOST).song = Duration::from_secs(10);
    net.sim(GUEST).song = Duration::from_secs(2);
    net.start_round();
    net.advance_secs(5);
    assert_eq!(net.phase(), Phase::Playing);
    net.set_scene(GUEST, Scene::Result);
    net.set_scene(GUEST, Scene::Select);
    net.disconnect(GUEST);
    net.advance_secs(8);
    assert_eq!(net.phase(), Phase::Finished);
    net.set_scene(HOST, Scene::Result);
    net.set_scene(HOST, Scene::Select);
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.scores.iter().map(|s| s.wins).sum::<u32>()), (1, 0));
    net.resume(GUEST);
    net.advance_secs(10);

    for seat in [HOST, GUEST] {
        assert_eq!(
            standings(&net, seat).last(),
            Some(&Some((3, vec![(HOST, 3), (GUEST, 0)]))),
            "seat {seat}"
        );
        assert_eq!(net.round_finished(seat), 3, "seat {seat}");
    }
}

/// A member that only has the settlement from the room's state (no `Settled`) gets the round and
/// the tally from it when the room closes.
#[test]
fn a_settlement_taken_from_the_state_keeps_the_round_and_the_tally() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.drop_all("settled");
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.round_finished(GUEST), 0);
    net.leave(HOST);
    assert_eq!(standings(&net, GUEST), vec![Some((1, vec![(HOST, 1), (GUEST, 0)]))]);
}
