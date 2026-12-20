//! Start failures, forfeits and void attempts.

mod common;

use std::time::Duration;

use bmz_arena::{ArenaCommand, ArenaEvent, Input};
use bmz_arena_proto::{
    AbortReason, ErrorCode, Outcome, PeerMessage, Phase, PlayEndReason, PlayId, PlayResult,
    StartStage,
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
            PeerMessage::PlayStart { start, .. } if *from == seat => Some(start.play_id),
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

#[test]
fn both_forfeit_is_a_draw_with_forfeits() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 100 };
    net.sim(GUEST).play = Play::Quit { notes: 60 };
    net.start_round();
    net.advance_secs(30);
    match outcome(&net, HOST) {
        Some(Outcome::Decided { winner: None, mut forfeits }) => {
            forfeits.sort_unstable();
            assert_eq!(forfeits, vec![HOST, GUEST]);
        }
        other => panic!("expected a draw with forfeits, got {other:?}"),
    }
    let room = net.snapshot(HOST).room;
    assert_eq!(room.draws, 1);
    assert_eq!(room.history.len(), 1);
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
    net.inject(HOST, GUEST, PeerMessage::PlayStart { attempt_id, start });
    net.inject(HOST, GUEST, PeerMessage::Result { attempt_id, result: result_of(other, 400) });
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
        PeerMessage::Judges { attempt_id, play_id: ghost, batch: 0, events: Vec::new() },
    );
    net.inject(HOST, GUEST, PeerMessage::Result { attempt_id, result: result_of(ghost, 400) });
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
