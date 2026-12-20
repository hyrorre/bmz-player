//! What the new mechanisms (Beat, resends, deadlines, holding early messages) do by themselves,
//! and section 9 of the design: the member waits for the host 30 s from when it dropped.
//!
//! Tests that start with `holds_` check what held from the start.

mod common;

use std::time::Duration;

use bmz_arena::{Action, ArenaEvent};
use bmz_arena_proto::{ErrorCode, Outcome, PeerMessage, Phase, Scene, SeatLink};
use common::*;

fn link(net: &Net, seat: u8) -> SeatLink {
    net.snapshot(HOST).room.seats.iter().find(|s| s.seat == seat).expect("seat").link
}

fn closed(net: &Net, seat: u8) -> bool {
    net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. })) > 0
}

fn round_outcomes(net: &Net, seat: u8) -> Vec<Outcome> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Section 9: the member closes after 30 s without the host
// ---------------------------------------------------------------------------------------------

/// The host's link drops during a play and never comes back; the guest's own link is fine.
///
/// Design section 9 (ホスト切断時): "ほかの端末はホストに代わって勝敗を確定しません。30秒以内に
/// 進行を復元できなければ未確定の試合を無効にして閉室します。" and (中継全体の障害…) "未確定の試合は
/// 無効". The host itself closes with `Void { disconnected }` at 30 s.
/// Expected: the guest also ends the undecided round as void (and tells its player).
/// Without the fix: the guest closes with the attempt left undecided and no `RoundFinished`, so the two
/// players are told different things (host: void, guest: nothing) and the guest's player never
/// gets the end of the round it is playing.
#[test]
fn guest_voids_the_undecided_round_when_the_host_is_gone() {
    let mut net = Net::duel();
    net.sim(HOST).song = Duration::from_secs(60);
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net.disconnect(HOST);
    net.advance_secs(40);
    assert!(closed(&net, GUEST), "precondition: the guest closed");
    assert!(closed(&net, HOST), "precondition: the host closed");
    let host = round_outcomes(&net, HOST);
    let guest = round_outcomes(&net, GUEST);
    assert!(matches!(host.last(), Some(Outcome::Void { .. })), "host: {host:?}");
    assert_eq!(guest, host, "the guest's player was not told the round is void");
}

/// Holds: the guest's own link drops during a play for more than 15 s; the host decides the
/// guest's forfeit, and the guest that closes after 30 s does not announce anything else.
#[test]
fn holds_member_own_outage_does_not_contradict_the_host() {
    let mut net = Net::duel();
    net.sim(HOST).song = Duration::from_secs(60);
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(1);
    net.disconnect(GUEST);
    net.advance_secs(90);
    let host = round_outcomes(&net, HOST);
    assert!(matches!(host.last(), Some(Outcome::Decided { .. })), "host: {host:?}");
    for outcome in round_outcomes(&net, GUEST) {
        assert_eq!(Some(&outcome), host.last());
    }
}

// ---------------------------------------------------------------------------------------------
// Failed: giving up by itself
// ---------------------------------------------------------------------------------------------

/// The guest's load fails and its `StartFailed` is lost. The guest gives up after
/// `abort_confirm` (5 s), drops its reservation and sends `Sync`.
///
/// Expected (section 9 "開始・中止・結果には専用の送信枠と応答・再送"): the host learns of the
/// failure (a resend, or the guest's answer to the state that still shows it loading) and aborts
/// within a few seconds.
/// Without the fix: the `StartFailed` is sent once. The guest's `Sync` gets a `State` that still shows the
/// guest `loading`; the guest does nothing with it. The host waits for the load limit (60 s)
/// with its own player held on the DECIDE screen.
#[test]
fn a_lost_start_failed_is_not_waited_for_a_minute() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Fail(ErrorCode::LoadFailed);
    net.drop_next(GUEST, HOST, "start_failed");
    net.start_round();
    net.advance_secs(15);
    assert_ne!(
        net.phase(),
        Phase::Starting,
        "the host still waits for the guest's load 15 s after the guest gave up"
    );
}

/// Holds: the host's `Abort` reaches the guest only after the guest gave up by itself
/// (`Failed { reserved }` deadline): the player is told to drop the reservation once, the late
/// `Abort` is confirmed, and nothing is left.
#[test]
fn holds_late_abort_after_giving_up_is_harmless() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Fail(ErrorCode::LoadFailed);
    net.delay(HOST, GUEST, "abort", Duration::from_secs(7));
    net.start_round();
    net.advance_secs(30);
    let aborts = net.count_events(GUEST, |e| matches!(e, ArenaEvent::AbortStart { .. }));
    assert_eq!(aborts, 1);
    net.assert_quiescent();
    assert_eq!(link(&net, GUEST), SeatLink::Connected);
}

// ---------------------------------------------------------------------------------------------
// Abort resends to an unconfirmed seat
// ---------------------------------------------------------------------------------------------

/// The guest's player never confirms the abort (`start_cancelled`). The host marks seat 2
/// `Unconfirmed` and resends the `Abort` with every `Beat`.
///
/// Design section 9: "中止確認が届かない → 期限でその端末を未接続扱いにする。古い予約の解消を
/// 再同期で確認するまで再参加させない".
/// Expected: seat 2 stays unconfirmed while its player still holds the reservation.
/// Without the fix: after the guest's own wait for `start_cancelled` ends (`late_cancel`), the resent
/// `Abort` finds no flow and is answered with `Aborted` at once, so the host marks seat 2
/// connected again although the player never confirmed. (The guest still refuses to decide
/// because of `late_cancel`, so the host can propose and the guest cannot accept.)
#[test]
fn an_unconfirmed_seat_is_not_confirmed_by_the_beat_resend() {
    let mut net = Net::duel();
    net.sim(GUEST).ack_cancel = false;
    net.sim(HOST).on_prepare = Resp::Reject(ErrorCode::NotInSelect);
    net.start_round();
    net.advance_secs(6);
    assert_eq!(link(&net, GUEST), SeatLink::Unconfirmed, "precondition");
    net.advance_secs(30);
    let cancelled = net
        .node(GUEST)
        .peers_sent
        .iter()
        .filter(|(_, m)| matches!(m, PeerMessage::Aborted { .. }))
        .count();
    assert_eq!(
        link(&net, GUEST),
        SeatLink::Unconfirmed,
        "seat 2 was confirmed ({cancelled} Aborted sent) although its player never sent \
         start_cancelled"
    );
}

// ---------------------------------------------------------------------------------------------
// Holding early messages
// ---------------------------------------------------------------------------------------------

/// The `Prepare` overtakes the `State` that shows the guest ready (held), and a copy of the same
/// `Prepare` arrives while the first one is held.
///
/// Expected: the copy is ignored like any duplicate, and the start goes on.
/// Without the fix: `prepare_with` keeps only one early `Prepare`; the copy finds the slot taken and is
/// answered with `StartFailed { wrong_attempt }`, and the host aborts the attempt.
#[test]
fn a_duplicate_of_a_held_prepare_does_not_abort() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    let attempt_id = net.attempt_id().expect("attempt");
    net.hold_between(HOST, GUEST, "state");
    net.act_nowait(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options()) });
    net.settle();
    let prepare = net.sent(HOST, "prepare").last().map(|m| (*m).clone()).expect("a prepare");
    net.inject(GUEST, HOST, prepare);
    net.release_held();
    net.advance_secs(20);
    assert!(net.aborts().is_empty(), "aborted: {:?}", net.aborts());
}

/// A `State` of the previous match (another `session_id`, lower `host_seq`) arrives late, right
/// after a `Beat` made the guest ask for the state (`resync`).
///
/// Expected: an older `State` is never taken.
/// Without the fix: with `resync` set, `member_on_state` takes any `State` of another session whose
/// `host_seq` differs, older ones included; the guest shows the previous match until the answer
/// to its `Sync` arrives. Only with delivery out of order (a relay with separate lanes).
#[test]
fn an_old_state_of_the_previous_match_is_not_taken_after_a_beat() {
    let mut options_ = NetOptions::default();
    options_.settings.rounds = 1;
    let mut net = Net::duel_with(options_);
    net.start_round();
    net.advance_secs(30);
    let old = net
        .log
        .iter()
        .rev()
        .find_map(|(from, _, m)| match m {
            PeerMessage::State(s) if *from == HOST => Some(s.clone()),
            _ => None,
        })
        .expect("a state");
    net.next_round().expect("next round (a new match)");
    let new = net.snapshot(GUEST).room;
    assert_ne!(new.session_id, old.session_id, "precondition: a new match");
    net.hold_between(HOST, GUEST, "state");
    net.inject(
        GUEST,
        HOST,
        PeerMessage::Beat {
            host_seq: new.host_seq + 1,
            session_id: new.session_id.clone(),
            epoch: new.epoch,
        },
    );
    let mut stale = old.clone();
    stale.host_seq = old.host_seq.saturating_sub(1);
    net.inject(GUEST, HOST, PeerMessage::State(stale));
    let shown = net.snapshot(GUEST).room;
    net.release_held();
    assert_eq!(shown.session_id, new.session_id, "the guest went back to the previous match");
}

// ---------------------------------------------------------------------------------------------
// Regressions
// ---------------------------------------------------------------------------------------------

/// Holds: duplicates of every start message are harmless (again, with the new resends).
#[test]
fn holds_duplicated_start_messages_are_harmless() {
    let mut net = Net::duel();
    net.start_round();
    let attempt_id = net.attempt_id().expect("attempt");
    for kind in ["prepare", "load", "release"] {
        let m = net.sent(HOST, kind).last().map(|m| (*m).clone());
        if let Some(m) = m {
            net.inject(GUEST, HOST, m);
        }
    }
    net.advance_secs(1);
    for kind in ["prepare", "load", "release"] {
        let m = net.sent(HOST, kind).last().map(|m| (*m).clone());
        if let Some(m) = m {
            net.inject(GUEST, HOST, m);
        }
    }
    assert_eq!(net.attempt_id(), Some(attempt_id));
    net.advance_secs(30);
    assert!(matches!(
        net.snapshot(GUEST).room.attempt.and_then(|a| a.outcome),
        Some(Outcome::Decided { .. })
    ));
    assert_eq!(net.release_starts(GUEST), 1);
    assert_eq!(net.start_charts(GUEST), 1);
}

/// Holds: the cancel pressed while the proposal waits for its answer is sent once and only
/// after the proposal was accepted, also when the answer comes through a `Beat`.
#[test]
fn holds_queued_cancel_after_a_lost_answer() {
    let mut net2 = Net::duel();
    net2.set_scene(GUEST, Scene::Select);
    net2.propose(HOST, false).expect("propose");
    let attempt_id = net2.attempt_id().expect("attempt");
    net2.drop_next(HOST, GUEST, "action_result");
    net2.drop_next(HOST, GUEST, "state");
    let ready =
        net2.act_nowait(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options()) });
    let back = net2.act_nowait(GUEST, Action::Ready { attempt_id, ready: false, options: None });
    net2.advance_secs(12);
    assert_eq!(net2.result(GUEST, ready), Some(Ok(())));
    assert_eq!(net2.result(GUEST, back), Some(Ok(())));
    assert_eq!(net2.sent(GUEST, "ready").len(), 2);
    assert!(!net2.snapshot(HOST).room.seats.iter().any(|s| s.seat == GUEST && s.ready));
}

// ---------------------------------------------------------------------------------------------
// The 30 s of the host shortened by the member's own reconnection
// ---------------------------------------------------------------------------------------------

/// Found by the fuzz. The host
/// drops; while the relay keeps the room for it (30 s), the guest's own link drops and comes
/// back. The relay's `ConnectionResumed { connected: [] }` says the host is still away.
///
/// Expected (section 9, "ホスト切断時は中継が部屋を30秒間保持し、復帰を待ちます"): the guest keeps
/// waiting for the host until 30 s after the host dropped; the host is back at 15 s and the room
/// goes on.
/// Without the fix: `member_on_connection_resumed` ignores `connected` and replaces the host's 30 s with
/// the 5 s resync (+ one more `Sync`). The `Sync`s go to a host that is not there, and the guest
/// closes with `HostLost` 10 s after its own reconnection, while the host is still within its
/// 30 s. The host then loses the guest (`MemberLeft` in a real relay).
#[test]
fn own_reconnection_does_not_shorten_the_hosts_30_s() {
    let mut net = Net::duel();
    net.disconnect(HOST);
    net.advance_secs(2);
    net.disconnect(GUEST);
    net.advance_secs(1);
    net.resume(GUEST);
    net.advance_secs(12);
    net.resume(HOST);
    net.advance_secs(10);
    assert!(!closed(&net, GUEST), "the guest closed while the host was within its 30 s");
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
}
