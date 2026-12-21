//! Dropped connections: a seat may return to its play, the host may return to the room.

mod common;

use std::time::Duration;

use bmz_arena::ArenaEvent;
use bmz_arena_proto::{AttemptBody, Conn, ErrorCode, Outcome, PeerMessage, Phase, Scene, SeatLink};
use common::*;

fn outcome(net: &Net, seat: u8) -> Option<Outcome> {
    net.snapshot(seat).room.attempt.and_then(|a| a.outcome)
}

fn wins(net: &Net, seat: u8) -> u32 {
    net.snapshot(seat).room.scores.iter().map(|s| s.wins).sum()
}

fn link(net: &Net, seat: u8) -> SeatLink {
    net.snapshot(HOST).room.seats.iter().find(|s| s.seat == seat).expect("seat").link
}

fn playing() -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net
}

#[test]
fn guest_resumes_within_15s_and_the_round_counts() {
    let mut net = playing();
    net.disconnect(GUEST);
    net.advance(Duration::from_millis(14_900));
    net.resume(GUEST);
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Finished);
}

#[test]
fn guest_missing_past_15s_forfeits() {
    let mut net = playing();
    net.disconnect(GUEST);
    net.advance(Duration::from_millis(15_100));
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![GUEST] })
    );
    assert_eq!(net.node(HOST).sim.processed_notes, 200, "the host's play was not stopped");
    assert_eq!(net.count_events(HOST, |e| matches!(e, ArenaEvent::AbortStart { .. })), 0);
}

#[test]
fn disconnect_before_release_aborts_everyone() {
    let mut net = Net::duel();
    net.start_round();
    assert_eq!(net.phase(), Phase::Starting);
    net.disconnect(GUEST);
    // The guest drops its own wait by itself.
    assert!(net.node(GUEST).sim.is_clear());
    net.advance_secs(6);
    assert_eq!(net.phase(), Phase::Idle);
    assert_eq!(link(&net, GUEST), SeatLink::Unconfirmed);
    assert!(net.node(HOST).sim.is_clear());
    net.resume(GUEST);
    net.advance_secs(2);
    assert_eq!(link(&net, GUEST), SeatLink::Connected);
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0);
    net.advance_secs(30);
    net.assert_quiescent();
}

#[test]
fn host_resumes_within_15s() {
    let mut net = playing();
    net.disconnect(HOST);
    net.advance_secs(10);
    net.resume(HOST);
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Finished);
}

#[test]
fn host_back_between_15s_and_30s_forfeits() {
    let mut net = playing();
    net.disconnect(HOST);
    net.advance_secs(20);
    net.resume(HOST);
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(GUEST), forfeits: vec![HOST] })
    );
    assert_eq!(outcome(&net, GUEST), outcome(&net, HOST));
}

#[test]
fn everyone_disconnected_is_void() {
    let mut net = playing();
    net.disconnect(HOST);
    net.disconnect(GUEST);
    net.advance_secs(20);
    net.resume(HOST);
    net.advance_secs(30);
    assert!(matches!(outcome(&net, HOST), Some(Outcome::Void { .. })), "{:?}", outcome(&net, HOST));
    assert_eq!(wins(&net, HOST), 0);
}

#[test]
fn host_gone_for_30s_closes_the_room() {
    let mut net = playing();
    net.disconnect(HOST);
    net.advance_secs(31);
    // The relay closed the room for the guest; the host learns it when it tries to resume.
    net.resume(HOST);
    for seat in [HOST, GUEST] {
        assert!(
            net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. })) >= 1,
            "seat {seat} was told that the room is closed"
        );
        assert_eq!(wins(&net, seat), 0);
        assert!(!matches!(outcome(&net, seat), Some(Outcome::Decided { .. })));
    }
}

#[test]
fn disconnect_after_the_result_keeps_the_outcome() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    let before = net.snapshot(HOST).room;
    net.disconnect(GUEST);
    net.advance_secs(5);
    net.resume(GUEST);
    net.advance_secs(30);
    let after = net.snapshot(HOST).room;
    assert_eq!(after.attempt.and_then(|a| a.outcome), before.attempt.and_then(|a| a.outcome));
    assert_eq!(after.scores, before.scores);
    assert_eq!(after.draws, before.draws);
    assert_eq!(after.history.len(), 1);
    assert_eq!(net.round_finished(GUEST), 1);
}

#[test]
fn next_round_is_applied_once() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("first");
    assert_eq!(net.next_round(), Err(ErrorCode::WrongPhase));
    assert_eq!(net.snapshot(HOST).room.round, 2);

    // Both seats go back to the select screen by themselves; a later NextRound changes nothing.
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    for seat in [HOST, GUEST] {
        net.set_scene(seat, Scene::Result);
        net.set_scene(seat, Scene::Select);
    }
    assert_eq!(net.snapshot(HOST).room.round, 2);
    assert_eq!(net.next_round(), Err(ErrorCode::WrongPhase));
    assert_eq!(net.snapshot(HOST).room.round, 2);
}

#[test]
fn lost_ready_is_not_restored_on_resume() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
    net.propose(GUEST, true).expect("propose");
    assert_eq!(net.phase(), Phase::Confirm);
    net.disconnect(GUEST);
    assert_eq!(net.phase(), Phase::Idle);
    let before = net.sent(GUEST, "ready").len() + net.sent(GUEST, "propose").len();
    net.advance_secs(3);
    net.resume(GUEST);
    net.advance_secs(3);
    assert_eq!(net.phase(), Phase::Idle);
    assert!(!net.snapshot(GUEST).locked);
    assert_eq!(net.sent(GUEST, "ready").len() + net.sent(GUEST, "propose").len(), before);
    assert!(net.snapshot(HOST).room.seats.iter().all(|s| !s.ready));
}

#[test]
fn messages_of_an_aborted_attempt_are_ignored() {
    let mut net = Net::duel();
    net.sim(HOST).report_status = false;
    net.sim(HOST).on_prepare = Resp::Reject(ErrorCode::NotInSelect);
    net.start_round();
    net.advance_secs(10);
    net.assert_quiescent();
    let old = net
        .log
        .iter()
        .find_map(|(_, _, m)| match m {
            PeerMessage::Attempt { attempt_id, body: AttemptBody::Prepare { .. } } => {
                Some(*attempt_id)
            }
            _ => None,
        })
        .expect("a Prepare");
    net.inject(GUEST, HOST, att(old, AttemptBody::Load));
    net.inject(GUEST, HOST, att(old, AttemptBody::Release { lead_ms: 1000 }));
    net.inject(HOST, GUEST, att(old, AttemptBody::Prepared));
    assert_eq!(net.start_charts(GUEST), 0);
    assert_eq!(net.release_starts(GUEST), 0);
    assert_eq!(net.start_charts(HOST), 0);
    net.advance_secs(30);
    net.assert_quiescent();
}

/// A `Load` that carries a `conn` the host no longer has is ignored; the same `Load` on the host's
/// real connection is taken.
#[test]
fn a_load_of_an_old_connection_is_ignored() {
    let mut net = Net::duel();
    net.hold_between(HOST, GUEST, "load");
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    let attempt_id = net.attempt_id().expect("attempt");
    net.inject_stale(GUEST, HOST, Conn(77), att(attempt_id, AttemptBody::Load));
    assert_eq!(net.start_charts(GUEST), 0, "the guest loaded on an old connection's order");
    net.release_held();
    assert_eq!(net.start_charts(GUEST), 1);
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
}

// ---------------------------------------------------------------------------------------------
// The relay cuts the delivery to a seat (a queue that overflowed)
// ---------------------------------------------------------------------------------------------

/// Supplement 1 (during a play). The relay cuts the delivery to the guest while it plays; the guest
/// reconnects 3 s later.
///
/// Expected: a normal result on both seats, one `RoundFinished` each.
fn overflow_during_a_play() {
    let mut net = playing();
    net.advance_secs(1);
    net.overflow(GUEST);
    net.advance_secs(3);
    net.resume(GUEST);
    net.advance_secs(60);
    for seat in [HOST, GUEST] {
        assert_eq!(
            outcome(&net, seat),
            Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] }),
            "seat {seat}"
        );
        assert_eq!(net.round_finished(seat), 1, "seat {seat}");
    }
}

/// Supplement 1 (`Loading`). The cut comes while the guest loads: everyone is aborted, and the
/// guest can propose or accept again afterwards.
fn overflow_while_loading() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Complete(Duration::from_secs(10));
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    net.overflow(GUEST);
    net.advance_secs(3);
    net.resume(GUEST);
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Idle, "the attempt was aborted for everyone");
    net.assert_quiescent();
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
    net.sim(GUEST).load = Load::Complete(Duration::from_millis(100));
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    assert_eq!(net.round_finished(HOST), 1);
    assert_eq!(net.round_finished(GUEST), 1);
}

/// Supplement 1 (`Finished`). The cut comes right after the host decided, while the note that
/// tells the guest how the round ended is still on its way.
///
/// Expected: the guest gets the `RoundFinished` once, with the host's content.
fn overflow_when_finished() {
    let mut net = playing();
    for _ in 0..1000 {
        if net.phase() == Phase::Finished {
            break;
        }
        net.advance_ms(100);
    }
    assert_eq!(net.phase(), Phase::Finished);
    net.overflow(GUEST);
    net.advance_secs(3);
    net.resume(GUEST);
    net.advance_secs(20);
    assert_eq!(net.round_finished(HOST), 1);
    assert_eq!(net.round_finished(GUEST), 1);
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
}

/// Supplement 1: a seat the relay cut resyncs, whatever the room was doing.
#[test]
fn s1_a_relay_overflow_cut_resyncs() {
    overflow_during_a_play();
    overflow_while_loading();
    overflow_when_finished();
}

// ---------------------------------------------------------------------------------------------
// Review 3, point 4: an outage the host did not see the end of
// ---------------------------------------------------------------------------------------------

fn decided(winner: Option<u8>, forfeits: Vec<u8>) -> Outcome {
    Outcome::Decided { winner, forfeits }
}

/// A 60 second play, host 300 and guest 200. Returns when both play (time 0 is a little ahead).
fn long_play() -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(60);
    }
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net
}

fn assert_outcome_on_both(net: &Net, expected: &Outcome) {
    for seat in [HOST, GUEST] {
        assert_eq!(net.round_outcomes(seat), vec![expected.clone()], "seat {seat}");
    }
}

/// The guest was away for 16 s and was back while the host was cut: the host cannot have seen the
/// 15 s pass, the relay's record says it did. The guest forfeits.
#[test]
fn q4_a_16s_outage_that_ended_while_the_host_was_cut_forfeits_the_guest() {
    let mut net = long_play();
    net.disconnect(GUEST);
    net.advance_secs(12);
    net.disconnect(HOST);
    net.advance_secs(4);
    net.resume(GUEST);
    net.advance_secs(1);
    net.resume(HOST);
    net.advance_secs(120);
    assert_outcome_on_both(&net, &decided(Some(HOST), vec![GUEST]));
}

/// Both away for 16 s, the guest back first: no one is left to play, so the attempt is void.
#[test]
fn q4_both_away_for_16s_is_void_when_the_guest_is_back_first() {
    let mut net = long_play();
    let room = net.snapshot(HOST).room;
    let (round, picker) = (room.round, room.picker);
    let first = net.attempt_id().expect("attempt");
    net.disconnect(GUEST);
    net.advance_secs(1);
    net.disconnect(HOST);
    net.advance_secs(15);
    net.resume(GUEST);
    net.advance_secs(1);
    net.resume(HOST);
    net.advance_secs(120);
    for seat in [HOST, GUEST] {
        let outcomes = net.round_outcomes(seat);
        assert_eq!(outcomes.len(), 1, "seat {seat}: {outcomes:?}");
        let Outcome::Void { reason } = &outcomes[0] else { panic!("seat {seat}: {outcomes:?}") };
        assert_eq!((reason.code, reason.seat), (ErrorCode::Disconnected, None), "seat {seat}");
    }
    net.assert_void_and_nothing_consumed(round, picker, first);
}

/// A short outage after the long one does not hide it: each ended outage is its own entry.
#[test]
fn q4_a_long_outage_is_not_hidden_by_a_short_one_after_it() {
    let mut net = long_play();
    net.disconnect(GUEST);
    net.advance_secs(10);
    net.disconnect(HOST);
    net.advance_secs(6);
    net.resume(GUEST);
    net.advance_secs(1);
    net.disconnect(GUEST);
    net.advance_secs(1);
    net.resume(GUEST);
    net.advance_secs(1);
    net.resume(HOST);
    net.advance_secs(120);
    assert_outcome_on_both(&net, &decided(Some(HOST), vec![GUEST]));
}

/// An outage of an attempt before this one is not counted again when the host is cut later: the
/// host saw it end, and it is judged by what it saw.
#[test]
fn q4_an_outage_of_an_earlier_attempt_is_not_counted() {
    let mut net = long_play();
    net.disconnect(GUEST);
    net.advance_secs(16);
    net.resume(GUEST);
    net.advance_secs(80);
    assert_eq!(net.round_outcomes(HOST), vec![decided(Some(HOST), vec![GUEST])]);
    net.next_round().expect("next round");
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net.disconnect(HOST);
    net.advance_secs(3);
    net.resume(HOST);
    net.advance_secs(120);
    for seat in [HOST, GUEST] {
        assert_eq!(
            net.round_outcomes(seat),
            vec![decided(Some(HOST), vec![GUEST]), decided(Some(HOST), vec![])],
            "seat {seat}"
        );
        assert_eq!(net.round_finished(seat), 2);
    }
}

/// An outage the host saw end itself is not counted again after a later cut.
#[test]
fn q4_an_outage_the_host_saw_end_is_not_counted_again() {
    let mut net = long_play();
    net.disconnect(GUEST);
    net.advance_secs(5);
    net.resume(GUEST);
    net.advance_secs(2);
    net.disconnect(HOST);
    net.advance_secs(3);
    net.resume(HOST);
    net.advance_secs(120);
    assert_outcome_on_both(&net, &decided(Some(HOST), vec![]));
}

/// The outage is still running when the host is back: it counts from its start (the relay's
/// `down_ms`), so the guest lapses at once.
#[test]
fn q4_an_outage_still_running_when_the_host_is_back_counts_from_its_start() {
    let mut net = long_play();
    net.disconnect(GUEST);
    net.advance_secs(12);
    net.disconnect(HOST);
    net.advance_secs(5);
    net.resume(HOST);
    net.advance_ms(100);
    let guest = net.snapshot(HOST).room.seats.iter().find(|s| s.seat == GUEST).cloned();
    assert!(
        guest.is_some_and(|s| s.result.is_some_and(|r| r.forfeited)),
        "the guest lapsed as soon as the host was back"
    );
    net.advance_secs(120);
    assert_eq!(net.round_outcomes(HOST), vec![decided(Some(HOST), vec![GUEST])]);
}

// ---------------------------------------------------------------------------------------------
// Review 3, section 7: the deadlines wait while the host is cut
// ---------------------------------------------------------------------------------------------

/// The start confirmation (10 s) does not run while the host is cut: a guest whose start comes
/// late (8 s after its release) still counts when the host is back 12 s later, and its `Started`
/// is sent again with the reconnection.
#[test]
fn deadlines_wait_while_the_host_is_cut() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(GUEST).on_release = OnRelease::Delayed(Duration::from_secs(8));
    net.start_round();
    for _ in 0..600 {
        if net.release_starts(HOST) > 0 && net.release_starts(GUEST) > 0 {
            break;
        }
        net.advance_ms(50);
    }
    assert!(
        net.release_starts(HOST) > 0 && net.release_starts(GUEST) > 0,
        "precondition: both got their release"
    );
    net.disconnect(HOST);
    net.advance_secs(12);
    net.resume(HOST);
    net.advance_secs(90);
    assert_outcome_on_both(&net, &decided(Some(HOST), vec![]));
}

/// A cut of the host before the release aborts everyone, in the reservation and in the loading.
#[test]
fn a_cut_before_the_release_aborts_everyone() {
    for loading in [false, true] {
        let mut net = Net::duel();
        if loading {
            net.sim(GUEST).load = Load::Complete(Duration::from_secs(20));
        } else {
            net.sim(GUEST).on_prepare = Resp::Silent;
        }
        net.start_round();
        net.advance_secs(1);
        assert_eq!(net.phase(), Phase::Starting, "loading: {loading}");
        net.disconnect(HOST);
        net.advance_secs(2);
        net.resume(HOST);
        net.advance_secs(30);
        let who = format!("loading: {loading}");
        assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0, "{who}");
        assert_eq!(net.round_finished(HOST) + net.round_finished(GUEST), 0, "{who}");
        net.assert_quiescent();
        let notice = net.snapshot(HOST).room.notice.expect("a notice");
        assert_eq!(notice.code, ErrorCode::Disconnected, "{who}");
    }
}

// ---------------------------------------------------------------------------------------------
// The 15 s boundary, in each of the three ways the host learns of an absence
// ---------------------------------------------------------------------------------------------

/// How long a seat was away, and how the host learns of it.
#[derive(Clone, Copy)]
enum Learns {
    /// The host's own absence (its link was cut).
    OwnAbsence,
    /// The guest is still down when the host is back (`down_ms` in the `Welcome`).
    DownMs,
    /// The guest was away and back while the host was cut (`lapsed_conn` in the `Welcome`).
    Lapsed,
}

fn away_for(how: Learns, ms: u64) -> Net {
    let mut net = long_play();
    match how {
        Learns::OwnAbsence => {
            net.disconnect(HOST);
            net.advance_ms(ms);
            net.resume(HOST);
        }
        Learns::DownMs => {
            net.disconnect(GUEST);
            net.advance_ms(500);
            net.disconnect(HOST);
            net.advance_ms(ms - 500);
            net.resume(HOST);
            net.resume(GUEST);
        }
        Learns::Lapsed => {
            net.disconnect(GUEST);
            net.advance_ms(ms - 500);
            net.disconnect(HOST);
            net.advance_ms(500);
            net.resume(GUEST);
            net.advance_ms(100);
            net.resume(HOST);
        }
    }
    net.advance_secs(120);
    net
}

#[test]
fn exactly_15000_ms_away_is_a_forfeit_however_the_host_learns_of_it() {
    for (how, forfeit, winner) in [
        (Learns::OwnAbsence, HOST, GUEST),
        (Learns::DownMs, GUEST, HOST),
        (Learns::Lapsed, GUEST, HOST),
    ] {
        let net = away_for(how, 15_000);
        assert_outcome_on_both(&net, &decided(Some(winner), vec![forfeit]));
    }
}

#[test]
fn ms_14999_away_is_not_a_forfeit_however_the_host_learns_of_it() {
    for how in [Learns::OwnAbsence, Learns::DownMs, Learns::Lapsed] {
        let net = away_for(how, 14_999);
        assert_outcome_on_both(&net, &decided(Some(HOST), vec![]));
    }
}

// ---------------------------------------------------------------------------------------------
// Review 3 (adversarial pass): the host's return while the round is over
// ---------------------------------------------------------------------------------------------

/// The room is `Finished` and waits for the guest, who is on its result screen. The guest drops
/// while the host is cut, so the host's table (replaced when it is back) shows the guest down:
/// the seat is no longer one the room waits for, and the room goes on by itself.
#[test]
fn a_finished_room_goes_on_when_the_guest_dropped_during_the_hosts_cut() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    for seat in [HOST, GUEST] {
        net.set_scene(seat, Scene::Result);
    }
    net.disconnect(HOST);
    net.advance_secs(1);
    net.disconnect(GUEST);
    net.advance_secs(1);
    net.set_scene(HOST, Scene::Select);
    assert_eq!(net.phase(), Phase::Finished, "the host's table still shows the guest up");
    net.resume(HOST);
    assert_eq!(net.phase(), Phase::Idle, "the room went on as soon as the host was back");
    assert_eq!(net.snapshot(HOST).room.round, 2);
}

/// A status the guest gave while the host was cut did not arrive; it is sent again when the host
/// is back, whatever the guest marked as sent.
#[test]
fn a_status_given_while_the_host_was_cut_reaches_it_when_it_is_back() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    for seat in [HOST, GUEST] {
        net.set_scene(seat, Scene::Result);
    }
    net.disconnect(HOST);
    net.advance_secs(2);
    net.set_scene(GUEST, Scene::Select);
    net.resume(HOST);
    let seen = net.snapshot(HOST).room.seats.iter().find(|s| s.seat == GUEST).map(|s| s.scene);
    assert_eq!(seen, Some(Scene::Select), "the host knows the guest's screen right away");
}

// ---------------------------------------------------------------------------------------------
// Review 4, point 4: how many drops there were before does not change who forfeits
// ---------------------------------------------------------------------------------------------

/// The guest drops and comes back `n` times while the room is idle, 18 s each; then a 60 s play
/// with host EX 200 and guest EX 300 is started.
fn after_old_drops(n: usize) -> Net {
    let mut net = Net::duel();
    for _ in 0..n {
        net.disconnect(GUEST);
        net.advance_secs(18);
        net.resume(GUEST);
        net.advance_secs(1);
    }
    net.sim(HOST).play = Play::Finish { ex: 200 };
    net.sim(GUEST).play = Play::Finish { ex: 300 };
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(60);
    }
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net
}

/// Review 4, point 4: the guest drops at 0 s of the play, the host at 12 s, the guest is back at
/// 16 s and the host at 17 s: the host did not see the guest's 16 s outage end, the relay says
/// it was over 15 s. The guest forfeits whether 0, 7, 8 or 20 drops came before.
#[test]
fn f4_old_outages_do_not_change_who_forfeits() {
    for n in [0, 7, 8, 20] {
        let mut net = after_old_drops(n);
        net.disconnect(GUEST);
        net.advance_secs(12);
        net.disconnect(HOST);
        net.advance_secs(4);
        net.resume(GUEST);
        net.advance_secs(1);
        net.resume(HOST);
        net.advance_secs(120);
        for seat in [HOST, GUEST] {
            assert_eq!(
                net.round_outcomes(seat),
                vec![decided(Some(HOST), vec![GUEST])],
                "{n} old drops, seat {seat}"
            );
        }
    }
}

/// Old long drops alone are not counted again: the host's own 3 s drop forfeits nobody.
#[test]
fn f4_old_long_outages_alone_do_not_forfeit() {
    let mut net = after_old_drops(8);
    net.disconnect(HOST);
    net.advance_secs(3);
    net.resume(HOST);
    net.advance_secs(120);
    assert_outcome_on_both(&net, &decided(Some(GUEST), vec![]));
}
