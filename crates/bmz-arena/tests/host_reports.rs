//! What the host's own device reports while its connection to the relay is down: it is kept and
//! given to the `Match` when the connection is back (design 4.1, step 3).

mod common;

use std::time::Duration;

use bmz_arena::ArenaEvent;
use bmz_arena_proto::{
    AbortReason, AttemptBody, AttemptId, ErrorCode, Outcome, Phase, Seat, StartStage,
};
use common::*;

fn round_outcomes(net: &Net, seat: Seat) -> Vec<Outcome> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn decided(winner: Option<Seat>, forfeits: Vec<Seat>) -> Outcome {
    Outcome::Decided { winner, forfeits }
}

/// Column A. The guest plays on while the host quits by hand during a cut and comes back 3 s
/// later.
///
/// Expected: both seats `Decided { winner: GUEST, forfeits: [HOST] }`.
#[test]
fn a_quit_made_while_the_host_was_cut_is_a_forfeit() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 50 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(HOST).song = Duration::from_secs(40);
    net.sim(GUEST).song = Duration::from_secs(40);
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing, "precondition: both play");
    net.advance_ms(500);
    net.disconnect(HOST);
    // The host quits during the cut (the sim quits after 50 notes).
    net.advance_secs(12);
    net.resume(HOST);
    net.advance_secs(90);
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![decided(Some(GUEST), vec![HOST])],
            "seat {seat}"
        );
    }
}

/// Column B. The cut comes right after the host's `ReleaseStart`; the host's `PlayStarted` comes
/// during the cut.
///
/// Expected: the round starts and is played to the end: `Decided` on both seats, no forfeit.
#[test]
fn a_start_made_while_the_host_was_cut_goes_through() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(HOST).on_release = OnRelease::Delayed(Duration::from_secs(1));
    net.start_round();
    for _ in 0..600 {
        if net.release_starts(HOST) > 0 {
            break;
        }
        net.advance_ms(50);
    }
    assert!(net.release_starts(HOST) > 0, "precondition: the host got its release");
    net.disconnect(HOST);
    net.advance_secs(3);
    net.resume(HOST);
    net.advance_secs(90);
    for seat in [HOST, GUEST] {
        assert_eq!(round_outcomes(&net, seat), vec![decided(Some(HOST), vec![])], "seat {seat}");
    }
}

/// Column C. The host is cut while it loads. Everyone is aborted, and the host's own
/// confirmation of the abort is given to the `Match` when it is back, so the room goes to `Idle`
/// without a long wait.
#[test]
fn an_abort_confirmed_while_the_host_was_cut_is_taken_when_it_is_back() {
    let mut net = Net::duel();
    net.sim(HOST).load = Load::Complete(Duration::from_secs(10));
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    net.disconnect(HOST);
    net.advance_secs(2);
    net.resume(HOST);
    net.advance_secs(2);
    assert_eq!(net.phase(), Phase::Idle, "the abort waits for the host's own confirmation");
    net.assert_quiescent();
    let aborted = net.log.iter().filter(|(_, _, m)| kind_of(m) == "aborted").count();
    assert!(aborted > 0);
    let _ = AttemptBody::Aborted;
}

/// The host's result stands when it was cut for 16 s after it was decided: the lapse does not
/// turn a result into a forfeit, and the round is decided by the EX when the guest ends.
#[test]
fn a_lapse_does_not_overwrite_the_hosts_result() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(HOST).song = Duration::from_secs(10);
    net.sim(GUEST).song = Duration::from_secs(50);
    net.start_round();
    net.advance_secs(16);
    let host_result =
        net.snapshot(HOST).room.seats.iter().any(|s| s.seat == HOST && s.result.is_some());
    assert!(host_result, "precondition: the host's result is known");
    assert_eq!(net.phase(), Phase::Playing);
    net.disconnect(HOST);
    net.advance_secs(16);
    net.resume(HOST);
    net.advance_secs(90);
    for seat in [HOST, GUEST] {
        assert_eq!(round_outcomes(&net, seat), vec![decided(Some(HOST), vec![])], "seat {seat}");
    }
}

fn void(code: ErrorCode, seat: Option<Seat>, stage: Option<StartStage>) -> Outcome {
    Outcome::Void { reason: AbortReason { code, seat, stage } }
}

/// Starts the round and runs to the play clock's time 0 (the release, then the lead).
fn start_and_reach_time_zero(net: &mut Net) {
    net.start_round();
    for _ in 0..200 {
        if net.phase() == Phase::Playing {
            break;
        }
        net.advance_ms(50);
    }
    assert_eq!(net.phase(), Phase::Playing, "precondition: both play");
    net.advance_secs(2);
}

fn guest_result_forfeited_at_host(net: &Net) -> bool {
    net.snapshot(HOST)
        .room
        .seats
        .iter()
        .any(|s| s.seat == GUEST && s.result.as_ref().is_some_and(|r| r.forfeited))
}

/// A host that ticks every 33 ms and quits during a cut: the ticks of the cut do not push the
/// host's `PlayEnd` out of what is kept. The guest quit earlier, so both forfeit: void.
struct Cut {
    net: Net,
    ticks: u32,
    round: u32,
    first: AttemptId,
    picker: Seat,
}

fn ticks_during_a_cut(cut_back_after: u64) -> Cut {
    let mut net = Net::duel();
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(40);
        net.sim(seat).total_notes = 200;
    }
    net.sim(GUEST).play = Play::Quit { notes: 10 };
    net.sim(HOST).play = Play::Quit { notes: 100 };
    net.sim(HOST).tick_interval = Some(Duration::from_millis(33));
    let room = net.snapshot(HOST).room;
    let (round, picker) = (room.round, room.picker);
    start_and_reach_time_zero(&mut net);
    let first = net.attempt_id().expect("attempt");
    for _ in 0..100 {
        if guest_result_forfeited_at_host(&net) {
            break;
        }
        net.advance_ms(100);
    }
    assert!(guest_result_forfeited_at_host(&net), "precondition: the guest's quit is known");
    // About 12 s after time 0.
    net.advance_secs(10);
    let before = net.node(HOST).sim.ticks_made;
    net.disconnect(HOST);
    net.advance_secs(cut_back_after);
    let ticks = net.node(HOST).sim.ticks_made - before;
    net.resume(HOST);
    net.advance_secs(120);
    Cut { net, ticks, round, first, picker }
}

/// Section 1 (review 3, point 1). The `Tick`s the host's player makes during a cut are not kept
/// (before, they filled the 64 places of the held reports and the `PlayEnd` after them was lost,
/// so the host looked as if it had never quit and the guest won).
#[test]
fn h1_ticks_during_a_cut_do_not_push_out_the_hosts_quit() {
    let Cut { mut net, ticks, round, first, picker } = ticks_during_a_cut(10);
    assert!(ticks >= 65, "precondition: the ticks of the cut would fill the held reports: {ticks}");
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![void(ErrorCode::Interrupted, None, None)],
            "seat {seat}"
        );
    }
    net.assert_void_and_nothing_consumed(round, picker, first);
}

/// The same with the host's `Result`: the host's result (`clear` 5) reaches the `Match`, not only
/// the judge track.
#[test]
fn h1_ticks_during_a_cut_do_not_push_out_the_hosts_result() {
    let mut net = Net::duel();
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(GUEST).song = Duration::from_secs(5);
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(HOST).song = Duration::from_secs(20);
    net.sim(HOST).tick_interval = Some(Duration::from_millis(33));
    start_and_reach_time_zero(&mut net);
    for _ in 0..100 {
        let known = net
            .snapshot(HOST)
            .room
            .seats
            .iter()
            .any(|s| s.seat == GUEST && s.result.as_ref().is_some_and(|r| r.clear.is_some()));
        if known {
            break;
        }
        net.advance_ms(100);
    }
    net.advance_secs(6);
    let before = net.node(HOST).sim.ticks_made;
    net.disconnect(HOST);
    net.advance_secs(10);
    assert!(net.node(HOST).sim.ticks_made - before >= 65, "precondition: many ticks in the cut");
    net.resume(HOST);
    net.advance_secs(60);
    for seat in [HOST, GUEST] {
        assert_eq!(round_outcomes(&net, seat), vec![decided(Some(HOST), vec![])], "seat {seat}");
        assert_eq!(net.round_finished(seat), 1);
    }
    let host_result = net
        .snapshot(HOST)
        .room
        .seats
        .iter()
        .find(|s| s.seat == HOST)
        .and_then(|s| s.result.clone())
        .expect("the host's result");
    assert_eq!(host_result.clear, Some(5), "the result itself reached the match");
}

/// A cut of 16 s: the host lapsed. The guest quit before, so both forfeit.
#[test]
fn h1_a_quit_during_a_16s_cut_after_the_guest_quit_is_void() {
    let Cut { mut net, round, first, picker, .. } = ticks_during_a_cut(16);
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![void(ErrorCode::Interrupted, None, None)],
            "seat {seat}"
        );
    }
    net.assert_void_and_nothing_consumed(round, picker, first);
}

fn release_then_cut(net: &mut Net, cut_secs: u64) {
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.start_round();
    for _ in 0..600 {
        if net.release_starts(HOST) > 0 {
            break;
        }
        net.advance_ms(50);
    }
    assert!(net.release_starts(HOST) > 0, "precondition: the host got its release");
    net.disconnect(HOST);
    net.advance_secs(cut_secs);
    net.resume(HOST);
    net.advance_secs(90);
}

/// Section 2 (review 3, point 2). The host started during a cut of 16 s: its start is in before
/// its lapse is judged, so the host forfeits a started play (before: void, `Disconnected` of the
/// host at `Released`, because the lapse was decided before the held `Started` was taken).
#[test]
fn h2_a_start_made_while_the_host_was_cut_for_16s_forfeits_the_host() {
    let mut net = Net::duel();
    net.sim(HOST).on_release = OnRelease::Delayed(Duration::from_secs(1));
    release_then_cut(&mut net, 16);
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![decided(Some(GUEST), vec![HOST])],
            "seat {seat}"
        );
        assert_eq!(net.round_finished(seat), 1);
    }
    assert_guest_won_the_round(&mut net);
}

/// The guest has the win, the host none, and the room goes on with round 2.
fn assert_guest_won_the_round(net: &mut Net) {
    let room = net.snapshot(HOST).room;
    let wins = |seat| room.scores.iter().find(|s| s.seat == seat).map_or(0, |s| s.wins);
    assert_eq!((wins(GUEST), wins(HOST)), (1, 0));
    assert_eq!(room.history.len(), 1);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.round, 2);
}

/// The same with a guest that ends after the host is back (it plays on for 40 s).
#[test]
fn h2_the_same_with_a_guest_that_ends_after_the_host_is_back() {
    let mut net = Net::duel();
    net.sim(HOST).on_release = OnRelease::Delayed(Duration::from_secs(1));
    net.sim(GUEST).song = Duration::from_secs(40);
    release_then_cut(&mut net, 16);
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![decided(Some(GUEST), vec![HOST])],
            "seat {seat}"
        );
        assert_eq!(net.round_finished(seat), 1);
    }
    assert_guest_won_the_round(&mut net);
}

/// A start the host never made: the room cannot tell the host played, so no one wins.
#[test]
fn h2_a_start_never_made_during_a_16s_cut_is_void() {
    let mut net = Net::duel();
    net.sim(HOST).on_release = OnRelease::Silent;
    release_then_cut(&mut net, 16);
    // The host's own player never started, and its own start failure (the start window of its
    // `LocalPlay` ran out during the cut) is the code. Nobody wins a start that was not made.
    for seat in [HOST, GUEST] {
        let outcomes = round_outcomes(&net, seat);
        assert_eq!(outcomes.len(), 1, "seat {seat}");
        let Outcome::Void { reason } = &outcomes[0] else { panic!("seat {seat}: {outcomes:?}") };
        assert_eq!((reason.seat, reason.stage), (Some(HOST), Some(StartStage::Released)));
        assert!(
            matches!(reason.code, ErrorCode::Timeout | ErrorCode::Disconnected),
            "seat {seat}: {:?}",
            reason.code
        );
    }
    let room = net.snapshot(HOST).room;
    assert_eq!(room.scores.iter().map(|s| s.wins).sum::<u32>(), 0);
    assert!(room.history.is_empty());
}
