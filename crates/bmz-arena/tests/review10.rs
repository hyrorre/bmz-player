//! The tenth #329 review: a cancel queued behind a refused acceptance, the buttons a device
//! offers against the answers it gets, and what is sent again or waited for without need.

mod common;

use std::time::Duration;

use bmz_arena::{Action, ArenaEvent};
use bmz_arena_proto::{
    AttemptBody, AttemptId, ConstantRule, ErrorCode, Outcome, PROTOCOL, PeerMessage, Phase,
    PickMode, RoomSettings, RuleOptions, Seat, StartStage,
};
use common::*;

const THIRD: Seat = 3;

/// The guest has the pick of round 2.
fn guest_picks() -> Net {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST, "precondition");
    net
}

fn taken_back(net: &Net, by: Seat) -> usize {
    net.sent(by, "cancel").len()
        + net
            .sent(by, "ready")
            .iter()
            .filter(|m| {
                matches!(
                    m,
                    PeerMessage::Attempt { body: AttemptBody::Ready { ready: false, .. }, .. }
                )
            })
            .count()
}

// ---------------------------------------------------------------------------------------------
// l1: a cancel queued behind a refused `Ready(true)`
// ---------------------------------------------------------------------------------------------

/// The procedure of the review. The guest is ready, decides again and presses back at once, while
/// the host's decision starts the procedure. Whether the cancel is in time is the host's to say.
#[test]
fn l1_a_refused_acceptance_does_not_make_the_queued_cancel_succeed() {
    for guest_is_picker in [true, false] {
        for in_time in [true, false] {
            let case = format!("guest picks: {guest_is_picker}, in time: {in_time}");
            let mut net = if guest_is_picker { guest_picks() } else { Net::duel() };
            if guest_is_picker {
                net.propose(GUEST, true).expect("propose");
            } else {
                net.propose(HOST, false).expect("propose");
                net.decide(GUEST).expect("accept");
            }
            assert_eq!(net.phase(), Phase::Confirm, "{case}");
            let charts = net.start_charts(GUEST);
            net.delay(GUEST, HOST, "ready", Duration::from_millis(50));
            if in_time {
                net.delay(GUEST, HOST, "prepared", Duration::from_secs(1));
            }
            let again = net.decide_action(GUEST).expect("decide");
            let again = net.act_nowait(GUEST, again);
            let back = net.back_action(GUEST).expect("back");
            let back = net.act_nowait(GUEST, back);
            net.decide(HOST).expect("the host decides");
            assert_eq!(net.phase(), Phase::Starting, "{case}");
            net.advance_secs(4);

            assert_eq!(net.result(GUEST, again), Some(Err(ErrorCode::WrongPhase)), "{case}");
            assert_eq!(taken_back(&net, GUEST), 1, "{case}");
            if in_time {
                assert_eq!(net.result(GUEST, back), Some(Ok(())), "{case}");
                assert_eq!(net.phase(), Phase::Idle, "{case}");
                assert_eq!(net.start_charts(GUEST), charts, "{case}");
                net.advance_secs(30);
                net.assert_quiescent();
            } else {
                assert_eq!(net.result(GUEST, back), Some(Err(ErrorCode::AlreadyLoading)), "{case}");
                assert_eq!(net.start_charts(GUEST), charts + 1, "{case}");
                assert_eq!(net.phase(), Phase::Playing, "{case}");
            }
        }
    }
}

/// The first `Ready(true)` of the picker breaks the rules: its proposal is still there to cancel.
#[test]
fn l1_the_proposal_behind_a_first_acceptance_that_breaks_the_rules_is_cancelled() {
    let mut net = guest_picks();
    let rules = RuleOptions { constant: Some(ConstantRule::Off), ..Default::default() };
    net.act(HOST, Action::SetRules { rules, require_same_layout: false }).expect("rules");
    net.propose(GUEST, false).expect("propose");
    let attempt_id = net.attempt_id().expect("attempt");
    let mut options = net.node(GUEST).sim.options.clone();
    options.constant = true;
    let ready =
        net.act_nowait(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options) });
    let back = net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    net.advance_secs(1);
    assert_eq!(net.result(GUEST, ready), Some(Err(ErrorCode::RulesViolation)));
    assert_eq!(net.result(GUEST, back), Some(Ok(())));
    assert_eq!(net.sent(GUEST, "cancel").len(), 1);
    assert_eq!(net.phase(), Phase::Idle);
    assert!(!net.snapshot(GUEST).locked);
}

/// The attempt went away before the acceptance came: nothing is left to take back, and a newer
/// attempt is not touched.
#[test]
fn l1_nothing_left_to_take_back_is_a_success_and_a_newer_attempt_stays() {
    for proposed_again in [false, true] {
        let mut net = Net::duel();
        net.propose(HOST, false).expect("propose");
        net.decide(GUEST).expect("accept");
        net.delay(GUEST, HOST, "ready", Duration::from_millis(50));
        let again = net.decide_action(GUEST).expect("decide");
        let again = net.act_nowait(GUEST, again);
        let back = net.back_action(GUEST).expect("back");
        let back = net.act_nowait(GUEST, back);
        net.back(HOST).expect("the host cancels");
        if proposed_again {
            net.propose(HOST, true).expect("propose again");
        }
        let newer = net.attempt_id();
        net.advance_secs(1);
        assert!(matches!(net.result(GUEST, again), Some(Err(_))), "{proposed_again}");
        assert_eq!(net.result(GUEST, back), Some(Ok(())), "{proposed_again}");
        assert_eq!(net.attempt_id(), newer, "{proposed_again}");
        let phase = if proposed_again { Phase::Confirm } else { Phase::Idle };
        assert_eq!(net.phase(), phase, "{proposed_again}");
    }
}

/// No answer to the acceptance is known: the cancel behind it fails, and nothing is sent.
#[test]
fn l1_an_unknown_answer_still_fails_the_queued_cancel() {
    let mut net = guest_picks();
    net.propose(GUEST, true).expect("propose");
    net.hold_between(HOST, GUEST, "action_result");
    let again = net.decide_action(GUEST).expect("decide");
    let again = net.act_nowait(GUEST, again);
    let back = net.act_nowait(GUEST, Action::Cancel { attempt_id: None });
    net.disconnect(GUEST);
    assert_eq!(net.result(GUEST, again), Some(Err(ErrorCode::Disconnected)));
    assert_eq!(net.result(GUEST, back), Some(Err(ErrorCode::Disconnected)));
    assert_eq!(net.sent(GUEST, "cancel").len(), 0);
}

// ---------------------------------------------------------------------------------------------
// l2: the buttons against the answers
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum At {
    Proposed,
    Confirm,
    Preparing,
    Loading,
    Released,
    Playing,
    Aborting,
    Finished,
}

/// Round 2 (or 1, picked by the host), held where `at` says. Both devices show the same state.
fn held_at(at: At, picker: Seat) -> Net {
    let mut net = if picker == GUEST { guest_picks() } else { Net::duel() };
    let other = if picker == GUEST { HOST } else { GUEST };
    match at {
        At::Proposed => net.hold_between(GUEST, HOST, "have"),
        At::Preparing | At::Aborting => net.sim(GUEST).on_prepare = Resp::Silent,
        At::Loading => net.sim(GUEST).load = Load::Never,
        At::Released => net.sim(GUEST).on_release = OnRelease::Silent,
        _ => {}
    }
    if at == At::Aborting {
        net.sim(GUEST).ack_cancel = false;
    }
    net.propose(picker, true).expect("propose");
    if at != At::Proposed && at != At::Confirm {
        net.decide(other).expect("accept");
    }
    match at {
        At::Aborting => net.back(picker).expect("cancel"),
        At::Finished => net.advance_secs(30),
        At::Proposed | At::Confirm => {}
        _ => net.advance_secs(2),
    }
    if at == At::Confirm {
        // The other player accepted as well, on the host's screen only as long as it is held.
        net.back(picker).expect("cancel");
        net.propose(picker, false).expect("propose");
        net.decide(other).expect("accept");
    }
    let room = net.snapshot(HOST).room;
    let stage = room.attempt.as_ref().and_then(|a| a.stage);
    let shown = match at {
        At::Proposed => (Phase::Proposed, None),
        At::Confirm => (Phase::Confirm, None),
        At::Preparing => (Phase::Starting, Some(StartStage::Preparing)),
        At::Loading => (Phase::Starting, Some(StartStage::Loading)),
        At::Released => (Phase::Starting, Some(StartStage::Released)),
        At::Playing => (Phase::Playing, None),
        At::Aborting => (Phase::Aborting, None),
        At::Finished => (Phase::Finished, None),
    };
    assert_eq!((room.phase, stage), shown, "precondition: {at:?}, picker {picker}");
    assert_eq!(net.snapshot(GUEST).room, room, "precondition: both show the same");
    net
}

const ALL: [At; 8] = [
    At::Proposed,
    At::Confirm,
    At::Preparing,
    At::Loading,
    At::Released,
    At::Playing,
    At::Aborting,
    At::Finished,
];

/// `allowed.cancel` and `allowed.unready` are the answers of the room itself, asked past the
/// check of the device (a request that is put on the wire).
#[test]
fn l2_the_buttons_show_what_the_room_answers() {
    for picker in [HOST, GUEST] {
        for at in ALL {
            let case = format!("{at:?}, picker {picker}");
            let late = match at {
                At::Proposed | At::Confirm | At::Preparing => None,
                At::Loading | At::Released => Some(ErrorCode::AlreadyLoading),
                _ => Some(ErrorCode::WrongPhase),
            };
            let expected = late.map_or(Ok(()), Err);
            let other = if picker == GUEST { HOST } else { GUEST };

            let mut net = held_at(at, picker);
            assert_eq!(net.snapshot(picker).allowed.cancel, expected, "{case}: allowed.cancel");
            assert_eq!(net.act(picker, Action::Cancel { attempt_id: None }), expected, "{case}");

            let mut net = held_at(at, picker);
            let expected = if at == At::Proposed { Err(ErrorCode::WrongPhase) } else { expected };
            let attempt_id = net.attempt_id().expect("attempt");
            assert_eq!(net.snapshot(other).allowed.unready, expected, "{case}: allowed.unready");
            let action = Action::Ready { attempt_id, ready: false, options: None };
            assert_eq!(net.act(other, action), expected, "{case}");

            // The guest's request on the wire, whatever its own check says.
            let mut net = held_at(at, picker);
            let attempt_id = net.attempt_id().expect("attempt");
            let (body, expected) = if picker == GUEST {
                (AttemptBody::Cancel { request_id: 990 }, late)
            } else {
                let late = if at == At::Proposed { Some(ErrorCode::WrongPhase) } else { late };
                (AttemptBody::Ready { request_id: 990, ready: false, options: None }, late)
            };
            net.inject(HOST, GUEST, att(attempt_id, body));
            net.settle();
            let answer = net.log.iter().find_map(|(from, _, m)| match m {
                PeerMessage::ActionResult { request_id: 990, ok, error, .. } if *from == HOST => {
                    Some((*ok, *error))
                }
                _ => None,
            });
            assert_eq!(answer, Some((expected.is_none(), expected)), "{case}: the room");
        }
    }
}

/// The guest's acceptance still waits for its answer, and the room already shows the attempt as
/// loading: a cancel is not queued any more.
#[test]
fn l2_no_cancel_is_queued_once_the_room_shows_the_attempt_loading() {
    for picker in [GUEST, HOST] {
        let mut net = if picker == GUEST { guest_picks() } else { Net::duel() };
        net.sim(GUEST).load = Load::Never;
        net.propose(picker, picker == GUEST).expect("propose");
        if picker == HOST {
            net.decide(GUEST).expect("accept");
        }
        net.hold_between(HOST, GUEST, "action_result");
        let again = net.decide_action(GUEST).expect("decide");
        net.act_nowait(GUEST, again);
        net.settle();
        let snap = net.snapshot(GUEST);
        let shown = if picker == GUEST { snap.allowed.cancel } else { snap.allowed.unready };
        assert_eq!(shown, Ok(()), "precondition: it can be queued, picker {picker}");
        net.decide(HOST).expect("the host decides");
        net.advance_ms(100);
        let snap = net.snapshot(GUEST);
        let stage = snap.room.attempt.as_ref().and_then(|a| a.stage);
        assert_eq!(stage, Some(StartStage::Loading), "precondition");
        let shown = if picker == GUEST { snap.allowed.cancel } else { snap.allowed.unready };
        assert_eq!(shown, Err(ErrorCode::AlreadyLoading), "picker {picker}");
        assert_eq!(net.back(GUEST), Err(ErrorCode::AlreadyLoading), "picker {picker}");
    }
}

/// A phase this version does not know, with this seat shown as ready: nothing but leaving.
#[test]
fn l2_an_unknown_phase_only_lets_the_seat_leave() {
    for picker in [GUEST, HOST] {
        let mut net = if picker == GUEST { guest_picks() } else { Net::duel() };
        net.propose(picker, picker == GUEST).expect("propose");
        if picker == HOST {
            net.decide(GUEST).expect("accept");
        }
        let mut state = net.snapshot(HOST).room;
        assert!(state.seats.iter().any(|s| s.seat == GUEST && s.ready), "precondition");
        state.phase = Phase::Unknown;
        state.host_seq += 10;
        net.inject(GUEST, HOST, PeerMessage::State(state));
        net.settle();
        let before = taken_back(&net, GUEST);
        let allowed = net.snapshot(GUEST).allowed;
        for (name, result) in [
            ("propose", allowed.propose),
            ("ready", allowed.ready),
            ("unready", allowed.unready),
            ("cancel", allowed.cancel),
            ("next_round", allowed.next_round),
            ("set_rules", allowed.set_rules),
        ] {
            assert_eq!(result, Err(ErrorCode::WrongPhase), "{name}, picker {picker}");
        }
        assert_eq!(net.back(GUEST), Err(ErrorCode::WrongPhase), "picker {picker}");
        assert_eq!(taken_back(&net, GUEST), before, "picker {picker}");
        assert_eq!(allowed.leave, Ok(()), "picker {picker}");
        assert_eq!(net.act(GUEST, Action::Leave), Ok(()), "picker {picker}");
    }
}

/// An unknown phase does not let a device leave in the middle of its own start or play.
#[test]
fn l2_an_unknown_phase_does_not_free_a_device_that_plays() {
    for at in [At::Preparing, At::Loading, At::Playing] {
        let mut net = held_at(at, HOST);
        let mut state = net.snapshot(HOST).room;
        state.phase = Phase::Unknown;
        state.host_seq += 10;
        net.inject(GUEST, HOST, PeerMessage::State(state));
        assert_eq!(net.snapshot(GUEST).allowed.leave, Err(ErrorCode::Decided), "{at:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// l3: the deadline of a reservation
// ---------------------------------------------------------------------------------------------

/// The answer about an earlier attempt comes 4 s into the reservation of the next one: it still
/// ends 5 s after it began.
#[test]
fn l3_an_answer_about_another_attempt_keeps_the_deadline() {
    let mut net = held_at(At::Preparing, HOST);
    // Two seconds have passed. The host's own abort does not reach the guest.
    let attempt = net.attempt_id().expect("attempt");
    net.drop_all_between(HOST, GUEST, "abort");
    net.drop_all_between(HOST, GUEST, "state");
    net.advance_secs(2);
    net.input(
        GUEST,
        bmz_arena::Input::Command(bmz_arena::ArenaCommand::PrepareResult {
            attempt_id: AttemptId(attempt.0 + 100),
            ok: true,
            error: None,
        }),
    );
    net.advance_ms(900);
    assert_eq!(net.sent(GUEST, "start_failed").len(), 0);
    net.advance_ms(200);
    assert_eq!(net.sent(GUEST, "start_failed").len(), 1, "5 s after the reservation began");
}

// ---------------------------------------------------------------------------------------------
// l4: what is sent again on a `Beat`
// ---------------------------------------------------------------------------------------------

#[test]
fn l4_a_running_play_does_not_send_started_again() {
    let mut net = Net::duel();
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(45);
    }
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Playing, "precondition");
    assert_eq!(net.sent(GUEST, "started").len(), 1);
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
}

#[test]
fn l4_a_lost_started_is_sent_again() {
    let mut net = Net::duel();
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(45);
    }
    net.drop_next(GUEST, HOST, "started");
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Playing);
    assert_eq!(net.sent(GUEST, "started").len(), 2);
}

#[test]
fn l4_a_lost_end_and_result_are_sent_again() {
    for lost in [&["result"][..], &["play_end", "result"][..]] {
        let mut net = Net::duel();
        for kind in lost {
            net.drop_next(GUEST, HOST, kind);
        }
        net.start_round();
        net.advance_secs(40);
        let outcome = net.snapshot(HOST).room.attempt.and_then(|a| a.outcome);
        assert!(matches!(outcome, Some(Outcome::Decided { .. })), "{lost:?}: {outcome:?}");
        assert_eq!(net.round_outcomes(HOST), net.round_outcomes(GUEST), "{lost:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// l5: three seats, the last one that is not ready goes
// ---------------------------------------------------------------------------------------------

fn three_seats() -> Net {
    let mut net = Net::duel_with(NetOptions {
        capacity: 3,
        settings: RoomSettings { pick: PickMode::Rotate, rounds: 0 },
        ..Default::default()
    });
    net.join(THIRD);
    net
}

#[test]
fn l5_the_start_goes_on_when_the_last_seat_that_is_not_ready_goes() {
    for left in [false, true] {
        for others_ready in [true, false] {
            let case = format!("left: {left}, others ready: {others_ready}");
            let mut net = three_seats();
            net.propose(HOST, true).expect("propose");
            if others_ready {
                net.decide(GUEST).expect("accept");
            }
            assert_eq!(net.phase(), Phase::Confirm, "{case}");
            if left {
                net.leave(THIRD);
            } else {
                net.disconnect(THIRD);
            }
            net.settle();
            if !others_ready {
                assert_eq!(net.phase(), Phase::Confirm, "{case}: seat 2 is still to decide");
                net.decide(GUEST).expect("accept");
            }
            net.advance_secs(3);
            assert_eq!(net.phase(), Phase::Playing, "{case}");
            net.advance_secs(62);
            let room = net.snapshot(HOST).room;
            let outcome = room.attempt.and_then(|a| a.outcome);
            assert!(matches!(outcome, Some(Outcome::Decided { .. })), "{case}: {outcome:?}");
            for seat in [HOST, GUEST] {
                let started =
                    net.count_events(seat, |e| matches!(e, ArenaEvent::ReleaseStart { .. }));
                assert_eq!(started, 1, "{case}, seat {seat}");
            }
        }
    }
}

/// Seat 3 says in the middle of `Confirm` that it cannot take part (another version).
#[test]
fn l5_the_start_goes_on_when_that_seat_loses_its_capabilities() {
    let mut net = three_seats();
    net.propose(HOST, true).expect("propose");
    net.decide(GUEST).expect("accept");
    assert_eq!(net.phase(), Phase::Confirm, "precondition");
    let hello = PeerMessage::Hello {
        protocol: PROTOCOL,
        version: "0".into(),
        name: "third".into(),
        caps: vec![],
    };
    net.inject(HOST, THIRD, hello);
    net.advance_secs(3);
    assert_eq!(net.phase(), Phase::Playing);
}

/// A seat that came in after the proposal is no player of it: it cannot stop the start.
#[test]
fn l2_a_seat_that_is_no_player_cannot_stop_the_start() {
    let mut net = Net::duel_with(NetOptions { capacity: 3, ..Default::default() });
    net.sim(GUEST).on_prepare = Resp::Silent;
    net.propose(HOST, true).expect("propose");
    net.join(THIRD);
    net.decide(GUEST).expect("accept");
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Starting, "precondition");
    let attempt_id = net.attempt_id().expect("attempt");
    assert_eq!(net.snapshot(THIRD).allowed.unready, Err(ErrorCode::NotAllowed));
    let body = AttemptBody::Ready { request_id: 990, ready: false, options: None };
    net.inject(HOST, THIRD, att(attempt_id, body));
    net.settle();
    assert_eq!((net.phase(), net.attempt_id()), (Phase::Starting, Some(attempt_id)));
}

// ---------------------------------------------------------------------------------------------
// The helper of the tests
// ---------------------------------------------------------------------------------------------

#[test]
fn start_round_starts_from_a_decided_round() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.snapshot(HOST).room.round, 2);
    assert_eq!(net.round_finished(GUEST), 2);
}
