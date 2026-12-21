//! Start failures, forfeits and void attempts.

mod common;

use std::time::Duration;

use bmz_arena::{ArenaCommand, ArenaEvent, Input};
use bmz_arena_proto::{
    AbortReason, AttemptBody, AttemptId, ErrorCode, Outcome, PeerMessage, Phase, PlayEndReason,
    PlayId, PlayResult, StartStage,
};
use common::*;

fn outcome(net: &Net, seat: u8) -> Option<Outcome> {
    net.snapshot(seat).room.attempt.and_then(|a| a.outcome)
}

fn wins(net: &Net) -> u32 {
    net.snapshot(HOST).room.scores.iter().map(|s| s.wins).sum()
}

fn first_play_id(net: &Net, seat: u8) -> PlayId {
    net.log
        .iter()
        .find_map(|(from, _, m)| match m {
            PeerMessage::Attempt { body: AttemptBody::PlayStart(start), .. } if *from == seat => {
                Some(start.play_id)
            }
            _ => None,
        })
        .expect("a PlayStart")
}

#[test]
fn load_failure_before_release_aborts_everyone() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Fail(ErrorCode::LoadFailed);
    let round = net.snapshot(HOST).room.round;
    net.start_round();
    net.advance_secs(34);
    let aborts = net.aborts();
    assert!(!aborts.is_empty());
    assert_eq!(
        aborts[0].2,
        AbortReason {
            code: ErrorCode::LoadFailed,
            seat: Some(GUEST),
            stage: Some(StartStage::Loading)
        }
    );
    net.assert_quiescent();
    assert_eq!(net.snapshot(HOST).room.round, round);
    assert_eq!(wins(&net), 0);
}

#[test]
fn interrupt_while_held_aborts_everyone() {
    let mut net = Net::duel();
    net.sim(HOST).load = Load::Complete(Duration::from_secs(20));
    net.start_round();
    net.advance_secs(2);
    assert!(net.node(GUEST).sim.held);
    assert!(net.node(HOST).sim.loading);
    let play_id = first_play_id(&net, GUEST);
    net.input(
        GUEST,
        Input::Command(ArenaCommand::PlayEnd { play_id, reason: PlayEndReason::Aborted }),
    );
    net.settle();
    let aborts = net.aborts();
    assert_eq!(aborts[0].2.code, ErrorCode::Interrupted);
    net.advance_secs(34);
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0);
    net.assert_quiescent();
}

#[test]
fn one_side_fails_after_release_is_void() {
    let mut net = Net::duel();
    net.sim(GUEST).on_release = OnRelease::Fail(ErrorCode::Failed);
    let before = net.snapshot(HOST).room;
    net.start_round();
    net.advance_secs(34);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Finished);
    assert!(matches!(outcome(&net, HOST), Some(Outcome::Void { .. })));
    assert_eq!(net.count_events(HOST, |e| matches!(e, ArenaEvent::AbortStart { .. })), 0);
    assert_eq!(net.node(HOST).sim.processed_notes, 200, "the started seat plays on");
    assert_eq!((room.round, room.picker), (before.round, before.picker));
    assert_eq!(room.scores, before.scores);
    net.assert_quiescent_in(Phase::Finished);
    // The same round is chosen again.
    net.next_round().expect("next round");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.picker), (before.round, before.picker));
    assert_eq!(room.phase, Phase::Idle);
}

#[test]
fn manual_abort_after_both_started_is_a_forfeit() {
    let mut net = Net::duel();
    net.sim(GUEST).play = Play::Quit { notes: 100 };
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![GUEST] })
    );
    assert_eq!(net.node(HOST).sim.processed_notes, 200, "the other seat plays to the end");
    assert_eq!(wins(&net), 1);
    assert_eq!(net.snapshot(HOST).room.history.len(), 1);
    assert_eq!(net.round_finished(HOST), 1);
    assert_eq!(net.round_finished(GUEST), 1);
}

#[test]
fn finished_waits_for_the_other_seat_after_a_forfeit() {
    let mut net = Net::duel();
    net.sim(GUEST).play = Play::Quit { notes: 20 };
    net.start_round();
    net.advance_ms(3000);
    // The guest quit at 0.5 s of a 5 s song; the host is still playing.
    assert_eq!(net.phase(), Phase::Playing);
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
}

#[test]
fn gauge_failure_is_a_normal_result() {
    let mut net = Net::duel();
    net.sim(GUEST).play = Play::GaugeOut { notes: 100, ex: 100 };
    net.start_round();
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
}

#[test]
fn quit_after_last_note_is_a_normal_result() {
    let mut net = Net::duel();
    net.sim(GUEST).play = Play::QuitAfterEnd { ex: 400 };
    net.start_round();
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(GUEST), forfeits: vec![] })
    );
}

/// A void round changes nothing of the match: same round, same picker, no win or draw, no ready
/// seat, and the next proposal has a new attempt id.
fn assert_void_and_nothing_consumed(net: &mut Net, round: u32, picker: u8, first: AttemptId) {
    let room = net.snapshot(HOST).room;
    assert!(matches!(outcome(net, HOST), Some(Outcome::Void { .. })), "{:?}", outcome(net, HOST));
    assert_eq!((room.round, room.picker), (round, picker), "round and picker are kept");
    assert_eq!(room.scores.iter().map(|s| s.wins).sum::<u32>(), 0, "a win was counted");
    assert_eq!(room.draws, 0, "a draw was counted");
    assert!(room.history.is_empty(), "the round entered the history");
    assert!(room.seats.iter().all(|s| !s.ready), "a seat is still ready");
    assert_eq!(room.phase, Phase::Finished);
    net.assert_quiescent_in(Phase::Finished);
    // The next selection goes on with the same round and a new attempt id.
    net.propose(picker, true).expect("propose again");
    let second = net.attempt_id().expect("a new attempt");
    assert!(second > first, "{second:?} is not newer than {first:?}");
}

#[test]
fn both_quit_at_the_same_time_is_void() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 60 };
    net.sim(GUEST).play = Play::Quit { notes: 60 };
    let (round, picker) = {
        let room = net.snapshot(HOST).room;
        (room.round, room.picker)
    };
    net.start_round();
    let first = net.attempt_id().expect("attempt");
    net.advance_secs(30);
    assert_void_and_nothing_consumed(&mut net, round, picker, first);
}

#[test]
fn both_quit_one_after_the_other_is_void() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 100 };
    net.sim(GUEST).play = Play::Quit { notes: 20 };
    let (round, picker) = {
        let room = net.snapshot(HOST).room;
        (room.round, room.picker)
    };
    net.start_round();
    let first = net.attempt_id().expect("attempt");
    net.advance_secs(30);
    assert_void_and_nothing_consumed(&mut net, round, picker, first);
}

/// One seat quits; the other drops for longer than 15 s (a lapsed seat counts as one that left).
#[test]
fn a_quit_and_a_lapsed_disconnection_is_void() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 20 };
    net.sim(GUEST).song = Duration::from_secs(60);
    let (round, picker) = {
        let room = net.snapshot(HOST).room;
        (room.round, room.picker)
    };
    net.start_round();
    let first = net.attempt_id().expect("attempt");
    net.advance_secs(1);
    net.disconnect(GUEST);
    net.advance_secs(16);
    net.resume(GUEST);
    net.advance_secs(60);
    assert_void_and_nothing_consumed(&mut net, round, picker, first);
}

/// One seat quits; the other leaves the room.
#[test]
fn a_quit_and_a_leave_is_void() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 20 };
    net.sim(GUEST).song = Duration::from_secs(60);
    let (round, picker) = {
        let room = net.snapshot(HOST).room;
        (room.round, room.picker)
    };
    net.start_round();
    net.advance_secs(1);
    net.leave(GUEST);
    net.advance_secs(30);
    let room = net.snapshot(HOST).room;
    assert!(matches!(outcome(&net, HOST), Some(Outcome::Void { .. })), "{:?}", outcome(&net, HOST));
    assert_eq!((room.round, room.picker), (round, picker));
    assert_eq!(room.scores.iter().map(|s| s.wins).sum::<u32>(), 0);
    assert_eq!(room.draws, 0);
    assert!(room.history.is_empty());
    assert_eq!(net.round_finished(HOST), 1);
}

#[test]
fn higher_ex_wins_and_equal_is_a_draw() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 400 };
    net.sim(GUEST).play = Play::Finish { ex: 300 };
    net.start_round();
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, GUEST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
    assert_eq!(net.snapshot(GUEST).room.draws, 0);
    net.next_round().expect("next round");
    net.sim(HOST).play = Play::Finish { ex: 250 };
    net.sim(GUEST).play = Play::Finish { ex: 250 };
    net.start_round();
    net.advance_secs(30);
    assert_eq!(outcome(&net, HOST), Some(Outcome::Decided { winner: None, forfeits: vec![] }));
    let room = net.snapshot(HOST).room;
    assert_eq!(room.draws, 1);
    assert_eq!(room.scores.iter().map(|s| s.wins).sum::<u32>(), 1);
}

fn result_of(play_id: PlayId, ex: u32) -> PlayResult {
    PlayResult {
        play_id,
        ex,
        max_combo: 200,
        bp: 0,
        counts: [ex / 2, 0, 0, 0, 0, 0],
        clear: 5,
        gauge: 80.0,
        score_rate: 100.0,
    }
}

#[test]
fn second_play_in_the_same_attempt_is_ignored() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.start_round();
    net.advance_secs(2);
    assert_eq!(net.phase(), Phase::Playing);
    let attempt_id = net.attempt_id().expect("attempt");
    let other = PlayId(999);
    let start = net.sim(GUEST).play_start(other);
    net.inject(HOST, GUEST, att(attempt_id, AttemptBody::PlayStart(start)));
    net.inject(HOST, GUEST, att(attempt_id, AttemptBody::Result(result_of(other, 400))));
    net.advance_secs(30);
    assert_eq!(
        outcome(&net, HOST),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
}

#[test]
fn unregistered_play_results_are_ignored() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(2);
    let attempt_id = net.attempt_id().expect("attempt");
    let sent = net.log.len();
    let ghost = PlayId(4242);
    net.inject(
        HOST,
        GUEST,
        att(attempt_id, AttemptBody::Judges { play_id: ghost, batch: 0, events: Vec::new() }),
    );
    net.inject(HOST, GUEST, att(attempt_id, AttemptBody::Result(result_of(ghost, 400))));
    assert_eq!(net.log.len(), sent, "nothing is sent");
    net.advance_secs(30);
    // The guest's real result is the one that counts: both played 300.
    assert_eq!(outcome(&net, HOST), Some(Outcome::Decided { winner: None, forfeits: vec![] }));
}

#[test]
fn void_round_can_be_replayed_with_a_new_attempt() {
    let mut net = Net::duel();
    net.sim(GUEST).on_release = OnRelease::Fail(ErrorCode::Failed);
    net.start_round();
    net.advance_secs(34);
    let first = net.snapshot(HOST).room.attempt.expect("attempt").attempt_id;
    let round = net.snapshot(HOST).room.round;
    net.next_round().expect("next round");
    net.sim(GUEST).on_release = OnRelease::Start;
    net.sim(HOST).processed_notes = 0;
    net.start_round();
    net.advance_secs(34);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Finished);
    let attempt = room.attempt.expect("attempt");
    assert!(attempt.attempt_id > first);
    assert_eq!(room.round, round);
    assert!(matches!(attempt.outcome, Some(Outcome::Decided { .. })));
    assert_eq!(room.history.len(), 1);
}

#[test]
fn round_finished_event_is_emitted_once() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    net.input(GUEST, Input::Command(ArenaCommand::Sync));
    net.settle();
    net.advance_secs(5);
    assert_eq!(net.round_finished(HOST), 1);
    assert_eq!(net.round_finished(GUEST), 1);
}

// ---------------------------------------------------------------------------------------------
// Review 3, section 7: what the design already decided, fixed by tests
// ---------------------------------------------------------------------------------------------

/// The seat that quits loses to the one that is left even when the left one's result (and its
/// judge track: outside the relay's guarantee) never comes: after both starts were confirmed the
/// room waits for the result deadline, then the remaining seat wins, with the EX of its judge
/// track (here nothing).
#[test]
fn the_remaining_player_wins_at_the_result_deadline_without_a_result() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 20 };
    net.sim(GUEST).play = Play::NoResult { ex: 200 };
    net.drop_all_between(GUEST, HOST, "judges");
    net.start_round();
    let released_at = loop {
        net.advance_ms(50);
        let found = net
            .log
            .iter()
            .zip(&net.log_at)
            .find(|((from, _, m), _)| *from == HOST && kind_of(m) == "release")
            .map(|(_, at)| *at);
        if let Some(at) = found {
            break at;
        }
        assert!(net.now < net.log_at.first().copied().unwrap_or(net.now) + Duration::from_secs(60));
    };
    // The deadline: the release, the lead (2 s), the song (5 s) and the grace (15 s).
    let before = released_at + Duration::from_secs(21);
    net.advance(before - net.now);
    assert_eq!(net.phase(), Phase::Playing, "the room still waits for the result");
    net.advance_secs(2);
    for seat in [HOST, GUEST] {
        assert_eq!(
            net.round_outcomes(seat),
            vec![Outcome::Decided { winner: Some(GUEST), forfeits: vec![HOST] }],
            "seat {seat}"
        );
        assert_eq!(net.round_finished(seat), 1);
    }
    let room = net.snapshot(HOST).room;
    assert_eq!(room.scores.iter().find(|s| s.seat == GUEST).map(|s| s.wins), Some(1));
}

/// Everyone who is left is a forfeit by the result deadline: void, nothing consumed.
#[test]
fn both_forfeit_by_the_result_deadline_is_void() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 20 };
    net.sim(GUEST).play = Play::NoResult { ex: 200 };
    net.sim(HOST).song = Duration::from_secs(40);
    net.sim(GUEST).song = Duration::from_secs(40);
    let (round, picker) = {
        let room = net.snapshot(HOST).room;
        (room.round, room.picker)
    };
    net.start_round();
    let first = net.attempt_id().expect("attempt");
    net.advance_secs(12);
    assert_eq!(net.phase(), Phase::Playing, "precondition: the host quit, the guest plays on");
    net.disconnect(GUEST);
    net.advance_secs(16);
    net.resume(GUEST);
    net.advance_secs(60);
    for seat in [HOST, GUEST] {
        let outcomes = net.round_outcomes(seat);
        assert_eq!(outcomes.len(), 1, "seat {seat}: {outcomes:?}");
        let Outcome::Void { reason } = &outcomes[0] else { panic!("seat {seat}: {outcomes:?}") };
        assert_eq!((reason.code, reason.seat), (ErrorCode::Interrupted, None), "seat {seat}");
    }
    net.assert_void_and_nothing_consumed(round, picker, first);
}

/// A quit before both starts are confirmed is not a forfeit: the other has not started, so the
/// attempt is void and nobody wins.
#[test]
fn a_forfeit_before_both_starts_are_confirmed_is_void() {
    let mut net = Net::duel();
    net.sim(GUEST).on_release = OnRelease::Silent;
    net.sim(HOST).play = Play::Quit { notes: 1 };
    net.start_round();
    net.advance_secs(40);
    for seat in [HOST, GUEST] {
        let outcomes = net.round_outcomes(seat);
        assert_eq!(outcomes.len(), 1, "seat {seat}: {outcomes:?}");
        let Outcome::Void { reason } = &outcomes[0] else { panic!("seat {seat}: {outcomes:?}") };
        assert_eq!(reason.stage, Some(StartStage::Released), "seat {seat}");
    }
    assert_eq!(wins(&net), 0);
}
