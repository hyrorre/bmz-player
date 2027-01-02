//! One lost message at a time (design document section 12, row 1): every reservation, hold wait
//! and result wait must be resolved by a deadline. Each test ends with `assert_quiescent()`.

mod common;

use bmz_arena::{Action, ArenaCommand, ArenaEvent, Input};
use bmz_arena_proto::{ErrorCode, Outcome, Phase, SeatLink, StartStage};
use common::*;

/// Finishes round 1 so that the guest is the picker.
fn guest_picks(net: &mut Net) {
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
    net.sim(HOST).processed_notes = 0;
    net.sim(GUEST).processed_notes = 0;
}

fn link(net: &Net, seat: u8) -> SeatLink {
    net.snapshot(HOST).room.seats.iter().find(|s| s.seat == seat).expect("seat").link
}

fn last_notice(net: &Net) -> Option<(ErrorCode, Option<u8>)> {
    net.snapshot(HOST).room.notice.map(|n| (n.code, n.seat))
}

#[test]
fn lost_have_withdraws_after_10s() {
    let mut net = Net::duel();
    net.drop_next(GUEST, HOST, "have");
    net.propose(HOST, true).expect("propose");
    net.advance_secs(9);
    assert_eq!(net.phase(), Phase::Proposed);
    net.advance_secs(2);
    assert_eq!(last_notice(&net).map(|n| n.0), Some(ErrorCode::ChartNotFound));
    net.advance_secs(30);
    net.assert_quiescent();
}

#[test]
fn lost_ready_action_result_does_not_stop_the_start() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.drop_next(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    let attempt_id = net.attempt_id().expect("attempt");
    let request =
        net.act_nowait(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options) });
    net.settle();
    assert!(net.result(GUEST, request).is_none(), "the answer was lost");
    net.advance_secs(6);
    assert_eq!(net.result(GUEST, request), Some(Ok(())));
    assert!(net.node(GUEST).disconnects.is_empty());
    assert!(net.sent(GUEST, "sync").len() == 1, "one Sync");
    net.advance_secs(40);
    assert_eq!(net.phase(), Phase::Finished);
    net.assert_quiescent_in(Phase::Finished);
}

#[test]
fn lost_propose_times_out_after_one_sync() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.drop_next(GUEST, HOST, "propose");
    let options = net.sim(GUEST).options.clone();
    let request = net.act_nowait(GUEST, Action::Propose { chart: chart(), options, ready: false });
    net.settle();
    assert!(net.snapshot(GUEST).locked);
    net.advance_secs(6);
    assert_eq!(net.result(GUEST, request), Some(Err(ErrorCode::Timeout)));
    assert!(!net.snapshot(GUEST).locked);
    assert!(net.node(GUEST).disconnects.is_empty());
    assert_eq!(net.phase(), Phase::Idle);
    assert_eq!(net.snapshot(GUEST).room.attempt.map(|a| a.attempt_id), None);
    net.assert_quiescent();
}

#[test]
fn lost_propose_and_everything_after_it_disconnects() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.drop_next(GUEST, HOST, "propose");
    net.block(HOST, GUEST);
    let options = net.sim(GUEST).options.clone();
    let request = net.act_nowait(GUEST, Action::Propose { chart: chart(), options, ready: false });
    net.advance_secs(4);
    assert!(net.node(GUEST).disconnects.is_empty());
    net.advance_secs(1);
    assert_eq!(net.sent(GUEST, "sync").len(), 1);
    assert!(net.node(GUEST).disconnects.is_empty());
    net.advance_secs(6);
    assert_eq!(net.node(GUEST).disconnects, vec![ErrorCode::Timeout]);
    assert_eq!(net.result(GUEST, request), Some(Err(ErrorCode::Timeout)));
    assert!(!net.snapshot(GUEST).locked);
}

#[test]
fn lost_prepare_is_aborted_by_the_host_after_5s() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.drop_next(HOST, GUEST, "prepare");
    net.decide(GUEST).expect("accept");
    net.advance_secs(4);
    assert_eq!(net.phase(), Phase::Starting);
    net.advance_secs(2);
    let aborts = net.aborts();
    assert_eq!(aborts[0].2.code, ErrorCode::Timeout);
    assert_eq!(aborts[0].2.seat, Some(GUEST));
    assert_eq!(aborts[0].2.stage, Some(StartStage::Preparing));
    net.advance_secs(10);
    net.assert_quiescent();
    assert_eq!(net.start_charts(HOST) + net.start_charts(GUEST), 0);
}

#[test]
fn lost_prepared_is_aborted_by_the_host_after_5s() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.drop_next(GUEST, HOST, "prepared");
    net.decide(GUEST).expect("accept");
    net.advance_secs(6);
    assert_eq!(net.aborts()[0].2.code, ErrorCode::Timeout);
    assert_eq!(net.aborts()[0].2.seat, Some(GUEST));
    assert!(net.node(GUEST).sim.history.iter().any(|e| matches!(e, ArenaEvent::AbortStart { .. })));
    net.advance_secs(10);
    net.assert_quiescent();
}

#[test]
fn lost_load_is_resent_with_the_next_beat() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.drop_next(HOST, GUEST, "load");
    net.decide(GUEST).expect("accept");
    net.advance_secs(4);
    assert_eq!(net.phase(), Phase::Starting);
    assert_eq!(net.start_charts(GUEST), 0);
    net.advance_secs(2);
    assert_eq!(net.start_charts(GUEST), 1, "the Load came with the Beat");
    assert!(net.sent(GUEST, "start_failed").is_empty());
    net.advance_secs(60);
    assert_eq!(net.phase(), Phase::Finished);
    net.assert_quiescent_in(Phase::Finished);
}

#[test]
fn lost_load_is_given_up_by_the_guest_after_10s() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.drop_all_between(HOST, GUEST, "load");
    net.decide(GUEST).expect("accept");
    net.advance_secs(9);
    assert_eq!(net.phase(), Phase::Starting);
    net.advance_secs(2);
    let failed = net.sent(GUEST, "start_failed");
    assert_eq!(failed.len(), 1);
    net.advance_secs(60);
    assert_eq!(net.release_starts(HOST), 0);
    net.assert_quiescent();
}

#[test]
fn lost_start_ready_is_aborted_by_the_host_after_60s() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.drop_all_between(GUEST, HOST, "start_ready");
    net.decide(GUEST).expect("accept");
    net.advance_secs(59);
    assert_eq!(net.phase(), Phase::Starting);
    net.advance_secs(3);
    let aborts = net.aborts();
    assert_eq!(aborts[0].2.code, ErrorCode::Timeout);
    assert_eq!(aborts[0].2.stage, Some(StartStage::Loading));
    net.advance_secs(30);
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0);
    net.assert_quiescent();
}

#[test]
fn lost_release_voids_the_attempt_after_10s() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.drop_all_between(HOST, GUEST, "release");
    let before = net.snapshot(HOST).room.scores.clone();
    net.decide(GUEST).expect("accept");
    net.advance_secs(1);
    assert_eq!(net.release_starts(HOST), 1);
    assert_eq!(net.release_starts(GUEST), 0);
    net.advance_secs(11);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Finished);
    match room.attempt.and_then(|a| a.outcome) {
        Some(Outcome::Void { reason }) => assert_eq!(reason.code, ErrorCode::Timeout),
        other => panic!("expected a void attempt, got {other:?}"),
    }
    assert!(net.aborts().iter().any(|(_, to, _)| *to == bmz_arena::Recipient::Seat(GUEST)));
    assert!(net.node(GUEST).sim.is_clear());
    net.advance_secs(30);
    assert_eq!(room.scores, before);
    assert_eq!(net.snapshot(HOST).room.scores, before);
    assert!(net.node(HOST).sim.processed_notes > 0, "the host's play is not stopped");
    net.assert_quiescent_in(Phase::Finished);
}

#[test]
fn lost_started_voids_the_attempt_and_the_started_seat_keeps_playing() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.drop_all_between(GUEST, HOST, "started");
    net.decide(GUEST).expect("accept");
    net.advance_secs(12);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Finished);
    assert!(matches!(room.attempt.and_then(|a| a.outcome), Some(Outcome::Void { .. })));
    net.advance_secs(30);
    assert_eq!(net.node(GUEST).sim.processed_notes, 200, "the guest plays to the end");
    assert_eq!(net.snapshot(HOST).room.scores.iter().map(|s| s.wins).sum::<u32>(), 0);
    net.assert_quiescent_in(Phase::Finished);
}

#[test]
fn lost_first_abort_is_covered_by_the_state() {
    let mut net = Net::duel();
    {
        let sim = net.sim(HOST);
        sim.report_status = false;
        sim.on_prepare = Resp::Reject(ErrorCode::NotInSelect);
    }
    net.propose(HOST, true).expect("propose");
    net.drop_next(HOST, GUEST, "abort");
    net.decide(GUEST).expect("accept");
    // The `State` that shows the attempt over makes the guest drop its reservation.
    net.advance_secs(1);
    net.assert_quiescent();
}

/// Outside the relay's guarantee: the `Abort` and the `State` are both lost for a while; the next
/// `Beat` carries the `Abort` again.
#[test]
fn lost_abort_and_state_are_resent_with_the_next_beat() {
    let mut net = Net::duel();
    {
        let sim = net.sim(HOST);
        sim.report_status = false;
        sim.on_prepare = Resp::Reject(ErrorCode::NotInSelect);
    }
    net.propose(HOST, true).expect("propose");
    net.drop_all_between(HOST, GUEST, "abort");
    net.drop_all_between(HOST, GUEST, "state");
    let attempt_id = net.attempt_id().expect("attempt");
    let options = net.node(GUEST).sim.options.clone();
    net.act_nowait(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options) });
    net.advance_secs(1);
    assert!(!net.node(GUEST).sim.is_clear(), "precondition: the guest still holds the reservation");
    net.clear_drops();
    net.advance_secs(6);
    net.assert_quiescent();
    assert!(net.sent(HOST, "abort").len() >= 2, "the Abort was sent again");
}

fn unconfirmed_setup() -> Net {
    let mut net = Net::duel();
    // The host's player never answers the reservation: the host aborts by its deadline, and
    // everything it sends to the guest from then on is lost.
    net.sim(HOST).on_prepare = Resp::Silent;
    net.propose(HOST, true).expect("propose");
    net.decide(GUEST).expect("accept");
    net.drop_all_between(HOST, GUEST, "abort");
    net.drop_all_between(HOST, GUEST, "state");
    net
}

#[test]
fn lost_abort_and_state_leave_the_seat_unconfirmed_until_it_answers() {
    let mut net = unconfirmed_setup();
    net.sim(GUEST).ack_cancel = false;
    net.advance_secs(11);
    assert_eq!(net.phase(), Phase::Idle);
    assert_eq!(link(&net, GUEST), SeatLink::Unconfirmed);
    assert_eq!(net.propose(HOST, true), Err(ErrorCode::PeerUnconfirmed));
    // The guest gives up its reservation by its own deadline, without the host's help.
    net.advance_secs(10);
    assert!(net.node(GUEST).sim.is_clear());
    assert_eq!(link(&net, GUEST), SeatLink::Unconfirmed);
    // Its player answers late and delivery is back: the next `Beat` carries the `Abort`, which
    // the guest (it holds nothing of the attempt) answers.
    net.clear_drops();
    let attempt_id = net
        .node(GUEST)
        .sim
        .history
        .iter()
        .find_map(|e| match e {
            ArenaEvent::AbortStart { attempt_id, .. } => Some(*attempt_id),
            _ => None,
        })
        .expect("the guest was told to abort");
    net.input(GUEST, Input::Command(ArenaCommand::StartCancelled { attempt_id }));
    net.settle();
    net.advance_secs(6);
    assert_eq!(link(&net, GUEST), SeatLink::Connected);
    assert_eq!(net.propose(HOST, true), Ok(()));
}

#[test]
fn lost_aborted_leaves_the_seat_unconfirmed_until_a_sync() {
    let mut net = unconfirmed_setup();
    net.drop_all_between(GUEST, HOST, "aborted");
    net.advance_secs(20);
    assert_eq!(link(&net, GUEST), SeatLink::Unconfirmed);
    assert_eq!(net.propose(HOST, true), Err(ErrorCode::PeerUnconfirmed));
    assert!(net.node(GUEST).sim.is_clear(), "the guest dropped its reservation by itself");
    net.clear_drops();
    net.input(GUEST, Input::Command(ArenaCommand::Sync));
    net.settle();
    assert_eq!(link(&net, GUEST), SeatLink::Connected);
    net.advance_secs(1);
    assert_eq!(net.propose(HOST, true), Ok(()));
}

#[test]
fn lost_first_result_is_resent() {
    let mut net = Net::duel();
    net.drop_next(GUEST, HOST, "result");
    net.start_round();
    net.advance_secs(30);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Finished);
    assert_eq!(room.scores.iter().map(|s| s.wins).sum::<u32>() + room.draws, 1);
    assert!(net.sent(GUEST, "result").len() >= 2);
    assert_eq!(net.round_finished(HOST), 1);
    net.assert_quiescent_in(Phase::Finished);
}

#[test]
fn lost_result_with_a_complete_judge_track_is_decided_by_the_track() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.drop_all_between(GUEST, HOST, "result");
    net.start_round();
    net.advance_secs(60);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Finished);
    assert_eq!(
        room.attempt.and_then(|a| a.outcome),
        Some(Outcome::Decided { winner: Some(HOST), forfeits: vec![] })
    );
    net.assert_quiescent_in(Phase::Finished);
}

#[test]
fn lost_result_and_judges_void_the_attempt() {
    let mut net = Net::duel();
    net.drop_all_between(GUEST, HOST, "result");
    net.drop_all_between(GUEST, HOST, "judges");
    net.start_round();
    net.advance_secs(60);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Finished);
    match room.attempt.and_then(|a| a.outcome) {
        Some(Outcome::Void { reason }) => assert_eq!(reason.code, ErrorCode::ResultMissing),
        other => panic!("expected a void attempt, got {other:?}"),
    }
    assert_eq!(room.scores.iter().map(|s| s.wins).sum::<u32>(), 0);
    net.assert_quiescent_in(Phase::Finished);
}

/// The guest does not have the proposed chart, and the room says so.
fn guest_without_the_chart() -> Net {
    let mut net = Net::duel();
    net.drop_next(GUEST, HOST, "have");
    net.propose(HOST, true).expect("propose");
    net.advance_secs(11);
    assert_eq!(last_notice(&net), Some((ErrorCode::ChartNotFound, Some(GUEST))));
    net
}

/// The notice is about one device: it stays while that one is only cut off, and goes when it
/// leaves the seat, so the next one there is not said to lack the chart.
#[test]
fn a_missing_chart_notice_goes_with_the_device() {
    let mut net = guest_without_the_chart();
    net.disconnect(GUEST);
    net.advance_secs(5);
    assert_eq!(last_notice(&net), Some((ErrorCode::ChartNotFound, Some(GUEST))));
    net.resume(GUEST);
    net.advance_secs(1);
    assert_eq!(last_notice(&net), Some((ErrorCode::ChartNotFound, Some(GUEST))));

    net.rejoin(GUEST);
    net.advance_secs(1);
    assert_eq!(last_notice(&net), None);
    assert_eq!(net.snapshot(GUEST).room.notice, None);

    // Also when the seat changed while the host was away.
    let mut net = guest_without_the_chart();
    net.disconnect(HOST);
    net.rejoin(GUEST);
    net.advance_secs(2);
    net.resume(HOST);
    net.advance_secs(2);
    assert_eq!(last_notice(&net), None);
    assert_eq!(net.snapshot(GUEST).room.notice, None);
}

/// The same while the abort still waits for that device: the reason noted again when the abort
/// ends is not one of the device that sits there by then.
#[test]
fn a_missing_chart_notice_of_an_abort_goes_with_the_device() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Fail(ErrorCode::ChartNotFound);
    net.sim(HOST).ack_cancel = false;
    net.start_round();
    net.advance_secs(1);
    assert_eq!(last_notice(&net), Some((ErrorCode::ChartNotFound, Some(GUEST))));
    assert_eq!(net.phase(), Phase::Aborting, "the abort is not over");
    net.rejoin(GUEST);
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Idle);
    assert_eq!(last_notice(&net), None);
}
