//! Cancelling against starting: the seat's decision stays valid until the host answers.

mod common;

use bmz_arena::{Action, ArenaCommand, ArenaEvent, Input};
use bmz_arena_proto::{AttemptId, ErrorCode, PeerMessage, Phase, RoomSettings, RuleOptions};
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

/// Sends `action` with `expected_revision` as given and returns (request id, answer).
fn act_at(net: &mut Net, seat: u8, expected_revision: u64, action: Action) -> u64 {
    let request_id = 1000 + net.log.len() as u64;
    net.input(seat, Input::Command(ArenaCommand::Action { request_id, expected_revision, action }));
    net.settle();
    request_id
}

fn settings(rounds: u32) -> Action {
    Action::SetSettings { settings: RoomSettings { rounds, ..RoomSettings::default() } }
}

/// Review 4, point 7: the host changes the rounds to 5 with the revision it has; the revision of
/// the answer is the one `snapshot()` gives right after.
#[test]
fn f7_the_revision_of_an_answer_is_the_one_of_the_snapshot_after_it() {
    let mut net = Net::duel();
    let at = net.node(HOST).session.revision();
    let id = act_at(&mut net, HOST, at, settings(5));
    assert_eq!(net.result(HOST, id), Some(Ok(())));
    assert_eq!(net.snapshot(HOST).room.settings.rounds, 5);
    assert_eq!(net.result_revision(HOST, id), Some(net.snapshot(HOST).revision));
}

/// Review 4, point 7: the revision of the answer is used for the next action as it is.
#[test]
fn f7_the_revision_of_an_answer_can_be_used_for_the_next_action() {
    let mut net = Net::duel();
    let at = net.node(HOST).session.revision();
    let first = act_at(&mut net, HOST, at, settings(5));
    let revision = net.result_revision(HOST, first).expect("an answer");
    let second = act_at(&mut net, HOST, revision, settings(6));
    assert_eq!(net.result(HOST, second), Some(Ok(())));
    assert_eq!(net.snapshot(HOST).room.settings.rounds, 6);
}

/// Review 4, point 7: the same for a rule change in `Idle` and for `NextRound` in `Finished`,
/// which also make no `Act`.
#[test]
fn f7_the_same_for_set_rules_and_next_round() {
    let mut net = Net::duel();
    let at = net.node(HOST).session.revision();
    let rules = Action::SetRules { rules: RuleOptions::default(), require_same_layout: true };
    let first = act_at(&mut net, HOST, at, rules);
    assert_eq!(net.result(HOST, first), Some(Ok(())));
    assert_eq!(net.result_revision(HOST, first), Some(net.snapshot(HOST).revision));
    let revision = net.result_revision(HOST, first).expect("an answer");
    let next = act_at(&mut net, HOST, revision, settings(7));
    assert_eq!(net.result(HOST, next), Some(Ok(())));

    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    let at = net.node(HOST).session.revision();
    let next = act_at(&mut net, HOST, at, Action::NextRound);
    assert_eq!(net.result(HOST, next), Some(Ok(())));
    assert_eq!(net.result_revision(HOST, next), Some(net.snapshot(HOST).revision));
    let revision = net.result_revision(HOST, next).expect("an answer");
    let after = act_at(&mut net, HOST, revision, settings(9));
    assert_eq!(net.result(HOST, after), Some(Ok(())));
}

/// Review 4, point 7: a refusal also reports the revision of the room it was refused in.
#[test]
fn f7_a_refused_action_reports_the_current_revision() {
    let mut net = Net::duel();
    let id = act_at(&mut net, HOST, 0, settings(5));
    assert_eq!(net.result(HOST, id), Some(Err(ErrorCode::StaleState)));
    assert_eq!(net.result_revision(HOST, id), Some(net.snapshot(HOST).revision));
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

// ---------------------------------------------------------------------------------------------
// Review 3, point 3: the success of a request is only what the host answered
// ---------------------------------------------------------------------------------------------

fn propose_action(net: &Net, ready: bool) -> Action {
    Action::Propose { chart: chart(), options: net.node(GUEST).sim.options.clone(), ready }
}

/// The guest picks, proposes and presses cancel while the answer is awaited; then the host's link
/// drops and the `Propose` is lost with it. Returns the request ids of the proposal and the cancel.
fn proposal_and_cancel_lost_with_the_hosts_link(net: &mut Net) -> (u64, u64) {
    net.hold_between(GUEST, HOST, "propose");
    let action = propose_action(net, false);
    let propose = net.act_nowait(GUEST, action);
    let cancel = net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    net.settle();
    assert!(net.result(GUEST, propose).is_none(), "precondition: no answer yet");
    net.disconnect(HOST);
    net.release_held();
    (propose, cancel)
}

fn count_of(net: &Net, seat: u8, pred: fn(&ArenaEvent) -> bool) -> usize {
    net.count_events(seat, pred)
}

fn is_prepare(e: &ArenaEvent) -> bool {
    matches!(e, ArenaEvent::PrepareStart { .. })
}

fn is_query(e: &ArenaEvent) -> bool {
    matches!(e, ArenaEvent::QueryChart { .. })
}

fn index_of_result(net: &Net, seat: u8, request_id: u64) -> usize {
    net.events(seat)
        .iter()
        .position(
            |e| matches!(e, ArenaEvent::ActionResult { request_id: id, .. } if *id == request_id),
        )
        .expect("an answer")
}

/// The host's first message when it is back is a `State` of an idle room, before anything of the
/// guest's resent proposal. The state must not answer the cancel: the proposal is still to be
/// decided, and the cancel goes after it.
#[test]
fn a_cancel_behind_a_proposal_lost_with_the_hosts_link_is_answered_by_the_host() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    let prepared = [count_of(&net, HOST, is_prepare), count_of(&net, GUEST, is_prepare)];
    let (propose, cancel) = proposal_and_cancel_lost_with_the_hosts_link(&mut net);
    net.advance_secs(2);
    net.resume(HOST);
    net.advance_secs(1);
    assert_eq!(net.result(GUEST, propose), Some(Ok(())));
    assert_eq!(net.result(GUEST, cancel), Some(Ok(())));
    assert!(
        index_of_result(&net, GUEST, cancel) > index_of_result(&net, GUEST, propose),
        "the cancel is answered after the proposal"
    );
    assert_eq!(net.sent(GUEST, "cancel").len(), 1, "the cancel went to the accepted attempt");
    for (seat, before) in [(HOST, prepared[0]), (GUEST, prepared[1])] {
        assert_eq!(net.snapshot(seat).room.phase, Phase::Idle);
        assert_eq!(count_of(&net, seat, is_prepare), before, "no start was made");
    }
    let notice = net.snapshot(HOST).room.notice.expect("a notice");
    assert_eq!(notice.code, ErrorCode::Cancelled);
    net.advance_secs(30);
    net.assert_quiescent();
}

/// The same while the guest's resent `Propose` and `Sync` have not arrived yet: nothing is
/// answered by the state alone.
#[test]
fn no_cancel_answer_before_the_host_processed_the_proposal() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    let prepared = [count_of(&net, HOST, is_prepare), count_of(&net, GUEST, is_prepare)];
    let (propose, cancel) = proposal_and_cancel_lost_with_the_hosts_link(&mut net);
    net.advance_secs(2);
    net.hold_between(GUEST, HOST, "propose");
    net.hold_between(GUEST, HOST, "sync");
    net.resume(HOST);
    net.advance_secs(1);
    assert!(net.result(GUEST, cancel).is_none(), "the cancel is not answered by a state");
    assert!(net.result(GUEST, propose).is_none());
    assert!(net.snapshot(GUEST).cancelling);
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Idle, "the state is taken");
    net.release_held();
    net.advance_secs(1);
    assert_eq!(net.result(GUEST, propose), Some(Ok(())));
    assert_eq!(net.result(GUEST, cancel), Some(Ok(())));
    assert_eq!(net.sent(GUEST, "cancel").len(), 1);
    for (seat, before) in [(HOST, prepared[0]), (GUEST, prepared[1])] {
        assert_eq!(net.snapshot(seat).room.phase, Phase::Idle);
        assert_eq!(count_of(&net, seat, is_prepare), before, "no start was made");
    }
    net.advance_secs(30);
    net.assert_quiescent();
}

/// The proposal the host refuses after it is back is not made, so there is nothing to cancel.
#[test]
fn a_proposal_refused_after_the_hosts_return_drops_the_queued_cancel() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    let (propose, cancel) = proposal_and_cancel_lost_with_the_hosts_link(&mut net);
    net.set_scene(HOST, bmz_arena_proto::Scene::Play);
    net.advance_secs(2);
    net.resume(HOST);
    net.advance_secs(1);
    assert_eq!(net.result(GUEST, propose), Some(Err(ErrorCode::PeerBusy)));
    assert_eq!(net.result(GUEST, cancel), Some(Ok(())));
    assert_eq!(net.sent(GUEST, "cancel").len(), 0);
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Idle);
}

/// When the guest's own link drops, nothing is known of the request: it fails, and so does the
/// cancel queued behind it (the proposal may be in force at the host).
#[test]
fn a_queued_cancel_fails_when_the_guests_own_link_drops() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.hold_between(HOST, GUEST, "action_result");
    let action = propose_action(&net, false);
    let propose = net.act_nowait(GUEST, action);
    let cancel = net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    net.settle();
    net.disconnect(GUEST);
    net.release_held();
    assert_eq!(net.result(GUEST, propose), Some(Err(ErrorCode::Disconnected)));
    assert_eq!(net.result(GUEST, cancel), Some(Err(ErrorCode::Disconnected)));
    net.advance_secs(3);
    net.resume(GUEST);
    net.advance_secs(5);
    for seat in [HOST, GUEST] {
        assert_eq!(net.snapshot(seat).room.phase, Phase::Idle, "the host withdrew the proposal");
    }
    net.advance_secs(30);
    net.assert_quiescent();
}

/// Outside the relay's guarantee (a `Sync` that overtakes the request it names): the answer the
/// host gave through the `Sync` is the one that holds, and the request is not carried out when it
/// arrives afterwards.
#[test]
fn a_request_named_in_a_sync_is_never_processed_later() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    let queried = count_of(&net, HOST, is_query);
    net.hold_between(GUEST, HOST, "propose");
    let action = propose_action(&net, false);
    let propose = net.act_nowait(GUEST, action);
    net.settle();
    net.advance_secs(6);
    assert_eq!(net.result(GUEST, propose), Some(Err(ErrorCode::Timeout)));
    net.release_held();
    net.advance_secs(1);
    assert_eq!(net.snapshot(HOST).room.phase, Phase::Idle, "the proposal was not carried out");
    assert_eq!(count_of(&net, HOST, is_query), queried, "no chart was asked for");
    assert_eq!(net.result(GUEST, propose), Some(Err(ErrorCode::Timeout)));
}

/// Outside the relay's guarantee (a lost `ActionResult`): the `Sync` brings the answer again from
/// the host's record, and the request is not sent again.
#[test]
fn a_lost_answer_is_given_again_with_the_sync() {
    let mut net = Net::duel();
    net.propose(HOST, false).expect("propose");
    let attempt_id = net.attempt_id().expect("attempt");
    net.drop_next(HOST, GUEST, "action_result");
    let options = net.node(GUEST).sim.options.clone();
    let ready =
        net.act_nowait(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options) });
    net.settle();
    assert!(net.result(GUEST, ready).is_none(), "precondition: the answer was lost");
    net.advance_secs(6);
    assert_eq!(net.result(GUEST, ready), Some(Ok(())));
    assert_eq!(net.sent(GUEST, "ready").len(), 1, "the request itself was not sent again");
}

/// Sends `action` under a fixed `request_id` with the room's current revision.
fn act_as(net: &mut Net, seat: u8, request_id: u64, action: Action) {
    let expected_revision = net.node(seat).session.revision();
    net.input(seat, Input::Command(ArenaCommand::Action { request_id, expected_revision, action }));
    net.settle();
}

/// Every answer `seat` was given to `request_id`, in order.
fn answers_of(net: &Net, seat: u8, request_id: u64) -> Vec<Result<(), ErrorCode>> {
    net.node(seat)
        .sim
        .history
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::ActionResult { request_id: id, ok, error, .. } if *id == request_id => {
                Some(if *ok { Ok(()) } else { Err(error.unwrap_or(ErrorCode::Failed)) })
            }
            _ => None,
        })
        .collect()
}

/// Review 5, point 7: the host sends request 4 (rounds 4), 7 (rounds 7) and 4 (rounds 4) again
/// under the same `request_id`. The refused duplicate does not replace the first answer: the
/// answers are success, `DuplicateRequest`, success, and the rounds stay 4.
#[test]
fn g7_a_refused_duplicate_does_not_replace_the_first_answer() {
    let mut net = Net::duel();
    act_as(&mut net, HOST, 77, settings(4));
    act_as(&mut net, HOST, 77, settings(7));
    act_as(&mut net, HOST, 77, settings(4));
    assert_eq!(answers_of(&net, HOST, 77), vec![Ok(()), Err(ErrorCode::DuplicateRequest), Ok(())]);
    assert_eq!(net.snapshot(HOST).room.settings.rounds, 4);
}

/// Review 5, point 7 (comparison): the same request twice is answered twice the same.
#[test]
fn g7_the_same_request_twice_is_answered_twice_the_same() {
    let mut net = Net::duel();
    act_as(&mut net, HOST, 78, settings(4));
    act_as(&mut net, HOST, 78, settings(4));
    assert_eq!(answers_of(&net, HOST, 78), vec![Ok(()), Ok(())]);
    assert_eq!(net.snapshot(HOST).room.settings.rounds, 4);
}

/// Review 5, point 7: a duplicate of a request that is still waiting for the host's answer is
/// refused at once without answering the waiting request, and the proposal is not cancelled.
#[test]
fn g7_a_duplicate_of_a_waiting_request_does_not_answer_it() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.hold_between(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    let propose = Action::Propose { chart: chart(), options, ready: true };
    act_as(&mut net, GUEST, 9, propose.clone());
    assert!(answers_of(&net, GUEST, 9).is_empty(), "waiting for the host");
    act_as(&mut net, GUEST, 9, Action::Cancel { attempt_id: None });
    assert_eq!(answers_of(&net, GUEST, 9), vec![Err(ErrorCode::DuplicateRequest)]);
    net.release_held();
    net.advance_secs(1);
    assert!(net.sent(GUEST, "cancel").is_empty(), "the proposal is not cancelled");
    assert_eq!(net.result(GUEST, 9), Some(Ok(())));
    let before = answers_of(&net, GUEST, 9).len();
    act_as(&mut net, GUEST, 9, propose);
    assert_eq!(net.result(GUEST, 9), Some(Ok(())));
    assert_eq!(answers_of(&net, GUEST, 9).len(), before + 1);
}

/// The host proposes attempt 1 and cancels it, then proposes attempt 2 (ready): the room waits
/// in `Confirm` for the guest. Returns (attempt 1, attempt 2).
fn two_attempts(net: &mut Net) -> (AttemptId, AttemptId) {
    net.propose(HOST, false).expect("propose attempt 1");
    let first = net.attempt_id().expect("attempt 1");
    net.back(HOST).expect("cancel attempt 1");
    net.propose(HOST, true).expect("propose attempt 2");
    let second = net.attempt_id().expect("attempt 2");
    assert_ne!(first, second);
    assert_eq!(net.phase(), Phase::Confirm);
    (first, second)
}

fn aborted_starts(net: &Net, seat: u8) -> usize {
    net.count_events(seat, |e| matches!(e, ArenaEvent::AbortStart { .. }))
}

/// Review 5, point 2: the guest accepts attempt 2 and, while the answer is on its way, presses
/// "back" naming attempt 1. The older attempt is refused as `WrongAttempt` at once, the
/// acceptance of attempt 2 stays, and no `Ready(false)` is sent for attempt 2.
#[test]
fn g2_an_unready_of_an_older_attempt_does_not_cancel_the_pending_ready() {
    let mut net = Net::duel();
    let (first, second) = two_attempts(&mut net);
    // The guest's report of the load is slow: the start stays in `Preparing` for a while.
    net.delay(GUEST, HOST, "prepared", std::time::Duration::from_secs(5));
    net.hold_between(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    let accept = net.act_nowait(
        GUEST,
        Action::Ready { attempt_id: second, ready: true, options: Some(options) },
    );
    let back =
        net.act_nowait(GUEST, Action::Ready { attempt_id: first, ready: false, options: None });
    net.settle();
    assert_eq!(net.result(GUEST, back), Some(Err(ErrorCode::WrongAttempt)));
    net.release_held();
    net.advance_secs(1);
    assert_eq!(net.result(GUEST, accept), Some(Ok(())));
    assert_eq!(net.sent(GUEST, "ready").len(), 1);
    assert_eq!(aborted_starts(&net, HOST), 0);
    assert_eq!(aborted_starts(&net, GUEST), 0);
    assert_eq!(net.phase(), Phase::Starting);
    assert_eq!(net.attempt_id(), Some(second));
}

/// Review 5, point 2 (comparison): the same, but naming the attempt that is pending. The
/// "back" waits for the answer and is sent once, to attempt 2; it does cancel it.
#[test]
fn g2_an_unready_of_the_pending_attempt_is_queued_and_sent_once() {
    let mut net = Net::duel();
    let (_, second) = two_attempts(&mut net);
    // The guest's report of the load is slow: the start stays in `Preparing` for a while.
    net.delay(GUEST, HOST, "prepared", std::time::Duration::from_secs(5));
    net.hold_between(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    let accept = net.act_nowait(
        GUEST,
        Action::Ready { attempt_id: second, ready: true, options: Some(options) },
    );
    let back =
        net.act_nowait(GUEST, Action::Ready { attempt_id: second, ready: false, options: None });
    net.settle();
    assert!(net.result(GUEST, back).is_none(), "kept back until the answer");
    net.release_held();
    net.advance_secs(1);
    assert_eq!(net.result(GUEST, accept), Some(Ok(())));
    assert_eq!(net.result(GUEST, back), Some(Ok(())));
    let readies = net.sent(GUEST, "ready");
    assert_eq!(readies.len(), 2);
    assert!(matches!(
        readies[1],
        PeerMessage::Attempt { attempt_id, .. } if *attempt_id == second
    ));
    assert!(aborted_starts(&net, HOST) >= 1);
    assert_eq!(net.phase(), Phase::Idle);
}

/// Review 5, point 2: a stale revision is refused as `StaleState` before anything else, and
/// attempt 2 goes on.
#[test]
fn g2_a_stale_revision_is_refused_as_stale_state_first() {
    let mut net = Net::duel();
    let (first, second) = two_attempts(&mut net);
    // The guest's report of the load is slow: the start stays in `Preparing` for a while.
    net.delay(GUEST, HOST, "prepared", std::time::Duration::from_secs(5));
    net.hold_between(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    net.act_nowait(
        GUEST,
        Action::Ready { attempt_id: second, ready: true, options: Some(options) },
    );
    let stale = net.node(GUEST).session.revision().wrapping_sub(1);
    let back = act_at(
        &mut net,
        GUEST,
        stale,
        Action::Ready { attempt_id: first, ready: false, options: None },
    );
    assert_eq!(net.result(GUEST, back), Some(Err(ErrorCode::StaleState)));
    net.release_held();
    net.advance_secs(1);
    assert_eq!(aborted_starts(&net, HOST), 0);
    assert_eq!(net.phase(), Phase::Starting);
    assert_eq!(net.attempt_id(), Some(second));
}

/// Review 5, point 2: once the answer arrived, naming attempt 1 is `WrongAttempt` (as before).
#[test]
fn g2_an_unready_of_an_older_attempt_after_the_answer_is_wrong_attempt() {
    let mut net = Net::duel();
    let (first, second) = two_attempts(&mut net);
    net.hold_between(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    let accept = net.act_nowait(
        GUEST,
        Action::Ready { attempt_id: second, ready: true, options: Some(options) },
    );
    net.settle();
    net.release_held();
    assert_eq!(net.result(GUEST, accept), Some(Ok(())));
    let back = net.act(GUEST, Action::Ready { attempt_id: first, ready: false, options: None });
    assert_eq!(back, Err(ErrorCode::WrongAttempt));
    assert_eq!(net.attempt_id(), Some(second));
    assert_eq!(aborted_starts(&net, HOST), 0);
}

/// Review 5, point 2: the guest is the picker and its proposal waits for an answer. A
/// `Ready(false)` has no attempt to name yet and is refused as `WrongAttempt`; the `Cancel`
/// of the proposal is queued and sent once after the acceptance.
#[test]
fn g2_an_unready_behind_a_pending_proposal_is_refused() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    let readies_before = net.sent(GUEST, "ready").len();
    net.hold_between(HOST, GUEST, "action_result");
    let options = net.sim(GUEST).options.clone();
    net.act_nowait(GUEST, Action::Propose { chart: chart(), options, ready: false });
    let back = net
        .act_nowait(GUEST, Action::Ready { attempt_id: AttemptId(1), ready: false, options: None });
    net.settle();
    assert_eq!(net.result(GUEST, back), Some(Err(ErrorCode::WrongAttempt)));
    assert_eq!(net.snapshot(GUEST).allowed.unready, Err(ErrorCode::WrongAttempt));
    let cancel = net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    net.settle();
    assert!(net.result(GUEST, cancel).is_none(), "queued behind the proposal");
    net.release_held();
    net.advance_secs(1);
    assert_eq!(net.result(GUEST, cancel), Some(Ok(())));
    assert_eq!(net.sent(GUEST, "ready").len(), readies_before, "no ready was sent");
    assert_eq!(net.sent(GUEST, "cancel").len(), 1);
    assert_eq!(net.phase(), Phase::Idle);
}
