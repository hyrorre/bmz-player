//! The eighth #329 review: after a decided round the turn goes on once from the seat that picked
//! it, whoever sits there by then.

mod common;

use std::time::Duration;

use bmz_arena::Action;
use bmz_arena_proto::{ErrorCode, Outcome, Phase, PickMode, RoomSettings, Scene, Seat};
use common::*;

const BACK: [PickMode; 2] = [PickMode::Alternate, PickMode::Rotate];
const THIRD: Seat = 3;

fn set(net: &mut Net, pick: PickMode, rounds: u32) {
    net.act(HOST, Action::SetSettings { settings: RoomSettings { pick, rounds } })
        .expect("set settings");
}

fn both_back_to_select(net: &mut Net) {
    net.set_scene(HOST, Scene::Play);
    net.set_scene(GUEST, Scene::Play);
    net.set_scene(HOST, Scene::Select);
    net.set_scene(GUEST, Scene::Select);
    net.advance_secs(5);
}

fn assert_both_ready(net: &Net) {
    let seats = net.snapshot(HOST).room.seats;
    assert_eq!(seats.len(), 2, "precondition: {seats:?}");
    assert!(seats.iter().all(|s| s.caps_ok && s.can_start), "precondition: {seats:?}");
}

/// `picker` may propose by `allowed.propose`, the other may not. Nothing is proposed.
fn assert_allowed(net: &Net, picker: Seat) {
    let other = if picker == HOST { GUEST } else { HOST };
    assert_eq!(net.snapshot(picker).allowed.propose, Ok(()), "picker: allowed.propose");
    assert_eq!(
        net.snapshot(other).allowed.propose,
        Err(ErrorCode::NotPicker),
        "other: allowed.propose"
    );
}

/// The one who picks: accepted by `allowed.propose` and by `Propose`; the other is refused by both.
fn assert_picks(net: &mut Net, picker: Seat, round: u32) {
    assert_both_ready(net);
    let other = if picker == HOST { GUEST } else { HOST };
    assert_allowed(net, picker);
    assert_eq!(net.propose(other, true), Err(ErrorCode::NotPicker), "other: Propose");
    assert_eq!(net.propose(picker, true), Ok(()), "picker: Propose");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.picker), (round, picker));
}

fn assert_attempt_picker(net: &Net, seat: Seat, picker: Seat) {
    let attempt = net.snapshot(seat).room.attempt.expect("an attempt");
    assert_eq!(attempt.picker, Some(picker), "attempt.picker as seat {seat} sees it");
}

fn three_rounds() -> RoomSettings {
    RoomSettings { pick: PickMode::Alternate, rounds: 3 }
}

fn known() -> NetOptions {
    NetOptions { settings: three_rounds(), ..Default::default() }
}

fn unknown() -> NetOptions {
    NetOptions { settings: three_rounds(), unknown_membership: true, ..Default::default() }
}

#[derive(Clone, Copy, Debug)]
enum Winner {
    Host,
    Guest,
    Draw,
}

/// Round 1 won by the host, the room `Idle` with the guest to pick round 2.
fn idle_guest_to_pick(options: NetOptions) -> Net {
    let mut net = Net::duel_with(options);
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 100 };
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    net.next_round().expect("next round");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.phase, room.round, room.picker), (Phase::Idle, 2, GUEST), "precondition");
    net
}

/// Round 2, picked by the guest, is decided: `Finished(Decided)`.
fn decided_round_of_the_guest(options: NetOptions, winner: Winner) -> Net {
    let mut net = idle_guest_to_pick(options);
    let (host, guest) = match winner {
        Winner::Host => (300, 100),
        Winner::Guest => (100, 300),
        Winner::Draw => (200, 200),
    };
    net.sim(HOST).play = Play::Finish { ex: host };
    net.sim(GUEST).play = Play::Finish { ex: guest };
    net.start_round();
    net.advance_secs(30);
    let room = net.snapshot(HOST).room;
    assert_eq!((room.phase, room.round, room.picker), (Phase::Finished, 2, GUEST), "precondition");
    assert!(
        matches!(room.attempt.and_then(|a| a.outcome), Some(Outcome::Decided { .. })),
        "precondition: decided"
    );
    assert_attempt_picker(&net, HOST, GUEST);
    net
}

/// Round 1, picked by the host, is decided: `Finished(Decided)`.
fn decided_round_of_the_host(options: NetOptions) -> Net {
    let mut net = Net::duel_with(options);
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 100 };
    net.start_round();
    net.advance_secs(30);
    let room = net.snapshot(HOST).room;
    assert_eq!((room.phase, room.round, room.picker), (Phase::Finished, 1, HOST), "precondition");
    assert_attempt_picker(&net, HOST, HOST);
    net
}

/// Round 2, picked by the guest, is being played: the guest ends at 5s, the host at 20s.
fn second_round_playing() -> Net {
    let mut net = idle_guest_to_pick(known());
    for (seat, song, ex) in [(HOST, 20, 350), (GUEST, 5, 390)] {
        let sim = net.sim(seat);
        sim.total_notes = 200;
        sim.song = Duration::from_secs(song);
        sim.play = Play::Finish { ex };
    }
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing, "precondition");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST, "precondition");
    net
}

#[derive(Clone, Copy, Debug)]
enum By {
    NextRound,
    DirectProposal,
    SelectReturn,
}

const ROUTES: [By; 3] = [By::NextRound, By::DirectProposal, By::SelectReturn];

fn go_on(net: &mut Net, by: By) {
    match by {
        By::NextRound => {
            net.next_round().expect("next round");
            assert_eq!(net.phase(), Phase::Idle, "{by:?}");
        }
        By::DirectProposal => {}
        By::SelectReturn => {
            both_back_to_select(net);
            assert_eq!(net.phase(), Phase::Idle, "{by:?}");
        }
    }
}

fn assert_next(net: &mut Net, by: By, picker: Seat, round: u32) {
    println!("route: {by:?}");
    assert_allowed(net, picker);
    go_on(net, by);
    assert_picks(net, picker, round);
}

fn assert_host_is_next(net: &mut Net, by: By, round: u32) {
    assert_next(net, by, HOST, round);
}

// ---------------------------------------------------------------------------------------------
// j1: the table of the review: after the guest's round the host picks
// ---------------------------------------------------------------------------------------------

#[test]
fn j1_a_guest_replaced_on_the_result_is_not_next() {
    for by in ROUTES {
        let mut net = decided_round_of_the_guest(known(), Winner::Host);
        net.rejoin(GUEST);
        assert_eq!(net.phase(), Phase::Finished, "precondition");
        assert_eq!(net.snapshot(HOST).room.picker, HOST);
        assert_attempt_picker(&net, HOST, GUEST);
        assert_host_is_next(&mut net, by, 3);
    }
}

#[test]
fn j1_a_guest_replaced_once_the_room_is_idle_is_not_next() {
    for by in [By::NextRound, By::SelectReturn] {
        let mut net = decided_round_of_the_guest(known(), Winner::Host);
        go_on(&mut net, by);
        assert_eq!(net.snapshot(HOST).room.picker, HOST, "{by:?}");
        net.rejoin(GUEST);
        assert_picks(&mut net, HOST, 3);
    }
}

#[test]
fn j1_the_same_guest_cut_and_resumed_is_not_next() {
    for by in ROUTES {
        let mut net = decided_round_of_the_guest(known(), Winner::Host);
        net.disconnect(GUEST);
        net.advance_secs(5);
        net.resume(GUEST);
        assert_eq!(net.snapshot(HOST).room.picker, GUEST, "{by:?}");
        assert_host_is_next(&mut net, by, 3);
    }
}

#[test]
fn j1_a_guest_replaced_during_the_play_after_its_result_is_not_next() {
    for by in ROUTES {
        let mut net = second_round_playing();
        net.advance_secs(9);
        let room = net.snapshot(HOST).room;
        let result = room.seats.iter().find(|s| s.seat == GUEST).and_then(|s| s.result.as_ref());
        assert_eq!(result.map(|r| r.ex), Some(390), "precondition: {by:?}");
        net.rejoin(GUEST);
        assert_eq!(net.snapshot(HOST).room.picker, HOST, "{by:?}");
        assert_attempt_picker(&net, HOST, GUEST);
        net.advance_secs(30);
        let room = net.snapshot(HOST).room;
        assert_eq!(room.phase, Phase::Finished, "{by:?}");
        assert_eq!(
            room.history[1].outcome,
            Outcome::Decided { winner: Some(GUEST), forfeits: vec![] },
            "{by:?}"
        );
        let wins = room.scores.iter().find(|s| s.seat == GUEST).map(|s| s.wins);
        assert_eq!(wins, Some(0), "{by:?}");
        assert_host_is_next(&mut net, by, 3);
    }
}

#[test]
fn j1_a_guest_replaced_during_the_play_before_its_result_is_not_next() {
    for by in ROUTES {
        let mut net = second_round_playing();
        net.rejoin(GUEST);
        net.advance_secs(40);
        let room = net.snapshot(HOST).room;
        assert_eq!(room.phase, Phase::Finished, "{by:?}");
        assert_eq!(
            room.history[1].outcome,
            Outcome::Decided { winner: Some(HOST), forfeits: vec![GUEST] },
            "{by:?}"
        );
        assert_host_is_next(&mut net, by, 3);
    }
}

#[test]
fn j1_a_draw_and_a_win_of_the_guest_are_consumed_the_same() {
    for winner in [Winner::Draw, Winner::Guest] {
        let mut net = decided_round_of_the_guest(known(), winner);
        if matches!(winner, Winner::Draw) {
            assert_eq!(net.snapshot(HOST).room.draws, 1, "precondition");
        }
        net.rejoin(GUEST);
        assert_host_is_next(&mut net, By::NextRound, 3);
    }
}

fn join_after_31_seconds(net: &mut Net) {
    net.disconnect(GUEST);
    net.advance_secs(31);
    net.rejoin(GUEST);
}

#[test]
fn j1_a_guest_that_joined_after_a_31_second_cut_is_not_next() {
    let mut net = decided_round_of_the_guest(known(), Winner::Host);
    join_after_31_seconds(&mut net);
    assert_host_is_next(&mut net, By::NextRound, 3);
}

fn replaced_while_the_host_was_cut(net: &mut Net) {
    net.disconnect(HOST);
    net.advance_secs(1);
    net.rejoin(GUEST);
    net.advance_secs(1);
    net.resume(HOST);
}

#[test]
fn j1_a_guest_replaced_while_the_host_was_cut_is_not_next() {
    let mut net = decided_round_of_the_guest(known(), Winner::Host);
    replaced_while_the_host_was_cut(&mut net);
    assert_host_is_next(&mut net, By::NextRound, 3);
}

#[test]
fn j1_without_entries_a_replaced_guest_is_not_next() {
    let mut net = decided_round_of_the_guest(unknown(), Winner::Host);
    net.rejoin(GUEST);
    assert_host_is_next(&mut net, By::NextRound, 3);

    let mut net = idle_guest_to_pick(unknown());
    net.sim(HOST).song = Duration::from_secs(20);
    net.sim(HOST).play = Play::Finish { ex: 350 };
    net.sim(GUEST).play = Play::Finish { ex: 390 };
    net.start_round();
    net.advance_secs(10);
    assert_eq!(net.phase(), Phase::Playing, "precondition");
    net.rejoin(GUEST);
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    assert_host_is_next(&mut net, By::NextRound, 3);

    let mut net = decided_round_of_the_guest(unknown(), Winner::Host);
    join_after_31_seconds(&mut net);
    assert_host_is_next(&mut net, By::NextRound, 3);
}

#[test]
fn j1_without_entries_a_guest_replaced_while_the_host_was_cut_is_not_next() {
    let mut net = decided_round_of_the_guest(unknown(), Winner::Host);
    let before = net.membership(GUEST);
    replaced_while_the_host_was_cut(&mut net);
    assert_ne!(net.membership(GUEST), before, "precondition: another device");
    assert_host_is_next(&mut net, By::NextRound, 3);
}

#[test]
fn j1_the_seat_left_empty_gives_the_host_the_next_round() {
    let mut net = decided_round_of_the_guest(known(), Winner::Host);
    net.leave(GUEST);
    net.next_round().expect("next round");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.phase, room.round, room.picker), (Phase::Idle, 3, HOST));
    net.rejoin(GUEST);
    assert_picks(&mut net, HOST, 3);
}

#[test]
fn j1_the_attempt_keeps_its_picker_when_the_seat_is_left() {
    let mut net = second_round_playing();
    net.rejoin(GUEST);
    for seat in [HOST, GUEST] {
        assert_eq!(net.snapshot(seat).room.picker, HOST, "seat {seat}");
        assert_attempt_picker(&net, seat, GUEST);
    }
    net.advance_secs(40);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    for seat in [HOST, GUEST] {
        assert_eq!(net.snapshot(seat).room.picker, HOST, "seat {seat}");
        assert_attempt_picker(&net, seat, GUEST);
    }
    net.next_round().expect("next round");
    assert!(net.snapshot(HOST).room.attempt.is_none());
}

// ---------------------------------------------------------------------------------------------
// j2: a round trip through the host-fixed pick
// ---------------------------------------------------------------------------------------------

#[test]
fn j2_host_fixed_then_replaced_then_back_keeps_the_host() {
    for back in BACK {
        for by in [By::NextRound, By::SelectReturn] {
            let mut net = decided_round_of_the_guest(known(), Winner::Host);
            set(&mut net, PickMode::Host, 3);
            net.rejoin(GUEST);
            go_on(&mut net, by);
            assert_eq!(net.snapshot(HOST).room.picker, HOST, "{back:?} {by:?}");
            set(&mut net, back, 3);
            assert_picks(&mut net, HOST, 3);
        }
    }
}

#[test]
fn j2_replaced_then_host_fixed_then_back_keeps_the_host() {
    for back in BACK {
        for by in [By::NextRound, By::SelectReturn] {
            let mut net = decided_round_of_the_guest(known(), Winner::Host);
            net.rejoin(GUEST);
            set(&mut net, PickMode::Host, 3);
            go_on(&mut net, by);
            set(&mut net, back, 3);
            assert_picks(&mut net, HOST, 3);
        }
    }
}

#[test]
fn j2_comparisons_after_the_guests_round() {
    for back in BACK {
        // (a) replaced once the room went on.
        let mut net = decided_round_of_the_guest(known(), Winner::Host);
        set(&mut net, PickMode::Host, 3);
        go_on(&mut net, By::NextRound);
        net.rejoin(GUEST);
        set(&mut net, back, 3);
        assert_picks(&mut net, HOST, 3);

        // (b) nobody replaced.
        let mut net = decided_round_of_the_guest(known(), Winner::Host);
        set(&mut net, PickMode::Host, 3);
        go_on(&mut net, By::NextRound);
        set(&mut net, back, 3);
        assert_picks(&mut net, HOST, 3);

        // (c) replaced during the play.
        let mut net = second_round_playing();
        net.advance_secs(9);
        net.rejoin(GUEST);
        net.advance_secs(30);
        assert_eq!(net.phase(), Phase::Finished, "precondition");
        set(&mut net, PickMode::Host, 3);
        go_on(&mut net, By::NextRound);
        set(&mut net, back, 3);
        assert_picks(&mut net, HOST, 3);
    }
}

#[test]
fn j2_a_round_trip_gives_the_same_picker_as_no_round_trip() {
    for back in BACK {
        // (a) and (b): replaced before the room goes on, the new guest picks.
        let mut net = decided_round_of_the_host(known());
        set(&mut net, PickMode::Host, 3);
        net.rejoin(GUEST);
        go_on(&mut net, By::NextRound);
        set(&mut net, back, 3);
        assert_picks(&mut net, GUEST, 2);

        let mut net = decided_round_of_the_host(known());
        net.rejoin(GUEST);
        go_on(&mut net, By::NextRound);
        assert_picks(&mut net, GUEST, 2);

        // (c) and (d): replaced after the room went on, the host picks.
        let mut net = decided_round_of_the_host(known());
        set(&mut net, PickMode::Host, 3);
        go_on(&mut net, By::NextRound);
        net.rejoin(GUEST);
        set(&mut net, back, 3);
        assert_picks(&mut net, HOST, 2);

        let mut net = decided_round_of_the_host(known());
        go_on(&mut net, By::NextRound);
        net.rejoin(GUEST);
        assert_picks(&mut net, HOST, 2);
    }
}

// ---------------------------------------------------------------------------------------------
// j3: a void round and a pick not used yet (behaviour kept)
// ---------------------------------------------------------------------------------------------

#[test]
fn j3_a_void_round_whose_picker_left_during_the_play_goes_to_the_host() {
    for by in ROUTES {
        let mut net = idle_guest_to_pick(known());
        net.sim(HOST).play = Play::Quit { notes: 20 };
        for seat in [HOST, GUEST] {
            net.sim(seat).song = Duration::from_secs(60);
        }
        net.start_round();
        net.advance_secs(1);
        net.rejoin(GUEST);
        net.advance_secs(60);
        let room = net.snapshot(HOST).room;
        assert_eq!((room.phase, room.round, room.picker), (Phase::Finished, 2, HOST), "{by:?}");
        assert!(
            matches!(room.attempt.and_then(|a| a.outcome), Some(Outcome::Void { .. })),
            "precondition: void"
        );
        assert_attempt_picker(&net, HOST, GUEST);
        assert_host_is_next(&mut net, by, 2);
    }
}

#[test]
fn j3_a_void_round_of_a_guest_that_stays_is_still_the_guests() {
    for by in ROUTES {
        let mut net = idle_guest_to_pick(known());
        for seat in [HOST, GUEST] {
            net.sim(seat).play = Play::Quit { notes: 20 };
            net.sim(seat).song = Duration::from_secs(30);
        }
        net.start_round();
        net.advance_secs(1);
        net.disconnect(GUEST);
        net.advance_secs(5);
        net.resume(GUEST);
        net.advance_secs(41);
        let room = net.snapshot(HOST).room;
        assert_eq!((room.phase, room.round, room.picker), (Phase::Finished, 2, GUEST), "{by:?}");
        assert!(
            matches!(room.attempt.and_then(|a| a.outcome), Some(Outcome::Void { .. })),
            "precondition: void"
        );
        assert_next(&mut net, by, GUEST, 2);
    }
}

#[test]
fn j3_the_round_the_host_picked_in_the_guests_place_hands_on_to_seat_two() {
    let mut net = idle_guest_to_pick(known());
    net.rejoin(GUEST);
    assert_eq!(net.snapshot(HOST).room.picker, HOST, "precondition");
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    assert_attempt_picker(&net, HOST, HOST);
    go_on(&mut net, By::NextRound);
    assert_picks(&mut net, GUEST, 3);
}

#[test]
fn j3_the_last_round_of_a_match_is_followed_by_the_host() {
    for replaced in [false, true] {
        let options = NetOptions {
            settings: RoomSettings { pick: PickMode::Alternate, rounds: 2 },
            ..Default::default()
        };
        let mut net = decided_round_of_the_guest(options, Winner::Host);
        let session = net.snapshot(HOST).room.session_id;
        if replaced {
            net.rejoin(GUEST);
        }
        go_on(&mut net, By::NextRound);
        assert_ne!(net.snapshot(HOST).room.session_id, session, "replaced: {replaced}");
        assert_picks(&mut net, HOST, 1);
    }
}

// ---------------------------------------------------------------------------------------------
// j4: three seats, `Rotate`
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

/// The seats in the room whose connection is up.
fn present(net: &Net) -> Vec<Seat> {
    [HOST, GUEST, THIRD].into_iter().filter(|s| net.relay_has(*s) && net.node(*s).up).collect()
}

fn play_round_of(net: &mut Net, picker: Seat) {
    net.propose(picker, true).expect("propose");
    for seat in present(net) {
        if seat != picker {
            net.decide(seat).expect("accept");
        }
    }
    net.advance_secs(30);
    let room = net.snapshot(HOST).room;
    assert!(
        matches!(room.attempt.and_then(|a| a.outcome), Some(Outcome::Decided { .. })),
        "precondition: decided"
    );
}

/// `Finished(Decided)` of round 2, picked by seat 2.
fn decided_round_of_seat_two() -> Net {
    let mut net = three_seats();
    play_round_of(&mut net, HOST);
    net.next_round().expect("next round");
    play_round_of(&mut net, GUEST);
    net
}

fn allowed3(net: &Net) -> Vec<(Seat, Result<(), ErrorCode>)> {
    present(net).into_iter().map(|s| (s, net.snapshot(s).allowed.propose)).collect()
}

fn assert_picks3(net: &mut Net, picker: Seat, round: u32) {
    let ok: Vec<Seat> =
        allowed3(net).into_iter().filter(|(_, r)| r.is_ok()).map(|(s, _)| s).collect();
    assert_eq!(ok, vec![picker], "allowed.propose: {:?}", allowed3(net));
    for seat in present(net) {
        if seat != picker {
            assert_eq!(net.propose(seat, true), Err(ErrorCode::NotPicker), "seat {seat}");
        }
    }
    assert_eq!(net.propose(picker, true), Ok(()), "picker: Propose");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.picker), (round, picker));
}

#[test]
fn j4_the_order_of_three_seats() {
    let mut net = three_seats();
    for (picker, next) in [(HOST, GUEST), (GUEST, THIRD), (THIRD, HOST)] {
        play_round_of(&mut net, picker);
        net.next_round().expect("next round");
        assert_eq!(net.snapshot(HOST).room.picker, next);
    }
}

#[test]
fn j4_the_turn_goes_on_from_an_empty_seat() {
    let mut net = decided_round_of_seat_two();
    net.leave(GUEST);
    net.next_round().expect("next round");
    assert_picks3(&mut net, THIRD, 3);
}

#[test]
fn j4_a_device_that_took_the_seat_over_is_not_next() {
    for by in [By::NextRound, By::DirectProposal] {
        let mut net = decided_round_of_seat_two();
        net.rejoin(GUEST);
        if matches!(by, By::NextRound) {
            net.next_round().expect("next round");
        }
        assert_picks3(&mut net, THIRD, 3);
    }
}

#[test]
fn j4_the_turn_wraps_to_the_host_when_the_last_seat_left() {
    for replaced in [false, true] {
        let mut net = decided_round_of_seat_two();
        net.next_round().expect("next round");
        play_round_of(&mut net, THIRD);
        if replaced {
            net.rejoin(THIRD);
        } else {
            net.leave(THIRD);
        }
        net.next_round().expect("next round");
        assert_picks3(&mut net, HOST, 4);
    }
}

/// Among three a seat that is cut as the room goes on is passed over.
#[test]
fn j4_a_seat_that_is_cut_is_passed_over() {
    // (a) the seat that would be next is cut.
    let mut net = decided_round_of_seat_two();
    net.disconnect(THIRD);
    net.next_round().expect("next round");
    assert_picks3(&mut net, HOST, 3);

    // (b) the seat that picked is cut: the turn still goes on from it.
    let mut net = decided_round_of_seat_two();
    net.disconnect(GUEST);
    net.next_round().expect("next round");
    assert_picks3(&mut net, THIRD, 3);
}

#[test]
fn j4_host_fixed_and_back_with_three_seats() {
    let mut net = decided_round_of_seat_two();
    set(&mut net, PickMode::Host, 0);
    net.rejoin(GUEST);
    net.next_round().expect("next round");
    set(&mut net, PickMode::Rotate, 0);
    assert_picks3(&mut net, THIRD, 3);
}

// ---------------------------------------------------------------------------------------------
// j5: after the host's round: when the guest is replaced, and when it is cut (settled in Review 9)
// ---------------------------------------------------------------------------------------------

/// After the host's round a guest replaced on the result picks next.
#[test]
fn j5_after_the_hosts_round_the_seat_next_in_order_picks_whoever_sits_there() {
    for by in ROUTES {
        let mut net = decided_round_of_the_host(known());
        net.rejoin(GUEST);
        assert_next(&mut net, by, GUEST, 2);
    }
}

/// Replaced once the room is idle, the pick goes to the host.
#[test]
fn j5_after_the_hosts_round_a_guest_replaced_in_idle_loses_the_pick() {
    let mut net = decided_round_of_the_host(known());
    go_on(&mut net, By::NextRound);
    net.rejoin(GUEST);
    assert_picks(&mut net, HOST, 2);
}

/// With two players a guest that is cut as the room goes on keeps its turn. Among three a seat
/// that is cut is passed over (`j4_a_seat_that_is_cut_is_passed_over`).
#[test]
fn j5_a_guest_cut_while_the_room_goes_on_keeps_the_pick() {
    let mut net = decided_round_of_the_host(known());
    net.disconnect(GUEST);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
    net.resume(GUEST);
    assert_picks(&mut net, GUEST, 2);
}

/// Cut after the room went on, the guest keeps the pick too.
#[test]
fn j5_a_guest_cut_after_the_room_went_on_keeps_the_pick() {
    let mut net = decided_round_of_the_host(known());
    go_on(&mut net, By::NextRound);
    net.disconnect(GUEST);
    net.advance_secs(5);
    net.resume(GUEST);
    assert_picks(&mut net, GUEST, 2);
}

/// The host's device goes on by itself: the guest is back in the selection, the host returns to
/// it while its own connection is lost, and only then resumes.
fn go_on_while_the_host_is_cut(net: &mut Net, others: &[Seat]) {
    net.set_scene(HOST, Scene::Play);
    for &seat in others {
        net.set_scene(seat, Scene::Play);
        net.set_scene(seat, Scene::Select);
    }
    net.advance_secs(1);
    net.disconnect(HOST);
    net.advance_secs(1);
    net.set_scene(HOST, Scene::Select);
    net.advance_secs(1);
    assert_eq!(net.snapshot(HOST).room.phase, Phase::Idle, "precondition: went on while cut");
    net.resume(HOST);
    net.advance_secs(5);
}

#[test]
fn j1_the_host_keeps_its_turn_when_the_room_goes_on_while_it_is_cut() {
    let mut net = decided_round_of_the_guest(known(), Winner::Host);
    go_on_while_the_host_is_cut(&mut net, &[GUEST]);
    assert_picks(&mut net, HOST, 3);
}

#[test]
fn j2_host_fixed_and_back_around_a_cut_of_the_host_keeps_the_host() {
    for pick in BACK {
        let mut net = decided_round_of_the_guest(known(), Winner::Host);
        set(&mut net, PickMode::Host, 3);
        go_on_while_the_host_is_cut(&mut net, &[GUEST]);
        set(&mut net, pick, 3);
        assert_picks(&mut net, HOST, 3);
    }
}

#[test]
fn j4_the_host_keeps_its_turn_among_three_when_it_is_cut() {
    let mut net = three_seats();
    for picker in [HOST, GUEST, THIRD] {
        play_round_of(&mut net, picker);
        if picker != THIRD {
            net.next_round().expect("next round");
        }
    }
    go_on_while_the_host_is_cut(&mut net, &[GUEST, THIRD]);
    assert_picks3(&mut net, HOST, 4);
}
