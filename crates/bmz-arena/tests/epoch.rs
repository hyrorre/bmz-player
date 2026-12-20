//! `epoch`, host and member application restarts, and states that were asked for.
//!
//! Every test asserts what the design (PR #321, section 9) or docs/arena.md asks for. Tests that
//! start with `holds_` check what held from the start.

mod common;

use std::time::Duration;

use bmz_arena::{ArenaCommand, ArenaEvent, Member, Session, SessionConfig, Timeouts};
use bmz_arena_proto::{
    Outcome, PeerMessage, Phase, RoomId, RoomRules, RoomSettings, RoomState, Scene, Seat,
};
use common::*;

fn config(seat: Seat) -> SessionConfig {
    let other = if seat == HOST { GUEST } else { HOST };
    SessionConfig {
        generation: 2,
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

/// The id source of `common::ids(seed)`.
fn ids_from(seed: u64) -> bmz_arena::IdSource {
    let mut n = seed;
    Box::new(move || {
        n += 1;
        n.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    })
}

fn closed(net: &Net, seat: Seat) -> bool {
    net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. })) > 0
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

fn last_host_state(net: &Net) -> RoomState {
    net.log
        .iter()
        .rev()
        .find_map(|(from, _, m)| match m {
            PeerMessage::State(s) if *from == HOST => Some(s.clone()),
            _ => None,
        })
        .expect("a state of the host")
}

/// Restarts an application: link down (the relay reports it), a new `Session`, link up.
fn restart(net: &mut Net, seat: Seat, ids_seed: u64, away: u64) {
    net.disconnect(seat);
    net.advance_secs(away);
    let now = net.now;
    let node = net.node_mut(seat);
    node.session = Session::new(config(seat), ids_from(ids_seed), now);
    node.sim = SimPlayer::new(seat);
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

// ---------------------------------------------------------------------------------------------
// Old states of the old host
// ---------------------------------------------------------------------------------------------

/// A `State` of the host before its restart (old `epoch`) arrives late, after the guest took
/// the new host's state, while a round of the new host is being played. Nobody asked for it
/// and no `Beat` announced it, but `mem.expected` is `None` after the adoption, so
/// `member_on_state` takes it (`expected.is_none_or(..)`): the guest goes back to the old room,
/// `member_forget_old_host` drops the running flow (`local_close`) and sends `Hello`; the host's
/// answer brings the guest back to the new room at once, but the flow is gone, so the guest's
/// `Result` and judges are never sent. The new host voids the round (`result_missing`) although
/// both played to the end.
///
/// Expected: a state of another `epoch` that nobody asked for and no `Beat` announced is ignored.
/// (Out of order only: the old and the new link of the host are two connections of the relay.)
#[test]
fn a_late_state_of_the_old_host_is_ignored_during_a_play() {
    let mut net = after_one_round();
    let old = last_host_state(&net);
    restart(&mut net, HOST, 7_000, 3);
    net.advance_secs(6);
    assert_ne!(net.snapshot(GUEST).room.epoch, old.epoch, "precondition: the new epoch");
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net.inject(GUEST, HOST, PeerMessage::State(old.clone()));
    let shown = net.snapshot(GUEST).room.epoch;
    net.advance_secs(40);
    assert_ne!(shown, old.epoch, "the guest went back to the old host's room");
    let host = outcomes(&net, HOST);
    assert!(matches!(host.last(), Some(Outcome::Decided { .. })), "host: {host:?}");
}

/// The same while the guest waits for the answer to its `Sync` after its own reconnection: an
/// old-epoch `State` is taken as "the state that was asked for" (`synced`), the guest ends its
/// resynchronisation on the old room (`awaiting_sync = false`, `reconnecting = false`).
#[test]
fn a_late_state_of_the_old_host_is_not_the_answer_to_a_sync() {
    let mut net = after_one_round();
    let old = last_host_state(&net);
    restart(&mut net, HOST, 7_000, 3);
    net.advance_secs(6);
    net.disconnect(GUEST);
    net.advance_secs(1);
    net.hold_between(HOST, GUEST, "state");
    net.resume(GUEST);
    net.inject(GUEST, HOST, PeerMessage::State(old.clone()));
    let shown = net.snapshot(GUEST).room.epoch;
    net.release_held();
    assert_ne!(shown, old.epoch, "the old host's state was taken as the answer to the Sync");
}

/// Holds: a delayed answer of the same host to an earlier `Sync` (lower `host_seq`) is not
/// taken after a newer state.
#[test]
fn holds_a_delayed_older_answer_is_not_taken() {
    let mut net = Net::duel();
    let older = last_host_state(&net);
    net.input(GUEST, bmz_arena::Input::Command(ArenaCommand::Sync));
    net.set_scene(HOST, Scene::Other);
    net.set_scene(HOST, Scene::Select);
    let newer = net.snapshot(GUEST).room;
    net.inject(GUEST, HOST, PeerMessage::State(older));
    assert_eq!(net.snapshot(GUEST).room, newer);
}

// ---------------------------------------------------------------------------------------------
// epoch collisions
// ---------------------------------------------------------------------------------------------

/// The restarted host gets the same id source as before (docs/arena.md: "同じ入力列からは同じ出力列
/// が得られます"; nothing asks for an unpredictable `IdSource`). `epoch` and `session_id` are the
/// old ones, `host_seq` counts from 1: the guest ignores every state of the new host (lower
/// `host_seq`, same `epoch`), and after 30 s of `Sync`s closes the room (`HostLost`).
///
/// Expected: the room goes on. `epoch` mixes `SessionConfig.generation` (new per start) into the
/// id, so a repeating `IdSource` is not enough to make two starts look alike.
#[test]
fn a_restart_with_the_same_id_source_keeps_the_room() {
    let mut net = after_one_round();
    let old = net.snapshot(GUEST).room;
    restart(&mut net, HOST, u64::from(HOST) * 100, 3);
    net.advance_secs(40);
    assert_ne!(net.snapshot(HOST).room.epoch, old.epoch, "the generation is mixed into the epoch");
    assert!(!closed(&net, GUEST), "the guest closed the room");
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
}

// ---------------------------------------------------------------------------------------------
// Restarts during a round
// ---------------------------------------------------------------------------------------------

/// The host application restarts during a play. The new host knows nothing of the round. The
/// guest takes the new state and drops the old flow (`local_close`), but a started play gets no
/// event: no `RoundFinished`, no `AbortStart`, its `Result` is never sent. The guest's player
/// keeps playing a round that has silently disappeared.
///
/// Expected (section 9, "結果を確定できない通信障害 … 未確定の試合は無効"): the guest's player is
/// told that the round is void.
#[test]
fn a_host_restart_during_a_play_ends_the_guests_round() {
    let mut net = Net::duel();
    net.sim(HOST).song = Duration::from_secs(60);
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    restart(&mut net, HOST, 7_000, 3);
    net.advance_secs(80);
    let guest = outcomes(&net, GUEST);
    assert!(
        matches!(guest.last(), Some(Outcome::Void { .. })),
        "the guest's player was not told how the round ended: {guest:?}"
    );
}

/// Holds: the host application restarts while the guest holds a loaded chart: the guest's
/// player is told to drop it, and nothing is left waiting.
#[test]
fn holds_a_host_restart_during_loading_frees_the_guest() {
    let mut net = Net::duel();
    net.sim(HOST).load = Load::Never;
    net.start_round();
    net.advance_secs(2);
    restart(&mut net, HOST, 7_000, 3);
    net.advance_secs(30);
    net.assert_quiescent();
}

/// Two restarts of the host in a row, the second one before the guest got the first one's
/// state; then a round.
#[test]
fn holds_two_restarts_in_a_row() {
    let mut net = after_one_round();
    net.hold_between(HOST, GUEST, "state");
    restart(&mut net, HOST, 7_000, 2);
    restart(&mut net, HOST, 8_000, 2);
    net.release_held();
    net.advance_secs(12);
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
    net.start_round();
    net.advance_secs(30);
    assert!(matches!(outcomes(&net, GUEST).last(), Some(Outcome::Decided { .. })));
    assert_eq!(outcomes(&net, GUEST).last(), outcomes(&net, HOST).last());
}

// ---------------------------------------------------------------------------------------------
// The member application restarts
// ---------------------------------------------------------------------------------------------

/// The guest's application restarts during a play and comes back to seat 2 within 15 s. Its
/// play is gone (a new application cannot continue it).
///
/// Design section 9: "演奏中の復帰には…一時的な再接続用IDも照合し、引き継ぎが成立したときだけ…
/// 結び直します" and "片側だけが復帰できず、進行を確定できる場合は切断した側の棄権負け".
/// Expected: the guest forfeits; the host, who finished, wins.
/// Without the fix: the relay's `MemberResumed` makes the host treat seat 2 as back in the same play; the
/// new guest session never says otherwise. The host waits for the result until the chart's end
/// plus 15 s and voids the round (`result_missing`).
#[test]
fn a_member_restart_during_a_play_is_a_forfeit() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    restart(&mut net, GUEST, 9_000, 2);
    net.advance_secs(40);
    let host = outcomes(&net, HOST);
    assert_eq!(
        host.last(),
        Some(&Outcome::Decided { winner: Some(HOST), forfeits: vec![GUEST] }),
        "host: {host:?}"
    );
}

/// The guest's application restarts while the start is loading: the attempt is aborted at
/// once, the new guest confirms the abort, nothing waits.
#[test]
fn holds_a_member_restart_during_loading() {
    let mut net = Net::duel();
    net.sim(HOST).load = Load::Never;
    net.start_round();
    net.advance_secs(2);
    restart(&mut net, GUEST, 9_000, 2);
    net.advance_secs(30);
    net.assert_quiescent();
}

/// The guest's application restarts on the select screen; a round works afterwards and the
/// quiet room only beats (no `Hello`/`Status`/`Sync` loop).
///
/// Without the fix: the quiet part holds, but the new guest numbers its requests from 1 again and the
/// host still keeps the old application's request log for seat 2 (`seat_reqs`, 32 entries,
/// cleared only by `MemberJoined`). The guest's first proposal reuses id 1 with another content
/// and is refused with `duplicate_request`; a request equal to an old one would get the old
/// answer without being executed. Design section 7: request ids are "接続・送信方向ごとに発行 …
/// 再接続前の応答は採用しない".
#[test]
fn a_member_restart_in_select_then_a_round() {
    let mut net = after_one_round();
    restart(&mut net, GUEST, 9_000, 2);
    net.advance_secs(6);
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
    let before = net.log.len();
    net.advance_secs(300);
    let kinds: Vec<String> = net.log[before..].iter().map(|(_, _, m)| kind_of(m)).collect();
    assert!(kinds.iter().all(|k| k == "beat"), "{kinds:?}");
    let picker = net.snapshot(HOST).room.picker;
    net.decide(picker).expect("propose");
    let other = if picker == HOST { GUEST } else { HOST };
    net.decide(other).expect("accept");
    net.advance_secs(30);
    assert!(matches!(outcomes(&net, HOST).last(), Some(Outcome::Decided { .. })));
}

/// After a host restart the quiet room only beats.
#[test]
fn holds_quiet_room_after_a_restart_only_beats() {
    let mut net = after_one_round();
    restart(&mut net, HOST, 7_000, 3);
    net.advance_secs(12);
    let before = net.log.len();
    net.advance_secs(300);
    let kinds: Vec<String> = net.log[before..].iter().map(|(_, _, m)| kind_of(m)).collect();
    assert!(kinds.iter().all(|k| k == "beat"), "{kinds:?}");
}
