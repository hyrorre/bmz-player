//! Messages that are delivered with a `conn` the sender no longer has (a connection that was
//! replaced) change nothing. The relay does not do this; the tests deliver them by hand.

mod common;

use std::time::Duration;

use bmz_arena::Recipient;
use bmz_arena_proto::{AttemptBody, Conn, PeerMessage, Phase, PlayId, Scene};
use common::*;

const OLD: Conn = Conn(77);

/// What each seat shows, the host's pending deadline and the number of messages sent.
fn picture(net: &Net) -> (bmz_arena_proto::RoomState, bmz_arena_proto::RoomState, usize) {
    (net.snapshot(HOST).room, net.snapshot(GUEST).room, net.log.len())
}

#[test]
fn a_hello_of_an_old_connection_changes_nothing() {
    let mut net = Net::duel();
    let before = picture(&net);
    let hello = PeerMessage::Hello {
        protocol: 99,
        version: "other".into(),
        name: "someone else".into(),
        caps: vec![],
    };
    net.inject_stale(HOST, GUEST, OLD, hello.clone());
    net.inject_stale(GUEST, HOST, OLD, hello);
    assert_eq!(picture(&net), before);
    assert!(net.snapshot(HOST).room.seats.iter().all(|s| s.caps_ok));
}

#[test]
fn a_state_of_an_old_connection_changes_nothing() {
    let mut net = Net::duel();
    let mut state = net.snapshot(HOST).room;
    state.host_seq += 10;
    state.phase = Phase::Aborting;
    state.round = 9;
    net.inject_stale(GUEST, HOST, OLD, PeerMessage::State(state));
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
}

#[test]
fn a_beat_of_an_old_connection_does_not_start_a_sync() {
    let mut net = Net::duel();
    let sent = net.log.len();
    net.inject_stale(GUEST, HOST, OLD, PeerMessage::Beat { host_seq: u64::MAX });
    assert_eq!(net.log.len(), sent, "the guest asked for the state of a stale beat");
}

#[test]
fn a_release_of_an_old_connection_does_not_start_a_play() {
    let mut net = Net::duel();
    net.hold_between(HOST, GUEST, "release");
    net.start_round();
    net.advance_secs(1);
    let attempt_id = net.attempt_id().expect("attempt");
    net.inject_stale(GUEST, HOST, OLD, att(attempt_id, AttemptBody::Release { lead_ms: 100 }));
    assert_eq!(net.release_starts(GUEST), 0);
    assert!(!net.node(GUEST).sim.started);
}

#[test]
fn a_result_of_an_old_connection_is_not_counted() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.start_round();
    net.advance_secs(1);
    let attempt_id = net.attempt_id().expect("attempt");
    let play_id: PlayId = net
        .log
        .iter()
        .find_map(|(from, _, m)| match m {
            PeerMessage::Attempt { body: AttemptBody::PlayStart(start), .. } if *from == GUEST => {
                Some(start.play_id)
            }
            _ => None,
        })
        .expect("the guest's play");
    let result = bmz_arena_proto::PlayResult {
        play_id,
        ex: 400,
        max_combo: 200,
        bp: 0,
        counts: [200, 0, 0, 0, 0, 0],
        clear: 5,
        gauge: 80.0,
        score_rate: 100.0,
    };
    net.inject_stale(HOST, GUEST, OLD, att(attempt_id, AttemptBody::Result(result)));
    net.advance_secs(30);
    let outcome = net.snapshot(HOST).room.attempt.and_then(|a| a.outcome);
    assert_eq!(
        outcome,
        Some(bmz_arena_proto::Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
}

#[test]
fn a_settled_ack_of_an_old_connection_does_not_release_the_note() {
    let mut net = Net::duel();
    net.drop_all_between(GUEST, HOST, "settled_ack");
    net.start_round();
    net.advance_secs(30);
    let attempt_id = net.attempt_id().expect("attempt");
    net.inject_stale(HOST, GUEST, OLD, PeerMessage::SettledAck { attempt_id });
    let before = net
        .log
        .iter()
        .filter(|(_, to, m)| *to == Recipient::Seat(GUEST) && kind_of(m) == "settled")
        .count();
    net.advance(Duration::from_secs(11));
    let after = net
        .log
        .iter()
        .filter(|(_, to, m)| *to == Recipient::Seat(GUEST) && kind_of(m) == "settled")
        .count();
    assert!(after > before, "the note is still sent");
}

/// A `Status` of an old connection does not change what the host shows of the seat.
#[test]
fn a_status_of_an_old_connection_changes_nothing() {
    let mut net = Net::duel();
    net.inject_stale(
        HOST,
        GUEST,
        OLD,
        PeerMessage::Status {
            scene: Scene::Other,
            can_start: false,
            reason: None,
            extras: Default::default(),
        },
    );
    let seat = net.snapshot(HOST).room.seats.into_iter().find(|s| s.seat == GUEST).expect("seat");
    assert_eq!(seat.scene, Scene::Select);
    assert!(seat.can_start);
}

/// A device of the earlier protocol (1) is refused at `Hello`: it cannot answer a `Sync` with
/// `SyncDone`.
#[test]
fn a_hello_of_protocol_1_is_refused() {
    let mut net = Net::duel();
    net.inject(
        HOST,
        GUEST,
        bmz_arena_proto::PeerMessage::Hello {
            protocol: 1,
            version: "old".into(),
            name: "old".into(),
            caps: Vec::new(),
        },
    );
    net.advance_secs(1);
    let guest =
        net.snapshot(HOST).room.seats.iter().find(|s| s.seat == GUEST).cloned().expect("guest");
    assert!(!guest.caps_ok, "the seat is not accepted");
}
