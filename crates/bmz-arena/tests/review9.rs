//! The ninth #329 review: with two players a short cut does not cost the guest its turn, and the
//! buttons of the tests' players send what the screen of a real one would.

mod common;

use bmz_arena::Action;
use bmz_arena_proto::{ErrorCode, Outcome, Phase, PickMode, RoomSettings, Scene, Seat};
use common::*;

const THIRD: Seat = 3;

/// Round 1, picked by the host, is decided; every device is on its result screen.
fn decided_round_of_the_host(options: NetOptions) -> Net {
    let mut net = Net::duel_with(options);
    finish_round(&mut net);
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.picker), (1, HOST), "precondition");
    net
}

fn finish_round(net: &mut Net) {
    net.start_round();
    net.advance_secs(30);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Finished, "precondition");
    assert!(
        matches!(room.attempt.and_then(|a| a.outcome), Some(Outcome::Decided { .. })),
        "precondition: decided"
    );
}

fn on_the_result(net: &mut Net) {
    for seat in [HOST, GUEST] {
        net.set_scene(seat, Scene::Play);
        net.set_scene(seat, Scene::Result);
    }
    assert_eq!(net.phase(), Phase::Finished, "precondition");
}

/// `allowed.propose` and the answer to a `Propose` name the same picker.
fn assert_picks(net: &mut Net, picker: Seat, round: u32) {
    let other = if picker == HOST { GUEST } else { HOST };
    assert_eq!(net.snapshot(picker).allowed.propose, Ok(()), "picker: allowed.propose");
    assert_eq!(net.snapshot(other).allowed.propose, Err(ErrorCode::NotPicker), "other: allowed");
    assert_eq!(net.propose(other, true), Err(ErrorCode::NotPicker), "other: Propose");
    assert_eq!(net.propose(picker, true), Ok(()), "picker: Propose");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.picker), (round, picker));
}

// ---------------------------------------------------------------------------------------------
// k1: with two players the guest keeps its turn over a cut
// ---------------------------------------------------------------------------------------------

/// The table of the review: the host is back in the selection first, and the guest is cut for
/// 10 ms before or after its own return.
#[test]
fn k1_a_short_cut_on_the_result_or_in_the_selection_keeps_the_turn() {
    for cut_on_the_result in [true, false] {
        let mut net = decided_round_of_the_host(NetOptions::default());
        on_the_result(&mut net);
        net.set_scene(HOST, Scene::Select);
        assert_eq!(net.phase(), Phase::Finished, "precondition: waits for the guest");
        if !cut_on_the_result {
            net.set_scene(GUEST, Scene::Select);
        }
        net.disconnect(GUEST);
        assert_eq!(net.phase(), Phase::Idle, "the room goes on: {cut_on_the_result}");
        assert_eq!(net.snapshot(HOST).room.picker, GUEST, "{cut_on_the_result}");
        net.advance_ms(10);
        net.resume(GUEST);
        net.set_scene(GUEST, Scene::Select);
        net.advance_secs(1);
        assert_picks(&mut net, GUEST, 2);
    }
}

#[test]
fn k1_the_host_cannot_propose_while_the_guest_is_cut() {
    for go_on in [true, false] {
        let mut net = decided_round_of_the_host(NetOptions::default());
        net.disconnect(GUEST);
        if go_on {
            net.next_round().expect("next round");
        }
        assert_eq!(net.snapshot(HOST).allowed.propose, Err(ErrorCode::NotPicker), "{go_on}");
        assert_eq!(net.propose(HOST, true), Err(ErrorCode::NotPicker), "{go_on}");
        net.advance_secs(20);
        net.resume(GUEST);
        net.advance_secs(1);
        assert_picks(&mut net, GUEST, 2);
    }
}

/// The seat is given up while it is cut: it leaves, its 30 seconds run out, or another device
/// takes it. Before the room goes on another device in the seat is the next in order, as before.
#[test]
fn k1_the_pick_goes_to_the_host_when_the_cut_seat_is_given_up() {
    for (way, give_up) in [
        ("left", (|net| net.leave(GUEST)) as fn(&mut Net)),
        ("held out", |net| net.advance_secs(31)),
        ("replaced", |net| net.rejoin(GUEST)),
    ] {
        let mut net = decided_round_of_the_host(NetOptions::default());
        net.disconnect(GUEST);
        net.next_round().expect("next round");
        assert_eq!(net.snapshot(HOST).room.picker, GUEST, "precondition: {way}");
        give_up(&mut net);
        assert_eq!(net.snapshot(HOST).room.picker, HOST, "{way}");
        if !net.relay_has(GUEST) {
            assert_eq!(net.propose(HOST, true), Err(ErrorCode::NotEnoughPlayers), "{way}");
            net.rejoin(GUEST);
        }
        assert_picks(&mut net, HOST, 2);
    }
}

#[test]
fn k1_the_turn_kept_over_a_cut_is_given_back_after_host_fixed() {
    let settings = |pick| Action::SetSettings { settings: RoomSettings { pick, rounds: 0 } };
    let mut net = decided_round_of_the_host(NetOptions::default());
    net.disconnect(GUEST);
    net.act(HOST, settings(PickMode::Host)).expect("host");
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, HOST);
    net.act(HOST, settings(PickMode::Alternate)).expect("alternate");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
    net.resume(GUEST);
    assert_picks(&mut net, GUEST, 2);
}

/// Both are cut as the room goes on (the host returns to the selection on its own device),
/// whoever is back first.
#[test]
fn k1_the_guest_keeps_its_turn_when_both_are_cut() {
    for order in [[HOST, GUEST], [GUEST, HOST]] {
        let mut net = decided_round_of_the_host(NetOptions::default());
        on_the_result(&mut net);
        net.disconnect(HOST);
        net.disconnect(GUEST);
        net.advance_secs(1);
        net.set_scene(HOST, Scene::Select);
        net.set_scene(GUEST, Scene::Select);
        for seat in order {
            net.resume(seat);
            net.advance_secs(2);
        }
        assert_eq!(net.phase(), Phase::Idle, "{order:?}");
        assert_picks(&mut net, GUEST, 2);
    }
}

/// Who is held counts, not the size of the room: two players in a room for three are a duel, and
/// a third seat that is held makes the cut one be passed over, cut itself or not.
#[test]
fn k1_the_seats_held_decide_whether_a_cut_seat_is_passed_over() {
    let room_for_three = || NetOptions {
        capacity: 3,
        settings: RoomSettings { pick: PickMode::Rotate, rounds: 0 },
        ..Default::default()
    };
    let mut net = decided_round_of_the_host(room_for_three());
    net.disconnect(GUEST);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST, "two held");

    for (third_cut, next) in [(false, THIRD), (true, HOST)] {
        let mut net = decided_round_of_the_host(room_for_three());
        net.join(THIRD);
        net.disconnect(GUEST);
        if third_cut {
            net.disconnect(THIRD);
        }
        net.next_round().expect("next round");
        assert_eq!(net.snapshot(HOST).room.picker, next, "three held, third cut: {third_cut}");
    }
}

// ---------------------------------------------------------------------------------------------
// k2: decide and back of the tests' players
// ---------------------------------------------------------------------------------------------

#[test]
fn k2_decide_on_the_result_proposes_the_next_round() {
    let mut net = decided_round_of_the_host(NetOptions::default());
    assert_eq!(net.snapshot(GUEST).allowed.propose, Ok(()), "precondition");
    assert_eq!(net.decide(HOST), Err(ErrorCode::NotPicker));
    assert_eq!(net.decide(GUEST), Ok(()));
    let room = net.snapshot(HOST).room;
    assert_eq!((room.phase, room.round, room.picker), (Phase::Confirm, 2, GUEST));
    net.decide(HOST).expect("accept");
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    assert_eq!(net.snapshot(HOST).room.history.len(), 2);
}

/// Back right after a proposal: while the old attempt (or none) is still shown, and once the new
/// one is shown but the answer has not come.
#[test]
fn k2_back_takes_a_proposal_back_that_waits_for_its_answer() {
    for idle in [false, true] {
        for held in [&["state", "action_result"][..], &["action_result"][..]] {
            let case = format!("idle: {idle}, held: {held:?}");
            let mut net = decided_round_of_the_host(NetOptions::default());
            if idle {
                net.next_round().expect("next round");
            }
            let shown = net.snapshot(GUEST).room.attempt.map(|a| a.attempt_id);
            for kind in held {
                net.hold_between(HOST, GUEST, kind);
            }
            let action = net.decide_action(GUEST).expect("decide");
            let propose = net.act_nowait(GUEST, action);
            net.settle();
            let now_shown = net.snapshot(GUEST).room.attempt.map(|a| a.attempt_id);
            assert_eq!(now_shown == shown, held.len() == 2, "precondition: {case}");
            assert_eq!(net.snapshot(GUEST).allowed.cancel, Ok(()), "{case}");

            let action = net.back_action(GUEST).expect("back");
            let back = net.act_nowait(GUEST, action);
            net.settle();
            // Pressed again while the first one waits: refused, and nothing more is sent.
            assert_eq!(net.back(GUEST), Err(ErrorCode::Busy), "{case}");
            net.release_held();
            net.advance_secs(1);
            assert_eq!(net.result(GUEST, propose), Some(Ok(())), "{case}");
            assert_eq!(net.result(GUEST, back), Some(Ok(())), "{case}");
            assert_eq!(net.sent(GUEST, "cancel").len(), 1, "{case}");
            assert_eq!(net.phase(), Phase::Idle, "{case}");
            assert!(!net.snapshot(GUEST).locked, "{case}");
        }
    }
}

/// The one who did not pick takes back its acceptance only; the proposal stays.
#[test]
fn k2_back_of_the_other_player_keeps_the_proposal() {
    let mut net = decided_round_of_the_host(NetOptions::default());
    net.propose(GUEST, false).expect("propose");
    let attempt = net.attempt_id();
    net.decide(HOST).expect("accept");
    assert_eq!(net.back(HOST), Ok(()));
    assert_eq!((net.phase(), net.attempt_id()), (Phase::Confirm, attempt));
    assert_eq!(net.sent(HOST, "cancel").len(), 0);
}
