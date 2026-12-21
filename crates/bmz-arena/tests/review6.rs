//! The sixth #329 review: the round a guest cut before the release is given at closing (1), a
//! void round followed by a switch to a host-fixed pick (2), a round another device played (3),
//! a second, different result of one play (4) and the participants while aborting (5).

mod common;

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent, Input};
use bmz_arena_proto::{
    AttemptBody, ErrorCode, Outcome, PeerMessage, Phase, PickMode, PlayResult, RoomSettings, Scene,
    StartStage,
};
use common::*;

fn closed_count(net: &Net, seat: u8) -> usize {
    net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. }))
}

fn host_stage(net: &Net) -> Option<StartStage> {
    net.snapshot(HOST).room.attempt.and_then(|a| a.stage)
}

fn guest_stage(net: &Net) -> Option<StartStage> {
    net.snapshot(GUEST).room.attempt.and_then(|a| a.stage)
}

// ---------------------------------------------------------------------------------------------
// Point 1: the guest is cut just before `State(Released)`
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Cut {
    /// Host `Released`, guest `Loading`: neither the `State` nor the `Release` reached it.
    BeforeTheReleasedState,
    /// The `State(Released)` arrived, the `Release` did not.
    AfterTheReleasedState,
    /// Both still load; the host aborts the attempt before any release.
    BeforeAnyRelease,
}

/// The review's steps: `State` and `Release` go 100 ms late to the guest, the guest is cut, the
/// host plays and settles at its start deadline (void), goes to `host_scene`, the guest is back
/// 12 s after the cut with its `Settled` delayed 100 ms (`settled_arrives`: 2 s more are given).
fn guest_cut(cut: Cut, host_scene: Scene, settled_arrives: bool) -> Net {
    guest_cut_with(cut, host_scene, settled_arrives, false)
}

/// `unknown`: the relay sends no entries (membership 0 everywhere).
fn guest_cut_with(cut: Cut, host_scene: Scene, settled_arrives: bool, unknown: bool) -> Net {
    let mut net = Net::duel_with(NetOptions { unknown_membership: unknown, ..Default::default() });
    net.sim(HOST).song = Duration::from_secs(5);
    net.sim(GUEST).song = Duration::from_secs(5);
    if cut == Cut::BeforeAnyRelease {
        // The guest's chart never finishes loading, so nothing is released.
        net.sim(GUEST).load = Load::Never;
    }
    // The proposal is accepted before the delays begin.
    net.propose(HOST, true).expect("propose");
    net.decide(GUEST).expect("accept");
    let late = Duration::from_millis(100);
    match cut {
        Cut::AfterTheReleasedState => net.delay(HOST, GUEST, "release", late),
        _ => {
            net.delay(HOST, GUEST, "state", late);
            net.delay(HOST, GUEST, "release", late);
        }
    }
    for _ in 0..600 {
        let reached = match cut {
            Cut::BeforeTheReleasedState => {
                host_stage(&net) == Some(StartStage::Released)
                    && guest_stage(&net) != Some(StartStage::Released)
            }
            Cut::AfterTheReleasedState => guest_stage(&net) == Some(StartStage::Released),
            Cut::BeforeAnyRelease => host_stage(&net) == Some(StartStage::Loading),
        };
        if reached {
            break;
        }
        net.advance_ms(10);
    }
    match cut {
        Cut::BeforeTheReleasedState => {
            assert_eq!(host_stage(&net), Some(StartStage::Released), "precondition");
            assert_eq!(guest_stage(&net), Some(StartStage::Loading), "precondition");
            assert_eq!(net.release_starts(GUEST), 0, "precondition: no release arrived");
        }
        Cut::AfterTheReleasedState => {
            assert_eq!(guest_stage(&net), Some(StartStage::Released), "precondition");
            assert_eq!(net.release_starts(GUEST), 0, "precondition: no release arrived");
        }
        Cut::BeforeAnyRelease => {
            assert_eq!(guest_stage(&net), Some(StartStage::Loading), "precondition");
        }
    }
    net.disconnect(GUEST);
    net.clear_delays();
    net.delay(HOST, GUEST, "settled", Duration::from_millis(100));
    net.set_scene(HOST, Scene::Play);
    net.advance_secs(6);
    net.set_scene(HOST, host_scene);
    net.advance_secs(6);
    net.resume(GUEST);
    net.advance_ms(30);
    if settled_arrives {
        net.advance_secs(2);
    }
    net
}

#[derive(Clone, Copy)]
enum Gone {
    Lost,
    Left,
}

fn lose_the_host(net: &mut Net, how: Gone) {
    match how {
        Gone::Lost => {
            net.disconnect(HOST);
            net.advance_secs(31);
            net.resume(HOST);
        }
        Gone::Left => net.leave(HOST),
    }
    assert!(closed_count(net, GUEST) >= 1, "precondition: the guest closed");
}

fn assert_given_once_on_both(net: &Net) {
    for seat in [HOST, GUEST] {
        assert_eq!(net.round_finished(seat), 1, "seat {seat}");
    }
    assert_eq!(closed_count(net, GUEST), 1, "the guest is told it is closed once");
    assert_eq!(net.round_outcomes(GUEST), net.round_outcomes(HOST), "the same outcome");
    assert_eq!(net.round_participants(GUEST), net.round_participants(HOST), "the same players");
}

/// The review's conditions: the host settled the attempt void (`Disconnected`, seat 2, stage
/// `Released`) and the guest, back with the same entry, holds the `State` whose `last_settled`
/// is the host's record. Before the change the guest was given no round when the host was lost.
fn assert_the_review_state(net: &Net) {
    assert_eq!(net.phase(), Phase::Idle, "precondition: the host is back in select");
    let host = net.snapshot(HOST).room;
    let guest = net.snapshot(GUEST).room;
    assert!(guest.attempt.is_none(), "precondition: the guest's room has moved on");
    let last = host.last_settled.as_ref().expect("the host settled");
    assert!(matches!(
        last.outcome,
        Outcome::Void {
            reason: bmz_arena_proto::AbortReason {
                code: ErrorCode::Disconnected,
                seat: Some(GUEST),
                stage: Some(StartStage::Released),
            }
        }
    ));
    assert_eq!(guest.last_settled, host.last_settled, "precondition: the guest has the record");
    assert_eq!(net.round_finished(GUEST), 0, "precondition: nothing was given to the guest yet");
}

#[test]
fn h1_a_round_the_guest_was_cut_before_the_released_state_is_given_when_the_host_is_lost() {
    let mut net = guest_cut(Cut::BeforeTheReleasedState, Scene::Select, false);
    assert_the_review_state(&net);
    lose_the_host(&mut net, Gone::Lost);
    assert_given_once_on_both(&net);
}

#[test]
fn h1_the_same_when_the_host_leaves() {
    let mut net = guest_cut(Cut::BeforeTheReleasedState, Scene::Select, false);
    assert_the_review_state(&net);
    lose_the_host(&mut net, Gone::Left);
    assert_given_once_on_both(&net);
}

#[test]
fn h1_the_state_with_the_release_arrived_is_given_once_on_both() {
    let mut net = guest_cut(Cut::AfterTheReleasedState, Scene::Select, false);
    lose_the_host(&mut net, Gone::Lost);
    assert_given_once_on_both(&net);
}

#[test]
fn h1_a_room_that_stays_finished_is_given_once_on_both() {
    let mut net = guest_cut(Cut::BeforeTheReleasedState, Scene::Result, false);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    lose_the_host(&mut net, Gone::Lost);
    assert_given_once_on_both(&net);
}

#[test]
fn h1_a_settled_that_arrived_is_not_given_twice() {
    let mut net = guest_cut(Cut::BeforeTheReleasedState, Scene::Select, true);
    assert_eq!(net.round_finished(GUEST), 1, "precondition: the guest was given the round");
    lose_the_host(&mut net, Gone::Lost);
    assert_given_once_on_both(&net);
}

#[test]
fn h1_an_attempt_aborted_before_the_release_is_given_to_neither() {
    for how in [Gone::Lost, Gone::Left] {
        let mut net = guest_cut(Cut::BeforeAnyRelease, Scene::Select, false);
        lose_the_host(&mut net, how);
        for seat in [HOST, GUEST] {
            assert_eq!(net.round_finished(seat), 0, "seat {seat}");
        }
        assert_eq!(closed_count(&net, GUEST), 1);
    }
}

/// Review 6, B1: the relay sends no entries (membership 0), so the participants cannot tell who
/// played. The round is still given: this `Session` was given the attempt's `Prepare`, and the
/// void round's results have the host only (the seat in `results` would not tell).
#[test]
fn h1_without_entries_the_round_is_given_when_the_host_is_lost_or_leaves() {
    for how in [Gone::Lost, Gone::Left] {
        let mut net = guest_cut_with(Cut::BeforeTheReleasedState, Scene::Select, false, true);
        assert_the_review_state(&net);
        assert!(net.snapshot(GUEST).my_membership_id == bmz_arena_proto::MembershipId(0));
        lose_the_host(&mut net, how);
        assert_given_once_on_both(&net);
    }
}

#[test]
fn h1_without_entries_a_settled_that_arrived_is_not_given_twice() {
    let mut net = guest_cut_with(Cut::BeforeTheReleasedState, Scene::Select, true, true);
    assert_eq!(net.round_finished(GUEST), 1, "precondition");
    lose_the_host(&mut net, Gone::Lost);
    assert_given_once_on_both(&net);
}

#[test]
fn h1_without_entries_an_attempt_aborted_before_the_release_is_given_to_neither() {
    let mut net = guest_cut_with(Cut::BeforeAnyRelease, Scene::Select, false, true);
    lose_the_host(&mut net, Gone::Lost);
    for seat in [HOST, GUEST] {
        assert_eq!(net.round_finished(seat), 0, "seat {seat}");
    }
}

// ---------------------------------------------------------------------------------------------
// Point 2: a void round, then the host fixes the pick to itself
// ---------------------------------------------------------------------------------------------

fn settings(pick: PickMode) -> RoomSettings {
    RoomSettings { pick, rounds: 3 }
}

fn set_pick(net: &mut Net, pick: PickMode) {
    net.act(HOST, Action::SetSettings { settings: settings(pick) }).expect("set settings");
}

/// Round 1 (the host picks) is won by the host; the guest picks round 2 and both quit by hand:
/// `Finished(Void)`, with both players still on the select screen.
fn void_round_of_the_guest() -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 100 };
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    net.next_round().expect("next round");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.phase, room.round, room.picker), (Phase::Idle, 2, GUEST), "precondition");
    for seat in [HOST, GUEST] {
        net.sim(seat).play = Play::Quit { notes: 20 };
        net.sim(seat).song = Duration::from_secs(30);
    }
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing, "precondition");
    net.advance_secs(40);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Finished, "precondition");
    assert!(
        matches!(room.attempt.as_ref().and_then(|a| a.outcome.clone()), Some(Outcome::Void { .. })),
        "precondition: {:?}",
        room.attempt
    );
    assert_eq!((room.round, room.picker), (2, GUEST), "precondition");
    net
}

/// The same for a decided round 1 (the host won), still on its result screen.
fn decided_round_one() -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 100 };
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    net
}

/// Both players leave the select screen and come back: the room goes on by itself.
fn both_back_to_select(net: &mut Net) {
    net.set_scene(HOST, Scene::Play);
    net.set_scene(GUEST, Scene::Play);
    net.set_scene(HOST, Scene::Select);
    net.set_scene(GUEST, Scene::Select);
    net.advance_secs(5);
}

fn allowed_propose(net: &Net, seat: u8) -> Result<(), ErrorCode> {
    net.snapshot(seat).allowed.propose
}

/// The host proposes (accepted, in `round`), the guest is refused as `NotPicker`: both by
/// `allowed.propose` and by the real `Propose`.
fn assert_host_picks(net: &mut Net, round: u32) {
    assert_eq!(allowed_propose(net, HOST), Ok(()), "host: allowed.propose");
    assert_eq!(allowed_propose(net, GUEST), Err(ErrorCode::NotPicker), "guest: allowed.propose");
    assert_eq!(net.propose(GUEST, true), Err(ErrorCode::NotPicker), "guest: Propose");
    assert_eq!(net.propose(HOST, true), Ok(()), "host: Propose");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.picker), (round, HOST));
}

fn assert_guest_picks(net: &mut Net, round: u32) {
    assert_eq!(allowed_propose(net, GUEST), Ok(()), "guest: allowed.propose");
    assert_eq!(allowed_propose(net, HOST), Err(ErrorCode::NotPicker), "host: allowed.propose");
    assert_eq!(net.propose(HOST, true), Err(ErrorCode::NotPicker), "host: Propose");
    assert_eq!(net.propose(GUEST, true), Ok(()), "guest: Propose");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.picker), (round, GUEST));
}

#[test]
fn h2_a_void_round_then_host_fixed_next_round_gives_the_host_the_pick() {
    let mut net = void_round_of_the_guest();
    set_pick(&mut net, PickMode::Host);
    assert_eq!(net.snapshot(GUEST).room.settings.pick, PickMode::Host);
    net.next_round().expect("next round");
    assert_host_picks(&mut net, 2);
}

#[test]
fn h2_a_void_round_then_host_fixed_auto_advance_gives_the_host_the_pick() {
    let mut net = void_round_of_the_guest();
    set_pick(&mut net, PickMode::Host);
    both_back_to_select(&mut net);
    assert_eq!(net.phase(), Phase::Idle, "precondition: the room went on by itself");
    assert_host_picks(&mut net, 2);
}

#[test]
fn h2_a_void_round_then_host_fixed_direct_proposal_gives_the_host_the_pick() {
    let mut net = void_round_of_the_guest();
    set_pick(&mut net, PickMode::Host);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    assert_host_picks(&mut net, 2);
}

#[test]
fn h2_a_void_round_then_host_fixed_after_reaching_idle() {
    let mut net = void_round_of_the_guest();
    both_back_to_select(&mut net);
    assert_eq!(net.phase(), Phase::Idle, "precondition");
    set_pick(&mut net, PickMode::Host);
    assert_host_picks(&mut net, 2);
}

/// The control of the review's table: a round decided before the change.
#[test]
fn h2_a_decided_round_then_host_fixed_gives_the_host_the_pick_by_every_path() {
    for path in 0..3 {
        let mut net = decided_round_one();
        set_pick(&mut net, PickMode::Host);
        match path {
            0 => net.next_round().expect("next round"),
            1 => both_back_to_select(&mut net),
            _ => {}
        }
        assert_host_picks(&mut net, 2);
    }
}

/// Nothing changes when the settings do not: the void round keeps its number and its picker.
#[test]
fn h2_a_void_round_without_a_change_keeps_the_round_and_the_picker() {
    for path in 0..3 {
        let mut net = void_round_of_the_guest();
        match path {
            0 => net.next_round().expect("next round"),
            1 => both_back_to_select(&mut net),
            _ => {}
        }
        assert_guest_picks(&mut net, 2);
    }
}

/// A change to a setting that is not the pick mode, and a switch from `Host` to `Host`, change
/// nothing either.
#[test]
fn h2_a_void_round_with_the_rounds_changed_keeps_the_picker() {
    let mut net = void_round_of_the_guest();
    net.act(
        HOST,
        Action::SetSettings { settings: RoomSettings { pick: PickMode::Alternate, rounds: 5 } },
    )
    .expect("set settings");
    assert_guest_picks(&mut net, 2);
}

/// Other pick modes after a void round: the round and its picker stay (only an explicit switch
/// to the host-fixed pick takes the pick for the host).
#[test]
fn h2_a_void_round_then_another_pick_mode_keeps_the_round_and_the_picker() {
    for pick in [PickMode::Rotate, PickMode::Alternate] {
        for path in 0..3 {
            let mut net = void_round_of_the_guest();
            set_pick(&mut net, pick);
            match path {
                0 => net.next_round().expect("next round"),
                1 => both_back_to_select(&mut net),
                _ => {}
            }
            assert_guest_picks(&mut net, 2);
        }
    }
}

/// R1: host-fixed, then back to another mode before the next proposal: the guest, whose retry
/// the void round was, gets the pick back (the round is not consumed either way).
#[test]
fn h2_host_fixed_and_back_gives_the_pick_back_to_the_retry() {
    for back in [PickMode::Alternate, PickMode::Rotate] {
        for path in 0..3 {
            let mut net = void_round_of_the_guest();
            set_pick(&mut net, PickMode::Host);
            match path {
                0 => {}
                1 => net.next_round().expect("next round"),
                _ => both_back_to_select(&mut net),
            }
            set_pick(&mut net, back);
            assert_guest_picks(&mut net, 2);
        }
    }
}

/// R1: while it stays host-fixed the host picks, and a second switch to `Host` keeps the first
/// retry picker.
#[test]
fn h2_host_fixed_twice_and_back_still_restores_the_first_picker() {
    let mut net = void_round_of_the_guest();
    set_pick(&mut net, PickMode::Host);
    set_pick(&mut net, PickMode::Host);
    set_pick(&mut net, PickMode::Alternate);
    assert_guest_picks(&mut net, 2);
}

/// R1: a decided round is not affected: host-fixed and back, the alternation goes on as it would
/// have (the guest picks round 2).
#[test]
fn h2_a_decided_round_host_fixed_and_back_is_not_affected() {
    let mut net = decided_round_one();
    set_pick(&mut net, PickMode::Host);
    set_pick(&mut net, PickMode::Alternate);
    assert_guest_picks(&mut net, 2);
}

/// R1: once a proposal was made the old retry picker is forgotten: the next void round, with the
/// host-fixed mode left, does not bring back an earlier picker.
#[test]
fn h2_the_retry_picker_is_forgotten_after_the_next_proposal() {
    let mut net = void_round_of_the_guest();
    set_pick(&mut net, PickMode::Host);
    net.propose(HOST, true).expect("the host proposes round 2");
    net.back(HOST).expect("takes it back");
    set_pick(&mut net, PickMode::Alternate);
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.picker), (2, HOST), "the host keeps the pick it proposed with");
}

/// N2: `rounds` is lowered to what the match has played while a void round is shown: the next
/// proposal begins a new match (round 1, the host picks), as after the last decided round. Both
/// the device-side `allowed.propose` and the room refuse the guest.
#[test]
fn h2_a_void_round_with_the_round_limit_reached_begins_a_new_match() {
    for path in 0..3 {
        let mut net = void_round_of_the_guest();
        let session = net.snapshot(HOST).room.session_id;
        net.act(
            HOST,
            Action::SetSettings { settings: RoomSettings { pick: PickMode::Alternate, rounds: 1 } },
        )
        .expect("set settings");
        match path {
            0 => net.next_round().expect("next round"),
            1 => both_back_to_select(&mut net),
            _ => {}
        }
        assert_host_picks(&mut net, 1);
        let room = net.snapshot(HOST).room;
        assert_ne!(room.session_id, session, "a new match");
        assert!(room.history.is_empty(), "the old rounds are gone");
    }
}

/// N2: the same when the room is already `Idle` after the void round.
#[test]
fn h2_the_round_limit_lowered_in_idle_begins_a_new_match() {
    let mut net = void_round_of_the_guest();
    both_back_to_select(&mut net);
    assert_eq!(net.phase(), Phase::Idle, "precondition");
    net.act(
        HOST,
        Action::SetSettings { settings: RoomSettings { pick: PickMode::Alternate, rounds: 1 } },
    )
    .expect("set settings");
    assert_host_picks(&mut net, 1);
}

/// A void round of the host's own pick under the host-fixed mode stays the host's.
#[test]
fn h2_a_void_round_of_the_host_under_host_fixed_stays_the_hosts() {
    let mut net = Net::duel();
    set_pick(&mut net, PickMode::Host);
    for seat in [HOST, GUEST] {
        net.sim(seat).play = Play::Quit { notes: 20 };
        net.sim(seat).song = Duration::from_secs(30);
    }
    net.start_round();
    net.advance_secs(1);
    net.advance_secs(40);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    assert_host_picks(&mut net, 1);
}

// ---------------------------------------------------------------------------------------------
// Point 3: a device that took the seat over is not given the old device's round
// ---------------------------------------------------------------------------------------------

/// 100 s, 200 notes. The old guest sends EX 35 (its gauge runs out at note 20) and is cut for 31
/// s; another device takes the seat; the host quits by hand, the new guest sees `Playing` and
/// then `Finished`; the host is then lost before the `Settled` reaches the guest.
fn taken_over_and_host_quits() -> Net {
    taken_over_and_host_quits_with(false)
}

fn taken_over_and_host_quits_with(unknown: bool) -> Net {
    let mut net = Net::duel_with(NetOptions { unknown_membership: unknown, ..Default::default() });
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(100);
        net.sim(seat).total_notes = 200;
    }
    net.sim(GUEST).play = Play::GaugeOut { notes: 20, ex: 35 };
    net.sim(HOST).play = Play::Quit { notes: 150 };
    net.start_round();
    net.advance_secs(20);
    assert_eq!(net.phase(), Phase::Playing, "precondition");
    net.disconnect(GUEST);
    net.advance_secs(31);
    net.rejoin(GUEST);
    net.advance_secs(1);
    assert_eq!(guest_stage_phase(&net), Phase::Playing, "precondition: the new guest sees it");
    net
}

fn guest_stage_phase(net: &Net) -> Phase {
    net.snapshot(GUEST).room.phase
}

#[test]
fn h3_a_device_that_took_the_seat_over_is_not_given_the_old_devices_round() {
    let mut net = taken_over_and_host_quits();
    // The host's quit is seen by the new guest as `Finished`; its `Settled` never arrives.
    net.drop_all_between(HOST, GUEST, "settled");
    net.advance_secs(80);
    assert_eq!(guest_stage_phase(&net), Phase::Finished, "precondition: the guest saw Finished");
    assert_eq!(net.round_finished(GUEST), 0, "precondition");
    net.disconnect(HOST);
    net.advance_secs(31);
    net.resume(HOST);
    assert_eq!(closed_count(&net, GUEST), 1);
    assert_eq!(net.round_finished(GUEST), 0, "it did not play the round");
    assert_eq!(net.round_finished(HOST), 1);
}

/// Review 6, B2: the relay sends no entries: the new device still is not given the old device's
/// round (its `Session` never took part, although seat 2 has a result in the record).
#[test]
fn h3_without_entries_a_device_that_took_the_seat_over_is_given_nothing() {
    let mut net = taken_over_and_host_quits_with(true);
    net.drop_all_between(HOST, GUEST, "settled");
    net.advance_secs(80);
    assert_eq!(guest_stage_phase(&net), Phase::Finished, "precondition: the guest saw Finished");
    net.disconnect(HOST);
    net.advance_secs(31);
    net.resume(HOST);
    assert_eq!(closed_count(&net, GUEST), 1);
    assert_eq!(net.round_finished(GUEST), 0, "it did not play the round");
    assert_eq!(net.round_finished(HOST), 1);
}

/// B2 control: without entries the device that did play (a resume keeps its `Session`) is given
/// the round it saw finished.
#[test]
fn h3_without_entries_the_device_that_played_is_still_given_its_round() {
    let mut net = Net::duel_with(NetOptions { unknown_membership: true, ..Default::default() });
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(100);
        net.sim(seat).total_notes = 200;
    }
    net.sim(GUEST).play = Play::GaugeOut { notes: 20, ex: 35 };
    net.sim(HOST).play = Play::Quit { notes: 150 };
    net.start_round();
    net.advance_secs(20);
    net.disconnect(GUEST);
    net.advance_secs(5);
    net.resume(GUEST);
    net.drop_all_between(HOST, GUEST, "settled");
    net.advance_secs(80);
    assert_eq!(guest_stage_phase(&net), Phase::Finished, "precondition");
    net.disconnect(HOST);
    net.advance_secs(31);
    net.resume(HOST);
    assert_eq!(net.round_finished(GUEST), 1);
    assert_eq!(net.round_finished(HOST), 1);
}

#[test]
fn h3_a_close_during_playing_gives_the_new_device_nothing() {
    let mut net = taken_over_and_host_quits();
    net.disconnect(HOST);
    net.advance_secs(31);
    net.resume(HOST);
    assert_eq!(closed_count(&net, GUEST), 1);
    assert_eq!(net.round_finished(GUEST), 0);
}

#[test]
fn h3_a_device_that_joined_after_the_decision_is_given_nothing() {
    let mut net = Net::duel();
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(100);
        net.sim(seat).total_notes = 200;
    }
    net.sim(GUEST).play = Play::GaugeOut { notes: 20, ex: 35 };
    net.sim(HOST).play = Play::Quit { notes: 150 };
    net.start_round();
    net.advance_secs(20);
    net.drop_all_between(HOST, GUEST, "settled");
    net.disconnect(GUEST);
    net.advance_secs(31);
    // The host quits while the seat is empty; the room is decided before anyone joins.
    net.advance_secs(80);
    net.rejoin(GUEST);
    net.advance_secs(1);
    assert_eq!(net.snapshot(GUEST).room.phase, Phase::Finished, "precondition");
    net.disconnect(HOST);
    net.advance_secs(31);
    net.resume(HOST);
    assert_eq!(closed_count(&net, GUEST), 1);
    assert_eq!(net.round_finished(GUEST), 0);
}

/// The player itself still gets the finished round when it did play (control of point 3).
#[test]
fn h3_the_device_that_played_is_still_given_its_round() {
    let mut net = Net::duel();
    for seat in [HOST, GUEST] {
        net.sim(seat).song = Duration::from_secs(100);
        net.sim(seat).total_notes = 200;
    }
    net.sim(GUEST).play = Play::GaugeOut { notes: 20, ex: 35 };
    net.sim(HOST).play = Play::Quit { notes: 150 };
    net.start_round();
    net.advance_secs(20);
    net.drop_all_between(HOST, GUEST, "settled");
    net.advance_secs(80);
    assert_eq!(guest_stage_phase(&net), Phase::Finished, "precondition");
    net.disconnect(HOST);
    net.advance_secs(31);
    net.resume(HOST);
    assert_eq!(net.round_finished(GUEST), 1);
    assert_eq!(net.round_finished(HOST), 1);
}

// ---------------------------------------------------------------------------------------------
// Point 4: a second, different result of the same play
// ---------------------------------------------------------------------------------------------

fn opponent_lamps(net: &Net, seat: u8) -> Vec<u8> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::OpponentResult { clear, .. } => Some(*clear),
            _ => None,
        })
        .collect()
}

fn host_result_clear(net: &Net, seat: u8) -> Option<Option<u8>> {
    net.snapshot(seat)
        .room
        .seats
        .iter()
        .find(|s| s.seat == HOST)
        .and_then(|s| s.result.as_ref().map(|r| r.clear))
}

/// The host (clear 5, song 40 s) ends while the guest is cut (35 s to 45 s); the guest (60 s) is
/// back and holds a `State` with the host's result.
fn host_result_adopted_while_the_guest_is_cut() -> (Net, PlayResult) {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(HOST).clear = 5;
    net.sim(HOST).song = Duration::from_secs(40);
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(35);
    net.disconnect(GUEST);
    net.advance_secs(10);
    net.resume(GUEST);
    net.advance_ms(500);
    assert_eq!(net.phase(), Phase::Playing, "precondition: the guest is still playing");
    assert_eq!(host_result_clear(&net, GUEST), Some(Some(5)), "precondition: the guest's State");
    assert!(opponent_lamps(&net, GUEST).is_empty(), "precondition: the guest saw no lamp");
    let first = net
        .sent(HOST, "result")
        .into_iter()
        .find_map(|m| match m {
            PeerMessage::Attempt { body: AttemptBody::Result(result), .. } => Some(result.clone()),
            _ => None,
        })
        .expect("the host sent its result");
    (net, first)
}

fn enter(net: &mut Net, result: PlayResult) {
    net.input(HOST, Input::Command(ArenaCommand::Result(result)));
    net.settle();
}

/// The review's steps: the second result (clear 10) is entered after the guest got the `State`.
#[test]
fn h4_a_second_different_result_is_not_shown_to_the_guest() {
    let (mut net, first) = host_result_adopted_while_the_guest_is_cut();
    enter(&mut net, PlayResult { clear: 10, ..first });
    net.advance_secs(30);
    assert_eq!(host_result_clear(&net, HOST), Some(Some(5)));
    assert_eq!(host_result_clear(&net, GUEST), Some(Some(5)));
    assert!(!opponent_lamps(&net, GUEST).contains(&10), "{:?}", opponent_lamps(&net, GUEST));
    let record = net.snapshot(HOST).room.last_settled;
    let record = record.expect("settled");
    assert!(record.results.iter().all(|(s, r)| *s != HOST || r.clear == Some(5)));
}

/// The second result is entered while the host is cut and resent on its return.
#[test]
fn h4_a_second_result_entered_during_a_host_cut_and_resent_is_not_shown() {
    let (mut net, first) = host_result_adopted_while_the_guest_is_cut();
    net.disconnect(HOST);
    enter(&mut net, PlayResult { clear: 10, ..first });
    net.advance_secs(3);
    net.resume(HOST);
    net.advance_secs(30);
    assert_eq!(host_result_clear(&net, GUEST), Some(Some(5)));
    assert!(!opponent_lamps(&net, GUEST).contains(&10), "{:?}", opponent_lamps(&net, GUEST));
}

/// A second result of the same value (a resend) is harmless: the lamp is shown once.
#[test]
fn h4_the_same_result_twice_shows_one_lamp() {
    let (mut net, first) = host_result_adopted_while_the_guest_is_cut();
    enter(&mut net, first);
    net.advance_secs(30);
    let lamps = opponent_lamps(&net, GUEST);
    assert!(lamps.len() <= 1, "{lamps:?}");
    assert!(!lamps.contains(&10));
}

/// A first result out of range does not use up the display: a correct one that follows is shown
/// (the behaviour of Review 4, point 6, which stays).
#[test]
fn h4_a_first_out_of_range_result_is_still_followed_by_the_correct_one() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::NoResult { ex: 300 };
    net.sim(HOST).song = Duration::from_secs(40);
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(45);
    assert_eq!(net.phase(), Phase::Playing, "precondition");
    let play_id = net
        .sent(HOST, "play_start")
        .into_iter()
        .find_map(|m| match m {
            PeerMessage::Attempt { body: AttemptBody::PlayStart(start), .. } => Some(start.play_id),
            _ => None,
        })
        .expect("the host registered a play");
    let result = |clear: u8, ex: u32| PlayResult {
        play_id,
        ex,
        max_combo: 200,
        bp: 0,
        counts: [200, 0, 0, 0, 0, 0],
        clear,
        gauge: 80.0,
        score_rate: 100.0,
    };
    enter(&mut net, result(10, 401));
    assert!(opponent_lamps(&net, GUEST).is_empty(), "nothing is shown");
    enter(&mut net, result(5, 400));
    assert_eq!(opponent_lamps(&net, GUEST), vec![5]);
}

// ---------------------------------------------------------------------------------------------
// Point 5: the participants while the attempt aborts
// ---------------------------------------------------------------------------------------------

/// The picker takes the proposal back while the guest has not answered the abort: the attempt's
/// `participants` are the same two entries during `Aborting` as before it.
#[test]
fn h5_the_participants_stay_during_aborting() {
    let mut net = Net::duel();
    net.sim(GUEST).on_prepare = Resp::Silent;
    net.start_round();
    net.advance_ms(300);
    let before = net.snapshot(HOST).room.attempt.expect("attempt");
    assert_eq!(before.participants.len(), 2, "precondition: {before:?}");
    net.sim(GUEST).ack_cancel = false;
    net.back(HOST).expect("cancel");
    net.advance_ms(300);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Aborting, "precondition");
    let during = room.attempt.expect("attempt");
    assert_eq!(during.participants, before.participants);
    let guest = net.snapshot(GUEST).room.attempt.expect("the guest's attempt");
    assert_eq!(guest.participants, before.participants);
}
