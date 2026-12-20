//! Cancelling against starting: the seat's decision stays valid until the host answers.

mod common;

use bmz_arena::{Action, ArenaCommand, ArenaEvent, Input};
use bmz_arena_proto::{ErrorCode, PeerMessage, Phase};
use common::*;

fn guest_picks(net: &mut Net) {
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
}

fn ready_of(net: &Net, seat: u8) -> bool {
    net.snapshot(HOST).room.seats.iter().find(|s| s.seat == seat).expect("seat").ready
}

#[test]
fn picker_cancel_withdraws_and_clears_all_ready() {
    let mut net = Net::duel();
    let round = net.snapshot(HOST).room.round;
    net.propose(HOST, true).expect("propose");
    assert_eq!(net.phase(), Phase::Confirm);
    net.back(HOST).expect("cancel");
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Idle);
    assert!(room.seats.iter().all(|s| !s.ready));
    assert_eq!((room.round, room.picker), (round, HOST));
    assert!(!net.snapshot(HOST).locked);
    net.advance_secs(30);
    net.assert_quiescent();
}

#[test]
fn guest_picker_stays_locked_until_the_cancel_is_answered() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.propose(GUEST, true).expect("propose");
    assert!(net.snapshot(GUEST).locked);
    net.hold_between(HOST, GUEST, "action_result");
    let id = net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    net.settle();
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Idle, "the state already shows the cancel");
    assert!(net.snapshot(GUEST).locked, "locked until the answer");
    assert!(net.result(GUEST, id).is_none());
    net.release_held();
    assert_eq!(net.result(GUEST, id), Some(Ok(())));
    assert!(!net.snapshot(GUEST).locked);
    assert!(!net.snapshot(GUEST).cancelling);
    net.advance_secs(30);
    net.assert_quiescent();
}

#[test]
fn non_picker_unready_keeps_the_proposal() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.propose(GUEST, false).expect("propose");
    net.decide(HOST).expect("accept");
    let attempt = net.attempt_id().expect("attempt");
    assert_eq!(net.phase(), Phase::Confirm);
    net.back(HOST).expect("take back");
    assert_eq!(net.phase(), Phase::Confirm);
    assert_eq!(net.attempt_id(), Some(attempt));
    assert!(!ready_of(&net, HOST));
    net.decide(HOST).expect("accept the same attempt again");
    assert_eq!(net.attempt_id(), Some(attempt));
    assert!(ready_of(&net, HOST));
}

#[test]
fn cancel_before_load_aborts_everyone() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.hold_between(GUEST, HOST, "prepared");
    net.decide(GUEST).expect("accept");
    assert_eq!(net.phase(), Phase::Starting);
    net.back(HOST).expect("cancel");
    net.release_held();
    net.advance_secs(30);
    for seat in [HOST, GUEST] {
        assert!(net.count_events(seat, |e| matches!(e, ArenaEvent::AbortStart { .. })) >= 1);
        assert_eq!(net.start_charts(seat), 0);
    }
    assert_eq!(net.count_sent("load"), 0);
    net.assert_quiescent();
}

#[test]
fn cancel_after_load_is_rejected_and_the_start_goes_on() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.hold_between(GUEST, HOST, "start_ready");
    net.decide(GUEST).expect("accept");
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    assert_eq!(net.back(GUEST), Err(ErrorCode::AlreadyLoading));
    assert!(net.snapshot(GUEST).locked, "the decision still stands");
    net.release_held();
    net.advance_secs(2);
    assert_eq!(net.phase(), Phase::Playing);
    for seat in [HOST, GUEST] {
        assert_eq!(net.start_charts(seat), 1);
        assert_eq!(net.release_starts(seat), 1);
    }
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
}

#[test]
fn no_play_starts_before_every_seat_is_held() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Complete(std::time::Duration::from_secs(30));
    net.start_round();
    net.advance_secs(29);
    assert_eq!(net.phase(), Phase::Starting);
    assert!(net.node(HOST).sim.held, "the host waits at the hold");
    assert_eq!(net.release_starts(HOST), 0);
    assert_eq!(net.release_starts(GUEST), 0);
    net.advance_secs(2);
    assert_eq!(net.release_starts(HOST), 1);
    assert_eq!(net.release_starts(GUEST), 1);
    assert_eq!(net.phase(), Phase::Playing);
}

#[test]
fn back_during_pending_proposal_is_sent_once_after_acceptance() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.hold_between(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    let propose = net.act_nowait(GUEST, Action::Propose { chart: chart(), options, ready: false });
    let first = net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    let second = net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    net.settle();
    assert_eq!(net.result(GUEST, second), Some(Err(ErrorCode::Busy)));
    assert!(net.result(GUEST, first).is_none(), "the first one is kept back");
    net.release_held();
    net.advance_secs(1);
    assert_eq!(net.result(GUEST, propose), Some(Ok(())));
    assert_eq!(net.result(GUEST, first), Some(Ok(())));
    assert_eq!(net.sent(GUEST, "cancel").len(), 1);
    assert_eq!(net.phase(), Phase::Idle);
    assert!(!net.snapshot(GUEST).locked);
    net.advance_secs(30);
    net.assert_quiescent();
}

#[test]
fn back_during_rejected_proposal_is_dropped() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    // The guest has not heard that the host is busy.
    net.hold_between(HOST, GUEST, "state");
    net.set_scene(HOST, bmz_arena_proto::Scene::Play);
    net.hold_between(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    let propose = net.act_nowait(GUEST, Action::Propose { chart: chart(), options, ready: false });
    let back = net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    net.settle();
    net.release_held();
    net.advance_secs(1);
    assert_eq!(net.result(GUEST, propose), Some(Err(ErrorCode::PeerBusy)));
    assert_eq!(net.result(GUEST, back), Some(Ok(())));
    assert_eq!(net.sent(GUEST, "cancel").len(), 0);
    assert!(!net.snapshot(GUEST).locked);
    assert!(!net.snapshot(GUEST).cancelling);
    // The next proposal is not affected by the dropped cancel.
    net.set_scene(HOST, bmz_arena_proto::Scene::Select);
    assert_eq!(net.propose(GUEST, false), Ok(()));
    assert_eq!(net.phase(), Phase::Confirm);
}

#[test]
fn stale_cancel_result_does_not_unlock_a_new_proposal() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.propose(GUEST, false).expect("propose");
    net.drop_next(HOST, GUEST, "action_result");
    let cancel = net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    net.settle();
    let old = net
        .log
        .iter()
        .rev()
        .find_map(|(f, _, m)| match m {
            PeerMessage::ActionResult { .. } if *f == HOST => Some(m.clone()),
            _ => None,
        })
        .expect("the lost answer");
    net.input(GUEST, Input::Command(ArenaCommand::Sync));
    net.settle();
    assert_eq!(net.result(GUEST, cancel), Some(Ok(())));
    net.hold_between(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    net.act_nowait(GUEST, Action::Propose { chart: chart(), options, ready: false });
    net.settle();
    assert!(net.snapshot(GUEST).locked);
    net.inject(GUEST, HOST, old);
    assert!(net.snapshot(GUEST).locked, "the old answer is ignored");
    net.release_held();
    assert!(net.snapshot(GUEST).locked, "the new proposal stands");
}

#[test]
fn duplicate_request_gets_the_same_answer() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.propose(GUEST, false).expect("propose");
    let attempt_id = net.attempt_id().expect("attempt");
    let revision = net.node(HOST).session.revision();
    let options = net.sim(HOST).options.clone();
    for _ in 0..2 {
        net.input(
            HOST,
            Input::Command(ArenaCommand::Action {
                request_id: 77,
                expected_revision: revision,
                action: Action::Ready { attempt_id, ready: true, options: Some(options.clone()) },
            }),
        );
        net.settle();
    }
    let answers: Vec<_> = net
        .events(HOST)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::ActionResult { request_id: 77, ok, .. } => Some(*ok),
            _ => None,
        })
        .collect();
    assert_eq!(answers, vec![true, true]);
    assert_eq!(net.start_charts(HOST), 1, "the start happened once");
}

#[test]
fn same_request_id_with_other_content_is_refused() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.propose(GUEST, false).expect("propose");
    let attempt_id = net.attempt_id().expect("attempt");
    let revision = net.node(HOST).session.revision();
    let options = net.sim(HOST).options.clone();
    net.input(
        HOST,
        Input::Command(ArenaCommand::Action {
            request_id: 5,
            expected_revision: revision,
            action: Action::Ready { attempt_id, ready: true, options: Some(options) },
        }),
    );
    net.input(
        HOST,
        Input::Command(ArenaCommand::Action {
            request_id: 5,
            expected_revision: revision,
            action: Action::Ready { attempt_id, ready: false, options: None },
        }),
    );
    net.settle();
    assert_eq!(net.result(HOST, 5), Some(Err(ErrorCode::DuplicateRequest)));
}

#[test]
fn stale_revision_is_refused() {
    let mut net = Net::duel();
    let sent = net.log.len();
    let options = net.sim(HOST).options.clone();
    net.input(
        HOST,
        Input::Command(ArenaCommand::Action {
            request_id: 1,
            expected_revision: 0,
            action: Action::Propose { chart: chart(), options, ready: true },
        }),
    );
    net.settle();
    assert_eq!(net.result(HOST, 1), Some(Err(ErrorCode::StaleState)));
    assert_eq!(net.log.len(), sent);
    assert_eq!(net.phase(), Phase::Idle);
}

#[test]
fn leave_is_refused_while_decided() {
    // While a start is running.
    let mut net = Net::duel();
    net.start_round();
    assert_eq!(net.act(HOST, Action::Leave), Err(ErrorCode::Decided));
    assert_eq!(net.act(GUEST, Action::Leave), Err(ErrorCode::Decided));

    // While a proposal waits for its answer, and while a cancel does.
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.hold_between(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    net.act_nowait(GUEST, Action::Propose { chart: chart(), options, ready: false });
    net.settle();
    assert_eq!(net.act(GUEST, Action::Leave), Err(ErrorCode::Decided));
    net.release_held();
    net.hold_between(HOST, GUEST, "action_result");
    net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    net.settle();
    assert!(net.snapshot(GUEST).cancelling);
    assert_eq!(net.act(GUEST, Action::Leave), Err(ErrorCode::Decided));
    net.release_held();
    assert_eq!(net.act(GUEST, Action::Leave), Ok(()));
    assert_eq!(net.node(GUEST).leave_requests, 1);
}
