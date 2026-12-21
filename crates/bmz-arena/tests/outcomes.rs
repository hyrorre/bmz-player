//! Start failures, forfeits and void attempts.

mod common;

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent, Input};
use bmz_arena_proto::{
    AbortReason, AttemptBody, AttemptId, ErrorCode, Outcome, PeerMessage, Phase, PlayEndReason,
    PlayId, PlayResult, Restriction, RoomSettings, RuleOptions, Scene, StartStage,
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

// ---------------------------------------------------------------------------------------------
// Review 4, point 3: a refused proposal does not spend the tally of the finished match
// ---------------------------------------------------------------------------------------------

/// One round to the match, the host wins 340 to 280, both on RESULT, then only the host back on
/// SELECT: the guest is busy.
fn finished_one_round_match(rounds: u32, pick: bmz_arena_proto::PickMode) -> Net {
    let mut net = Net::duel_with(NetOptions {
        settings: RoomSettings { pick, rounds },
        ..NetOptions::default()
    });
    net.sim(HOST).play = Play::Finish { ex: 340 };
    net.sim(GUEST).play = Play::Finish { ex: 280 };
    net.start_round();
    net.advance_secs(40);
    assert_eq!(net.phase(), Phase::Finished);
    net
}

fn tally(net: &Net, seat: u8) -> (Phase, u32, usize, bmz_arena_proto::SessionId, u32, u8, u64) {
    let room = net.snapshot(seat).room;
    let host_wins = room.scores.iter().find(|s| s.seat == HOST).map_or(0, |s| s.wins);
    (
        room.phase,
        host_wins,
        room.history.len(),
        room.session_id,
        room.round,
        room.picker,
        room.host_seq,
    )
}

/// Review 4, point 3: rounds = 1, host 340 vs guest 280; both on RESULT, only the host back on
/// SELECT proposes. `PeerBusy` is the answer and the host keeps its win, the history, the
/// session and the revision.
#[test]
fn f3_a_proposal_refused_as_peer_busy_keeps_the_finished_match() {
    let mut net = finished_one_round_match(1, bmz_arena_proto::PickMode::Alternate);
    net.set_scene(HOST, Scene::Result);
    net.set_scene(GUEST, Scene::Result);
    net.set_scene(HOST, Scene::Select);
    assert_eq!(net.phase(), Phase::Finished);
    let before = tally(&net, HOST);
    let guest_before = tally(&net, GUEST);
    assert_eq!((before.0, before.1, before.2), (Phase::Finished, 1, 1));
    let revision = net.snapshot(HOST).revision;

    let options = net.node(HOST).sim.options.clone();
    let id = net.act_nowait(HOST, Action::Propose { chart: chart(), options, ready: true });
    net.settle();
    assert_eq!(net.result(HOST, id), Some(Err(ErrorCode::PeerBusy)));
    assert_eq!(tally(&net, HOST), before);
    assert_eq!(tally(&net, GUEST), guest_before);
    assert_eq!(net.snapshot(HOST).revision, revision);
    assert_eq!(net.result_revision(HOST, id), Some(net.snapshot(HOST).revision));
}

/// The room still goes on by itself once everyone is back on SELECT.
#[test]
fn f3_the_room_still_goes_on_by_itself_after_the_refusal() {
    let mut net = finished_one_round_match(1, bmz_arena_proto::PickMode::Alternate);
    net.set_scene(HOST, Scene::Result);
    net.set_scene(GUEST, Scene::Result);
    net.set_scene(HOST, Scene::Select);
    let session = net.snapshot(HOST).room.session_id;
    net.propose(HOST, true).expect_err("busy");
    net.set_scene(GUEST, Scene::Select);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Idle);
    assert_ne!(room.session_id, session);
    assert_eq!(room.scores.iter().map(|s| s.wins).sum::<u32>(), 0);
    assert!(room.history.is_empty());
}

/// An explicit `NextRound` still goes on after the refusal.
#[test]
fn f3_next_round_still_goes_on_after_the_refusal() {
    let mut net = finished_one_round_match(1, bmz_arena_proto::PickMode::Alternate);
    net.set_scene(HOST, Scene::Result);
    net.set_scene(GUEST, Scene::Result);
    net.set_scene(HOST, Scene::Select);
    let session = net.snapshot(HOST).room.session_id;
    net.propose(HOST, true).expect_err("busy");
    net.next_round().expect("next round");
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Idle);
    assert_ne!(room.session_id, session);
}

fn reserved_rules_when_finished() -> (Net, u32) {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.hold_between(GUEST, HOST, "start_ready");
    net.decide(GUEST).expect("accept");
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    let revision = net.snapshot(HOST).room.rules.rules_revision;
    let options =
        RuleOptions { rule_mode: Some(Restriction::Fixed("lr2".into())), ..RuleOptions::default() };
    net.act(HOST, Action::SetRules { rules: options, require_same_layout: false })
        .expect("reserve lr2");
    net.release_held();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    (net, revision)
}

/// The rules reserved while the round was played (lr2) are judged against the proposal of the
/// next selection; a proposal that breaks them is refused and the finished round stays.
#[test]
fn f3_a_proposal_refused_for_the_rules_keeps_the_finished_match() {
    let (mut net, _) = reserved_rules_when_finished();
    let before = tally(&net, HOST);
    let revision = net.snapshot(HOST).revision;
    assert_eq!(before.5, HOST);
    // The next picker (the guest) proposes with beatoraja rules.
    assert_eq!(net.node(GUEST).sim.options.rule_mode, "beatoraja");
    assert_eq!(net.propose(GUEST, true), Err(ErrorCode::RulesViolation));
    assert_eq!(tally(&net, HOST), before);
    assert_eq!(net.snapshot(HOST).revision, revision);
}

/// A member that proposes is refused too, and the host's room stays as it was.
#[test]
fn f3_the_same_for_a_member_that_proposes() {
    let mut net = finished_one_round_match(3, bmz_arena_proto::PickMode::Alternate);
    net.set_scene(HOST, Scene::Result);
    net.set_scene(GUEST, Scene::Result);
    net.set_scene(GUEST, Scene::Select);
    let before = tally(&net, HOST);
    assert_eq!((before.0, before.4, before.5), (Phase::Finished, 1, HOST));
    assert_eq!(net.propose(GUEST, true), Err(ErrorCode::PeerBusy));
    assert_eq!(tally(&net, HOST), before);
    assert!(net.snapshot(HOST).room.attempt.and_then(|a| a.outcome).is_some());
}

/// A proposal that is accepted in `Finished` advances once and puts the reserved rules in force.
#[test]
fn f3_an_accepted_proposal_in_finished_advances_once() {
    let (mut net, revision) = reserved_rules_when_finished();
    let round = net.snapshot(HOST).room.round;
    let mut options = net.node(GUEST).sim.options.clone();
    options.rule_mode = "lr2".into();
    net.sim(GUEST).rule_mode = "lr2".into();
    net.sim(GUEST).options = options;
    net.propose(GUEST, true).expect("propose");
    let room = net.snapshot(HOST).room;
    assert!(matches!(room.phase, Phase::Proposed | Phase::Confirm), "{:?}", room.phase);
    assert_eq!((room.round, room.picker), (round + 1, GUEST));
    assert_eq!(room.rules.rules_revision, revision + 1);
    assert_eq!(room.rules.options.rule_mode, Some(Restriction::Fixed("lr2".into())));
}

// ---------------------------------------------------------------------------------------------
// Review 4, point 5: the lamp of the opponent is shown whoever ends last
// ---------------------------------------------------------------------------------------------

/// What `seat` was shown about the play of `of`: "begin", "result:<clear>", "end", in order.
fn shown_of(net: &Net, seat: u8, of: u8) -> Vec<String> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::OpponentBegin { seat, .. } if *seat == of => Some("begin".to_string()),
            ArenaEvent::OpponentResult { seat, clear } if *seat == of => {
                Some(format!("result:{clear}"))
            }
            ArenaEvent::OpponentEnd { seat } if *seat == of => Some("end".to_string()),
            _ => None,
        })
        .collect()
}

/// Review 4, point 5: the host's gauge runs out first, the guest plays to the end (clear 7) and
/// decides the round with its result: the host is shown that lamp once, before the end.
#[test]
fn f5_the_host_is_shown_the_lamp_of_a_guest_that_ends_last() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::GaugeOut { notes: 50, ex: 100 };
    net.sim(GUEST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).clear = 7;
    net.start_round();
    net.advance_secs(60);
    assert_eq!(net.phase(), Phase::Finished);
    assert_eq!(shown_of(&net, HOST, GUEST), ["begin", "result:7", "end"]);
}

/// The other order: the guest's gauge runs out first and the host ends last. The host is shown
/// the guest's lamp as before, and the guest is shown the host's.
#[test]
fn f5_the_same_when_the_guest_ends_first() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(HOST).clear = 6;
    net.sim(GUEST).play = Play::GaugeOut { notes: 50, ex: 100 };
    net.sim(GUEST).clear = 7;
    net.start_round();
    net.advance_secs(60);
    assert_eq!(net.phase(), Phase::Finished);
    assert_eq!(shown_of(&net, HOST, GUEST), ["begin", "result:7", "end"]);
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "result:6", "end"]);
}

/// A guest that quits last has no result: nothing is shown of a lamp.
#[test]
fn f5_no_lamp_for_a_guest_that_quits_last() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Quit { notes: 150 };
    net.start_round();
    net.advance_secs(60);
    assert_eq!(net.phase(), Phase::Finished);
    assert_eq!(shown_of(&net, HOST, GUEST), ["begin", "end"]);
}

// ---------------------------------------------------------------------------------------------
// Review 4, point 5 (follow-up): the lamp is shown across the host's own cut and a member's cut
// ---------------------------------------------------------------------------------------------

/// The host's play ends while its own link is down (cut at 5 s, back at 9 s); the guest, whose
/// gauge runs out later, was not given the host's `PlayEnd` and `Result` until the host came back.
/// The host's resend reaches the guest before the `Match` settles on its return, so the guest
/// is shown the host's lamp (6) once, before the end.
#[test]
fn f5_the_guest_is_shown_the_lamp_of_a_host_whose_play_ended_during_its_cut() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(HOST).clear = 6;
    net.sim(GUEST).play = Play::GaugeOut { notes: 50, ex: 100 };
    net.sim(GUEST).clear = 7;
    net.start_round();
    net.advance_secs(5);
    net.disconnect(HOST);
    net.advance_secs(4);
    net.resume(HOST);
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "result:6", "end"]);
    assert_eq!(shown_of(&net, HOST, GUEST), ["begin", "result:7", "end"]);
    // The host's resend of its end and result goes out before the `Settled` of the round.
    let position =
        |kind: &str| net.log.iter().position(|(from, _, m)| *from == HOST && kind_of(m) == kind);
    assert!(position("result") < position("settled"), "the result came after the `Settled`");
}

/// A guest that is down (3 s to 8 s) when the host's gauge runs out never receives the host's
/// result (the relay drops it). The guest is shown the host's lamp (7) from the room's result,
/// once, before the end.
#[test]
fn f5_a_member_that_was_down_when_the_host_ended_is_shown_its_lamp() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::GaugeOut { notes: 50, ex: 100 };
    net.sim(HOST).clear = 7;
    net.sim(GUEST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).clear = 6;
    net.start_round();
    net.advance_secs(3);
    net.disconnect(GUEST);
    net.advance_secs(5);
    net.resume(GUEST);
    net.advance_secs(60);
    assert_eq!(net.phase(), Phase::Finished);
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "result:7", "end"]);
    assert_eq!(shown_of(&net, HOST, GUEST), ["begin", "result:6", "end"]);
}

/// The same lamp comes once, not twice, when the guest did get the host's result.
#[test]
fn f5_one_lamp_per_begin_when_nothing_was_lost() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::GaugeOut { notes: 50, ex: 100 };
    net.sim(HOST).clear = 7;
    net.sim(GUEST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).clear = 6;
    net.start_round();
    net.advance_secs(60);
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "result:7", "end"]);
}

/// Review 4 (follow-up): the host finishes at 8 s (clear 6) while its own link is down from 2 s
/// to 17 s, which is `play_resume` or longer. The room takes the host's play as lapsed and
/// discards its result (the host forfeits, the guest of a 60 s chart wins), so the host's
/// resend of that result must not show the guest a lamp the room does not have.
#[test]
fn f5_no_lamp_for_a_host_whose_play_lapsed_during_its_cut() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(HOST).clear = 6;
    net.sim(HOST).song = Duration::from_secs(8);
    net.sim(GUEST).play = Play::Finish { ex: 100 };
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(2);
    net.disconnect(HOST);
    net.advance_secs(15);
    net.resume(HOST);
    net.advance_secs(80);
    assert_eq!(net.phase(), Phase::Finished);
    let forfeit = Outcome::Decided { winner: Some(GUEST), forfeits: vec![HOST] };
    assert_eq!(net.round_outcomes(HOST), vec![forfeit.clone()]);
    assert_eq!(net.round_outcomes(GUEST), vec![forfeit]);
    let host_seat = net.snapshot(HOST).room.last_settled.expect("settled").results;
    let host_result = &host_seat.iter().find(|(s, _)| *s == HOST).expect("host result").1;
    assert!(host_result.forfeited && host_result.clear.is_none(), "{host_result:?}");
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "end"]);
}

// ---------------------------------------------------------------------------------------------
// Review 5, point 4: a host that forfeited does not show a lamp after a second cut
// ---------------------------------------------------------------------------------------------

/// Both seats play a 60 s chart of 200 notes; the host's gauge runs out at note 20 (6 s, clear 5)
/// and the guest plays to the end. The host's link drops at 2 s, so note 20 comes during the cut.
fn lapsing_host() -> Net {
    let mut net = Net::duel();
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(60);
        net.sim(seat).total_notes = 200;
    }
    net.sim(HOST).play = Play::GaugeOut { notes: 20, ex: 120 };
    net.sim(HOST).clear = 5;
    net.sim(GUEST).play = Play::Finish { ex: 300 };
    net.start_round();
    net.advance_secs(2);
    net.disconnect(HOST);
    net
}

/// The host is back after `away` and is cut again 30 ms later, before the `State` it sent
/// reached the guest (held in flight for 100 ms, which the cut discards); it comes back 1 s
/// later and the round is played out.
fn back_and_cut_again(net: &mut Net, away: Duration) {
    net.advance(away);
    net.delay(HOST, GUEST, "state", Duration::from_millis(100));
    net.resume(HOST);
    net.advance_ms(30);
    net.disconnect(HOST);
    net.clear_delays();
    net.advance_secs(1);
    net.resume(HOST);
}

fn host_forfeited_once(net: &Net) {
    let forfeit = Outcome::Decided { winner: Some(GUEST), forfeits: vec![HOST] };
    assert_eq!(net.round_outcomes(HOST), vec![forfeit.clone()]);
    assert_eq!(net.round_outcomes(GUEST), vec![forfeit]);
    let results = net.snapshot(HOST).room.last_settled.expect("settled").results;
    let host = &results.iter().find(|(s, _)| *s == HOST).expect("host result").1;
    assert!(host.forfeited && host.clear.is_none(), "{host:?}");
}

/// Review 5, point 4 (the review's conditions): the host is away 16 s (a forfeit), is back and is
/// cut again 30 ms later before its `State` reached the guest, and is back 1 s after that. The
/// second return sent its result again, which the guest showed as a lamp (clear 5). The room has
/// the host as forfeited: no lamp.
#[test]
fn g4_no_lamp_for_a_host_that_forfeited_in_an_earlier_cut() {
    let mut net = lapsing_host();
    back_and_cut_again(&mut net, Duration::from_secs(16));
    net.advance_secs(120);
    assert_eq!(net.phase(), Phase::Finished);
    host_forfeited_once(&net);
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "end"]);
}

/// Review 5, point 4: the same at exactly `play_resume` (15 000 ms), which is a forfeit.
#[test]
fn g4_the_same_at_exactly_15000_ms() {
    let mut net = lapsing_host();
    back_and_cut_again(&mut net, Duration::from_millis(15_000));
    net.advance_secs(120);
    assert_eq!(net.phase(), Phase::Finished);
    host_forfeited_once(&net);
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "end"]);
}

/// Review 5, point 4 (comparison): at 14 999 ms the host did not forfeit: its result stands, and
/// the guest is shown its lamp (clear 5) once.
#[test]
fn g4_at_14999_ms_the_valid_lamp_is_shown_once() {
    let mut net = lapsing_host();
    back_and_cut_again(&mut net, Duration::from_millis(14_999));
    net.advance_secs(120);
    assert_eq!(net.phase(), Phase::Finished);
    let results = net.snapshot(HOST).room.last_settled.expect("settled");
    assert!(matches!(&results.outcome, Outcome::Decided { forfeits, .. } if forfeits.is_empty()));
    let host = &results.results.iter().find(|(s, _)| *s == HOST).expect("host result").1;
    assert_eq!(host.clear, Some(5));
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "result:5", "end"]);
}

/// Review 5, point 4 (comparison): the `State` of the first return reached the guest before the
/// second cut (the guest already shows the host as forfeited): no lamp, also before the change.
#[test]
fn g4_no_lamp_when_the_state_arrived_before_the_second_cut() {
    let mut net = lapsing_host();
    net.advance_secs(16);
    net.resume(HOST);
    net.advance_ms(300);
    let host = net.snapshot(GUEST).room.seats.into_iter().find(|s| s.seat == HOST).expect("seat");
    assert!(host.result.is_some_and(|r| r.forfeited), "precondition: the guest knows");
    net.disconnect(HOST);
    net.advance_secs(1);
    net.resume(HOST);
    net.advance_secs(120);
    assert_eq!(net.phase(), Phase::Finished);
    host_forfeited_once(&net);
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "end"]);
}

/// Review 5, point 4: a third return does not send the result either, and the host never sent
/// it at all.
#[test]
fn g4_a_third_return_does_not_send_it_either() {
    let mut net = lapsing_host();
    back_and_cut_again(&mut net, Duration::from_secs(16));
    for _ in 0..2 {
        net.delay(HOST, GUEST, "state", Duration::from_millis(100));
        net.advance_ms(30);
        net.disconnect(HOST);
        net.clear_delays();
        net.advance_secs(1);
        net.resume(HOST);
    }
    net.advance_secs(120);
    assert_eq!(net.phase(), Phase::Finished);
    host_forfeited_once(&net);
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "end"]);
    assert_eq!(net.sent(HOST, "result").len(), 0, "the host never sent its result");
}

// ---------------------------------------------------------------------------------------------
// Review 5, point 5: a device that could not start its own play ends its display without a lamp
// ---------------------------------------------------------------------------------------------

/// The host plays 5 s (clear 5), so its result is in before the start deadline (10 s). The guest
/// is released but never answers `PlayStarted`, so the attempt becomes void.
fn guest_that_never_starts() -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(HOST).clear = 5;
    net.sim(HOST).song = Duration::from_secs(5);
    net.sim(GUEST).on_release = OnRelease::Silent;
    net.start_round();
    for _ in 0..600 {
        if net.release_starts(GUEST) > 0 {
            break;
        }
        net.advance_ms(50);
    }
    assert!(net.release_starts(GUEST) > 0, "precondition: the guest was released");
    net
}

/// Review 5, point 5 (the review's conditions; this documents the exception to the guarantee of
/// `OpponentResult`): the guest is cut 1 s after its release and back 11 s later, its own start
/// deadline having passed in between. Its display of the host ends there (`begin`, `end`) with
/// no lamp, since it let the attempt go before the room had a result. The lamp is in the
/// `RoundFinished` it is given.
#[test]
fn g5_a_device_that_could_not_start_ends_the_display_without_the_lamp() {
    let mut net = guest_that_never_starts();
    net.advance_secs(1);
    net.disconnect(GUEST);
    net.advance_secs(11);
    net.resume(GUEST);
    net.advance_secs(30);
    for seat in [HOST, GUEST] {
        let rounds: Vec<_> = net
            .events(seat)
            .iter()
            .filter_map(|e| match e {
                ArenaEvent::RoundFinished { outcome, results, .. } => {
                    Some((outcome.clone(), results.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(rounds.len(), 1, "seat {seat}: {rounds:?}");
        assert!(
            matches!(&rounds[0].0, Outcome::Void { reason }
                if reason.seat == Some(GUEST) && reason.stage == Some(StartStage::Released)),
            "seat {seat}: {:?}",
            rounds[0].0
        );
    }
    let guest = net.events(GUEST).iter().find_map(|e| match e {
        ArenaEvent::RoundFinished { results, .. } => Some(results.clone()),
        _ => None,
    });
    let host = guest.expect("round").into_iter().find(|(s, _)| *s == HOST).expect("host").1;
    assert_eq!(host.clear, Some(5), "the lamp is in the results");
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "end"]);
}

/// Review 5, point 5 (comparison): the same guest that stays connected is shown the lamp, before
/// the end.
#[test]
fn g5_the_lamp_is_shown_when_the_device_stays_connected() {
    let mut net = guest_that_never_starts();
    net.advance_secs(40);
    assert_eq!(net.round_outcomes(GUEST).len(), 1);
    assert_eq!(shown_of(&net, GUEST, HOST), ["begin", "result:5", "end"]);
}
