//! The host application restarts (docs/arena.md "ホストの再起動").
//!
//! The restarted host is a fresh `Session` for seat 1 with the same room and the guest as its
//! member: `host_seq` counts from 0 again, `session_id` is new, attempt ids start at 1 again.
//! Every test asserts what docs/arena.md promises ("メンバーは Beat で気づいて Sync を送り、新しい
//! State を採用します") and that the room can go on. Each test asserts what docs/arena.md promises.

mod common;

use std::time::Duration;

use bmz_arena::{ArenaEvent, Member, Session, SessionConfig, Timeouts};
use bmz_arena_proto::{Outcome, Phase, RoomId, RoomRules, RoomSettings};
use common::*;

fn host_config() -> SessionConfig {
    SessionConfig {
        generation: 2,
        room_id: RoomId("room".into()),
        capacity: 2,
        my_seat: HOST,
        host_seat: HOST,
        my_name: "player1".into(),
        members: vec![Member { seat: GUEST, name: "player2".into() }],
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
        version: "test".into(),
        timeouts: Timeouts::default(),
    }
}

fn fresh_ids() -> bmz_arena::IdSource {
    let mut n = 7_000u64;
    Box::new(move || {
        n += 1;
        n.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    })
}

fn closed(net: &Net, seat: u8) -> bool {
    net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. })) > 0
}

/// One finished round, then the guest's room is well ahead of a fresh host's `host_seq`.
fn after_one_round() -> Net {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    assert!(matches!(
        net.snapshot(GUEST).room.attempt.and_then(|a| a.outcome),
        Some(Outcome::Decided { .. })
    ));
    net.next_round().expect("next round");
    net
}

/// Replaces the host's application by a new one (the relay link stays as the caller left it).
fn replace_host(net: &mut Net) {
    let now = net.now;
    let node = net.node_mut(HOST);
    node.session = Session::new(host_config(), fresh_ids(), now);
    node.sim = SimPlayer::new(HOST);
}

/// The realistic restart: the host's WebSocket closes (the relay tells the guest), the new
/// application connects again within the relay's 30 s (the relay tells the guest it is back).
///
/// Expected (docs/arena.md): the guest takes the new host's `State` and the room goes on.
/// Without the fix: after `MemberResumed` the guest waits for a `State` with a `host_seq` above its old one
/// (or equal to it). The new host counts from 1, so its `State`s are ignored; the `Beat` is
/// ignored too while `awaiting_sync` is set. After 5 s + 5 s the guest closes with `HostLost`;
/// the new host keeps seat 2 as connected.
#[test]
fn restart_with_relay_events_keeps_the_room() {
    let mut net = after_one_round();
    let old_seq = net.snapshot(GUEST).room.host_seq;
    net.disconnect(HOST);
    net.advance_secs(3);
    replace_host(&mut net);
    net.resume(HOST);
    net.set_scene(HOST, bmz_arena_proto::Scene::Select);
    net.advance_secs(20);
    let host = net.snapshot(HOST).room;
    let guest = net.snapshot(GUEST).room;
    assert!(host.host_seq < old_seq, "precondition: the new host counts from 0");
    assert!(!closed(&net, GUEST), "the guest closed the room after the host restarted");
    assert_eq!(guest.session_id, host.session_id, "the guest did not take the new host's state");
}

/// The restart the relay does not report (only the `Beat` shows it).
///
/// Expected: the room goes on and a new round can be played.
/// Without the fix: the guest takes the new `State` through the `Beat`, but it never sends `Hello` again.
/// The new host has `caps_ok = false` for seat 2 (a seat from `SessionConfig.members` starts
/// so), seat 2 is not eligible, and every proposal is refused with `not_enough_players` for good.
#[test]
fn silent_restart_lets_the_room_play_again() {
    let mut net = after_one_round();
    replace_host(&mut net);
    net.settle();
    net.set_scene(HOST, bmz_arena_proto::Scene::Select);
    net.advance_secs(12);
    assert_eq!(
        net.snapshot(GUEST).room.session_id,
        net.snapshot(HOST).room.session_id,
        "the guest did not take the new host's state"
    );
    let caps = net.snapshot(HOST).room.seats.iter().find(|s| s.seat == GUEST).map(|s| s.caps_ok);
    assert_eq!(caps, Some(true), "the new host never learnt the guest's caps (no new Hello)");
    assert_eq!(net.propose(HOST, true), Ok(()));
}

/// Attempt ids start at 1 again in the restarted host, and the guest remembers the ids it saw
/// before (`mem.queried`, `notified`).
///
/// Expected: the first proposal after the restart is asked to the guest's player (`QueryChart`)
/// and the round finishes with a `RoundFinished` on the guest.
/// Without the fix: the new attempt has the id the guest already queried (1), so no `QueryChart` is
/// emitted, no `Have` is sent, and the host withdraws the proposal after 10 s with
/// `chart_not_found` for seat 2. (Even if that passed, `notified == Some(1)` would swallow the
/// `RoundFinished` of the new attempt 1.)
#[test]
fn attempt_ids_after_a_restart_do_not_collide_with_old_ones() {
    let mut net = after_one_round();
    let old_attempt = net.snapshot(GUEST).room.history.len();
    assert_eq!(old_attempt, 1);
    replace_host(&mut net);
    net.settle();
    net.set_scene(HOST, bmz_arena_proto::Scene::Select);
    net.advance_secs(12);
    // Work around the missing `Hello` of the test above so that this test looks at the ids only.
    let hello = net.sent(GUEST, "hello").first().map(|m| (*m).clone()).expect("a hello");
    net.inject(HOST, GUEST, hello);
    let queried_before = net.count_events(GUEST, |e| matches!(e, ArenaEvent::QueryChart { .. }));
    assert_eq!(net.propose(HOST, true), Ok(()));
    let attempt = net.attempt_id();
    net.advance_secs(1);
    let queried = net.count_events(GUEST, |e| matches!(e, ArenaEvent::QueryChart { .. }));
    let phase_1s = net.phase();
    net.advance_secs(11);
    let notice = net.snapshot(HOST).room.notice;
    assert_eq!(
        queried,
        queried_before + 1,
        "the guest's player was not asked for the chart of {attempt:?} (phase after 1 s: \
         {phase_1s:?}; after 12 s: {:?}, notice {notice:?})",
        net.phase()
    );
}

/// The guest's `host_seq` equals the restarted host's `host_seq` when the `Beat` comes.
///
/// Expected: the guest takes the new host's state (the session differs).
/// Without the fix: `member_on_state` takes a `State` of another session after a `Beat` only when its
/// `host_seq` differs from the guest's (`state.host_seq != self.room.host_seq`). With equal
/// numbers the guest ignores the new room for good: every `Beat` causes a `Sync`, every answer is
/// ignored (a `Sync`/`State` pair every 5 s forever).
#[test]
fn restart_with_an_equal_host_seq_is_taken() {
    let mut net = after_one_round();
    let target = net.snapshot(GUEST).room.host_seq;
    replace_host(&mut net);
    // The guest does not see the new host's broadcasts until the numbers meet.
    net.drop_all_between(HOST, GUEST, "state");
    net.settle();
    let mut scene = bmz_arena_proto::Scene::Select;
    for _ in 0..1000 {
        if net.snapshot(HOST).room.host_seq >= target {
            break;
        }
        scene = if scene == bmz_arena_proto::Scene::Select {
            bmz_arena_proto::Scene::Other
        } else {
            bmz_arena_proto::Scene::Select
        };
        net.set_scene(HOST, scene);
    }
    assert_eq!(net.snapshot(HOST).room.host_seq, target, "precondition: equal host_seq");
    net.clear_drops();
    let syncs_before = net.sent(GUEST, "sync").len();
    net.advance_secs(60);
    let syncs = net.sent(GUEST, "sync").len() - syncs_before;
    assert_eq!(
        net.snapshot(GUEST).room.session_id,
        net.snapshot(HOST).room.session_id,
        "the guest kept the old room ({syncs} Sync sent in 60 s, each answer ignored)"
    );
}

/// The `Beat` does not cause traffic in a quiet room (no `Sync`, `Status` or `State` storm).
#[test]
fn a_quiet_room_only_beats() {
    let mut net = Net::duel();
    let before = net.log.len();
    net.advance(Duration::from_secs(600));
    let kinds: Vec<String> = net.log[before..].iter().map(|(_, _, m)| kind_of(m)).collect();
    let other: Vec<&String> = kinds.iter().filter(|k| *k != "beat").collect();
    assert!(other.is_empty(), "traffic besides beats: {other:?}");
    let beats = kinds.len();
    assert!((115..=125).contains(&beats), "beats in 10 min: {beats}");
    assert_eq!(net.phase(), Phase::Idle);
}
