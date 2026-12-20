//! Messages of an earlier start that arrive late (the old and the new link are two relay
//! connections, so their order is not kept), and restarts during a play. Tests that start with
//! `holds_` check what held from the start.

mod common;

use bmz_arena::{ArenaEvent, Member, Session, SessionConfig, Timeouts};
use bmz_arena_proto::{
    Outcome, PeerMessage, Phase, RoomId, RoomRules, RoomSettings, RoomState, Scene, Seat,
};
use common::*;

fn config(seat: Seat, generation: u64) -> SessionConfig {
    let other = if seat == HOST { GUEST } else { HOST };
    SessionConfig {
        generation,
        room_id: RoomId("room".into()),
        capacity: 2,
        my_seat: seat,
        host_seat: HOST,
        my_name: format!("player{seat}"),
        members: vec![Member { seat: other, name: format!("player{other}") }],
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
        version: "test".into(),
        timeouts: Timeouts::default(),
    }
}

fn ids_from(seed: u64) -> bmz_arena::IdSource {
    let mut n = seed;
    Box::new(move || {
        n += 1;
        n.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    })
}

fn outcomes(net: &Net, seat: Seat) -> Vec<Outcome> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn host_states(net: &Net) -> Vec<RoomState> {
    net.log
        .iter()
        .filter_map(|(from, _, m)| match m {
            PeerMessage::State(s) if *from == HOST => Some(s.clone()),
            _ => None,
        })
        .collect()
}

fn hellos(net: &Net, seat: Seat) -> Vec<PeerMessage> {
    net.sent(seat, "hello").into_iter().cloned().collect()
}

/// Replaces an application by a new one; `relay`: the relay reports the drop and the return.
fn replace(net: &mut Net, seat: Seat, ids_seed: u64, generation: u64) {
    let now = net.now;
    let node = net.node_mut(seat);
    node.session = Session::new(config(seat, generation), ids_from(ids_seed), now);
    node.sim = SimPlayer::new(seat);
}

fn restart(net: &mut Net, seat: Seat, ids_seed: u64, generation: u64, away: u64) {
    net.disconnect(seat);
    net.advance_secs(away);
    replace(net, seat, ids_seed, generation);
    net.resume(seat);
    net.set_scene(seat, Scene::Select);
}

fn after_one_round() -> Net {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    net
}

fn start_and_play(net: &mut Net) {
    let picker = net.snapshot(HOST).room.picker;
    let other = if picker == HOST { GUEST } else { HOST };
    net.decide(picker).expect("propose");
    net.decide(other).expect("accept");
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
}

// ---------------------------------------------------------------------------------------------
// Hello of an earlier start of the member
// ---------------------------------------------------------------------------------------------

/// The guest's application restarted on the select screen. A `Hello` of the old application
/// (old `epoch`) arrives late, during the next play (the old and the new link are two relay
/// connections). `host_on_hello` takes any `epoch` that differs from the last one as a new
/// start (`member_epochs.insert(..) != epoch`) and makes the guest forfeit the play it is
/// playing right now; then the guest's next `Hello` (from the `Beat`/resume path) flips it again.
///
/// a `Hello` of an `epoch` the seat had before is ignored; the round ends as a draw
/// (both play the same score).
#[test]
fn a_late_hello_of_the_old_member_does_not_forfeit_the_new_play() {
    let mut net = after_one_round();
    let old_hello = hellos(&net, GUEST).last().cloned().expect("a hello");
    restart(&mut net, GUEST, 9_000, 3, 2);
    net.advance_secs(6);
    start_and_play(&mut net);
    net.inject(HOST, GUEST, old_hello);
    net.advance_secs(30);
    let host = outcomes(&net, HOST);
    assert_eq!(
        host.last(),
        Some(&Outcome::Decided { winner: None, forfeits: vec![] }),
        "host: {host:?}"
    );
}

/// Holds: duplicates of the current `Hello` during a play change nothing.
#[test]
fn holds_duplicate_hellos_of_the_same_start_during_a_play() {
    let mut net = Net::duel();
    start_and_play(&mut net);
    let hello = hellos(&net, GUEST).last().cloned().expect("a hello");
    net.inject(HOST, GUEST, hello.clone());
    net.inject(HOST, GUEST, hello);
    net.advance_secs(30);
    assert_eq!(
        outcomes(&net, HOST).last(),
        Some(&Outcome::Decided { winner: None, forfeits: vec![] })
    );
    assert_eq!(outcomes(&net, GUEST), outcomes(&net, HOST));
}

/// Holds: a `Hello` without `epoch` (an older member) is read and does not count as a restart.
#[test]
fn holds_hello_without_epoch() {
    let mut net = Net::duel();
    start_and_play(&mut net);
    let hello = hellos(&net, GUEST).last().cloned().expect("a hello");
    let mut value = serde_json::to_value(&hello).unwrap();
    value.as_object_mut().unwrap().remove("epoch");
    let old: PeerMessage = serde_json::from_value(value).expect("an old hello is read");
    net.inject(HOST, GUEST, old);
    net.advance_secs(30);
    assert_eq!(
        outcomes(&net, HOST).last(),
        Some(&Outcome::Decided { winner: None, forfeits: vec![] })
    );
}

// ---------------------------------------------------------------------------------------------
// Late messages of a dead host
// ---------------------------------------------------------------------------------------------

/// After a host restart (epoch E1 -> E2) a `Beat` and a `State` of E1 arrive late during a play
/// of E2. The late `Beat` sets `expected = E1`, so the late `State` counts as "announced" and is
/// taken ("Beat が知らせたものは必ず採用"), even though E1 is in `seen_epochs`. The guest leaves
/// E2: it announces `Void { disconnected }` for the E2 round that is being played and drops its
/// flow (no `Result`). E2 is then in `seen_epochs`, so the answer of the live host is not taken
/// until its next `Beat`.
///
/// the guest's outcome equals the host's; a late `Beat` is not proof that a start is
/// alive.
#[test]
fn a_late_beat_and_state_of_the_dead_host_do_not_end_the_live_round() {
    let mut net = after_one_round();
    let old = host_states(&net).last().cloned().expect("a state");
    restart(&mut net, HOST, 7_000, 3, 3);
    net.advance_secs(6);
    start_and_play(&mut net);
    net.inject(
        GUEST,
        HOST,
        PeerMessage::Beat {
            host_seq: old.host_seq,
            session_id: old.session_id.clone(),
            epoch: old.epoch,
        },
    );
    net.inject(GUEST, HOST, PeerMessage::State(old));
    net.advance_secs(40);
    let host = outcomes(&net, HOST);
    let guest = outcomes(&net, GUEST);
    assert!(
        matches!(host.last(), Some(Outcome::Decided { .. })),
        "host {host:?} / guest {guest:?}"
    );
    assert_eq!(guest.last(), host.last(), "host {host:?} / guest {guest:?}");
}

/// Two host restarts (E1 -> E2 -> E3); the guest never saw E2 (its states and beats were lost).
/// During a play of E3 the guest's link drops for a moment; while it waits for the answer to its
/// `Sync`, a late `State` of E2 arrives. E2 is not in `seen_epochs` and no `Beat` said anything
/// (`expected` is `None`), so it is taken as the answer ("Beat が何も言っていないときの Sync の
/// 応答"): local `Void` for the live E3 round, flow dropped.
///
/// the guest's outcome equals the host's.
#[test]
fn a_late_state_of_an_unseen_start_is_not_the_answer_to_a_sync() {
    let mut net = after_one_round();
    net.drop_all_between(HOST, GUEST, "state");
    net.drop_all_between(HOST, GUEST, "beat");
    restart(&mut net, HOST, 7_000, 3, 2);
    net.advance_secs(2);
    let e2 = host_states(&net).last().cloned().expect("a state of E2");
    restart(&mut net, HOST, 8_000, 4, 2);
    net.clear_drops();
    net.advance_secs(12);
    let e3 = net.snapshot(HOST).room.epoch;
    assert_ne!(e2.epoch, e3, "precondition");
    assert_eq!(net.snapshot(GUEST).room.epoch, e3, "precondition: the guest is on E3");
    start_and_play(&mut net);
    net.disconnect(GUEST);
    net.hold_between(HOST, GUEST, "state");
    net.resume(GUEST);
    net.inject(GUEST, HOST, PeerMessage::State(e2));
    net.release_held();
    net.advance_secs(40);
    let host = outcomes(&net, HOST);
    let guest = outcomes(&net, GUEST);
    assert!(
        matches!(host.last(), Some(Outcome::Decided { .. })),
        "host {host:?} / guest {guest:?}"
    );
    assert_eq!(guest.last(), host.last(), "host {host:?} / guest {guest:?}");
}

// ---------------------------------------------------------------------------------------------
// Restarts during a play
// ---------------------------------------------------------------------------------------------

/// The guest's application restarts during a play while the host's link is down; the new
/// guest's boot `Hello` is lost with the host away, and when the host comes back the guest is
/// not `reconnecting`, so it sends no `Hello` (the host still shows seat 2 with `caps_ok`, so the
/// `Beat` path does not send one either). The host never learns of the restart.
///
/// the guest forfeits; the host wins.
#[test]
fn holds_a_member_restart_while_the_host_is_away_is_a_forfeit() {
    let mut net = Net::duel();
    start_and_play(&mut net);
    net.disconnect(HOST);
    net.disconnect(GUEST);
    net.advance_secs(1);
    replace(&mut net, GUEST, 9_000, 3);
    net.resume(GUEST);
    net.set_scene(GUEST, Scene::Select);
    net.advance_secs(2);
    net.resume(HOST);
    net.advance_secs(40);
    let host = outcomes(&net, HOST);
    assert_eq!(
        host.last(),
        Some(&Outcome::Decided { winner: Some(HOST), forfeits: vec![GUEST] }),
        "host: {host:?}"
    );
    assert_eq!(outcomes(&net, GUEST).last(), host.last());
}

/// Holds: the guest restarts during a play while the host's link holds: the guest forfeits on
/// both devices.
#[test]
fn holds_member_restart_during_a_play_forfeits_on_both() {
    let mut net = Net::duel();
    start_and_play(&mut net);
    restart(&mut net, GUEST, 9_000, 3, 2);
    net.advance_secs(40);
    let host = outcomes(&net, HOST);
    assert_eq!(host.last(), Some(&Outcome::Decided { winner: Some(HOST), forfeits: vec![GUEST] }));
    assert_eq!(outcomes(&net, GUEST).last(), host.last());
}

/// Holds: both applications restart during one play (host first, then the guest): no device
/// announces a winner, the room goes on, and a round works afterwards.
#[test]
fn holds_both_restart_during_a_play() {
    let mut net = Net::duel();
    start_and_play(&mut net);
    restart(&mut net, HOST, 7_000, 3, 2);
    restart(&mut net, GUEST, 9_000, 3, 2);
    net.advance_secs(12);
    for seat in [HOST, GUEST] {
        assert!(
            outcomes(&net, seat).iter().all(|o| matches!(o, Outcome::Void { .. })),
            "seat {seat}: {:?}",
            outcomes(&net, seat)
        );
    }
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
    start_and_play(&mut net);
    net.advance_secs(30);
    assert_eq!(outcomes(&net, GUEST).last(), outcomes(&net, HOST).last());
    assert!(matches!(outcomes(&net, HOST).last(), Some(Outcome::Decided { .. })));
}

/// Holds: a restart with the same id source but another `generation` is seen as a restart.
#[test]
fn holds_same_id_source_other_generation() {
    let mut net = after_one_round();
    restart(&mut net, HOST, u64::from(HOST) * 100, 9, 3);
    net.advance_secs(12);
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
}

/// The same id source and the same `generation` as before (docs/arena.md forbids it; checked
/// to know what happens): the guest cannot tell, and the room is lost. Recorded, not a finding.
#[test]
fn holds_same_id_source_same_generation_is_documented() {
    let mut net = after_one_round();
    restart(&mut net, HOST, u64::from(HOST) * 100, 1, 3);
    net.advance_secs(40);
    let same = net.snapshot(GUEST).room.epoch == net.snapshot(HOST).room.epoch;
    assert!(same, "the epoch differs although the inputs are equal");
}
