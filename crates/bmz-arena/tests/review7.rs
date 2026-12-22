//! The seventh #329 review: the retry picker given to another device in the same seat (1) or
//! kept into a new match (2), the history length used as the number of rounds consumed (3) and a
//! second end of one play put in the place of the first on the sending side (4).

mod common;

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent, Input};
use bmz_arena_proto::{
    AttemptBody, ErrorCode, Outcome, PeerMessage, Phase, PickMode, PlayEndReason, PlayId,
    PlayResult, RoomSettings, Scene, SessionId,
};
use common::*;

const BACK: [PickMode; 2] = [PickMode::Alternate, PickMode::Rotate];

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

/// The one who picks: accepted by `allowed.propose` and by `Propose`; the other is refused by both.
fn assert_picks(net: &mut Net, picker: u8, round: u32) {
    let other = if picker == HOST { GUEST } else { HOST };
    assert_eq!(net.snapshot(picker).allowed.propose, Ok(()), "picker: allowed.propose");
    assert_eq!(
        net.snapshot(other).allowed.propose,
        Err(ErrorCode::NotPicker),
        "other: allowed.propose"
    );
    assert_eq!(net.propose(other, true), Err(ErrorCode::NotPicker), "other: Propose");
    assert_eq!(net.propose(picker, true), Ok(()), "picker: Propose");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.picker), (round, picker));
}

/// Round 1 is won by the host; the guest picks round 2 and both quit by hand: `Finished(Void)`.
fn void_round_of_the_guest_with(options: NetOptions) -> Net {
    let mut net = Net::duel_with(options);
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 100 };
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished, "precondition");
    net.next_round().expect("next round");
    for seat in [HOST, GUEST] {
        net.sim(seat).play = Play::Quit { notes: 20 };
        net.sim(seat).song = Duration::from_secs(30);
    }
    net.start_round();
    net.advance_secs(41);
    let room = net.snapshot(HOST).room;
    assert_eq!((room.phase, room.round, room.picker), (Phase::Finished, 2, GUEST), "precondition");
    assert!(
        matches!(room.attempt.and_then(|a| a.outcome), Some(Outcome::Void { .. })),
        "precondition: void"
    );
    net
}

fn void_round_of_the_guest() -> Net {
    void_round_of_the_guest_with(NetOptions { settings: three_rounds(), ..Default::default() })
}

fn three_rounds() -> RoomSettings {
    RoomSettings { pick: PickMode::Alternate, rounds: 3 }
}

fn unknown() -> NetOptions {
    NetOptions { settings: three_rounds(), unknown_membership: true, ..Default::default() }
}

fn assert_both_ready(net: &Net) {
    let seats = net.snapshot(HOST).room.seats;
    assert_eq!(seats.len(), 2, "precondition: {seats:?}");
    assert!(seats.iter().all(|s| s.caps_ok && s.can_start), "precondition: {seats:?}");
}

// ---------------------------------------------------------------------------------------------
// Point 1: the retry picker belongs to the device, not to the seat
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Swap {
    DuringFinished,
    AfterNextRound,
    LostFor31Seconds,
    WhileTheHostIsCut,
}

fn swapped_guest(mut net: Net, how: Swap) -> Net {
    match how {
        Swap::DuringFinished => {
            set(&mut net, PickMode::Host, 3);
            net.rejoin(GUEST);
            assert_eq!(net.phase(), Phase::Finished, "precondition");
        }
        Swap::AfterNextRound => {
            set(&mut net, PickMode::Host, 3);
            net.next_round().expect("next round");
            net.rejoin(GUEST);
            assert_eq!(net.phase(), Phase::Idle, "precondition");
        }
        Swap::LostFor31Seconds => {
            set(&mut net, PickMode::Host, 3);
            net.disconnect(GUEST);
            net.advance_secs(31);
            net.rejoin(GUEST);
        }
        Swap::WhileTheHostIsCut => {
            set(&mut net, PickMode::Host, 3);
            net.disconnect(HOST);
            net.advance_secs(1);
            net.rejoin(GUEST);
            net.advance_secs(1);
            net.resume(HOST);
        }
    }
    net
}

fn assert_new_guest_gets_nothing(mut net: Net, back: PickMode) {
    assert_both_ready(&net);
    set(&mut net, back, 3);
    assert_picks(&mut net, HOST, 2);
}

fn new_guest_case(how: Swap) {
    for back in BACK {
        let net = swapped_guest(void_round_of_the_guest(), how);
        assert!(net.membership(GUEST).0 > 2, "precondition: another entry");
        assert_new_guest_gets_nothing(net, back);
    }
}

#[test]
fn i1_a_guest_replaced_during_finished_is_not_given_the_pick() {
    new_guest_case(Swap::DuringFinished);
}

#[test]
fn i1_a_guest_replaced_in_idle_is_not_given_the_pick() {
    new_guest_case(Swap::AfterNextRound);
}

#[test]
fn i1_a_guest_that_joined_after_a_31_second_cut_is_not_given_the_pick() {
    new_guest_case(Swap::LostFor31Seconds);
}

#[test]
fn i1_a_guest_replaced_while_the_host_was_cut_is_not_given_the_pick() {
    new_guest_case(Swap::WhileTheHostIsCut);
}

/// The seat was empty when the host came back; the new guest joins afterwards.
#[test]
fn i1_a_guest_that_left_while_the_host_was_cut_takes_the_record_with_it() {
    for options in [NetOptions { settings: three_rounds(), ..Default::default() }, unknown()] {
        let mut net = void_round_of_the_guest_with(options);
        set(&mut net, PickMode::Host, 3);
        net.disconnect(HOST);
        net.leave(GUEST);
        net.resume(HOST);
        net.rejoin(GUEST);
        assert_new_guest_gets_nothing(net, PickMode::Alternate);
    }
}

/// A relay without entries: the `Left` notice alone clears the record.
#[test]
fn i1_without_entries_a_replaced_guest_is_not_given_the_pick() {
    for how in [Swap::DuringFinished, Swap::AfterNextRound, Swap::LostFor31Seconds] {
        let net = swapped_guest(void_round_of_the_guest_with(unknown()), how);
        assert_new_guest_gets_nothing(net, PickMode::Alternate);
    }
}

#[derive(Clone, Copy)]
enum Same {
    /// Resumed before the switch back.
    Resumed,
    /// Still down at the switch back.
    Down,
    /// The host was cut and came back; the guest stayed.
    HostCut,
}

fn same_guest_case(how: Same, options: fn() -> NetOptions) {
    for back in BACK {
        let mut net = void_round_of_the_guest_with(options());
        set(&mut net, PickMode::Host, 3);
        match how {
            Same::Resumed => {
                net.disconnect(GUEST);
                net.advance_secs(5);
                net.resume(GUEST);
                set(&mut net, back, 3);
            }
            Same::Down => {
                net.disconnect(GUEST);
                net.advance_secs(5);
                set(&mut net, back, 3);
                assert_eq!(net.snapshot(HOST).room.picker, GUEST, "kept while down");
                net.resume(GUEST);
            }
            Same::HostCut => {
                net.disconnect(HOST);
                net.advance_secs(5);
                net.resume(HOST);
                set(&mut net, back, 3);
            }
        }
        assert_picks(&mut net, GUEST, 2);
    }
}

#[test]
fn i1_the_same_guest_resumed_gets_the_pick_back() {
    let known = || NetOptions { settings: three_rounds(), ..Default::default() };
    for options in [known, unknown] {
        same_guest_case(Same::Resumed, options);
        same_guest_case(Same::Down, options);
        same_guest_case(Same::HostCut, options);
    }
}

/// The settings are switched back while the seat is empty: the pick stays with the host.
#[test]
fn i1_a_switch_back_while_the_seat_is_empty_keeps_the_host() {
    let mut net = void_round_of_the_guest();
    set(&mut net, PickMode::Host, 3);
    net.leave(GUEST);
    set(&mut net, PickMode::Alternate, 3);
    net.rejoin(GUEST);
    assert_picks(&mut net, HOST, 2);
}

/// Found next to point 1: a device that entered while the host was cut had its `Hello` lost, and
/// was not able to take part until the host's next `Beat` made it send it again. It now sends it as
/// soon as the host is back.
#[test]
fn i1_a_guest_that_joined_while_the_host_was_cut_can_play() {
    let mut net = Net::duel();
    net.disconnect(HOST);
    net.advance_secs(1);
    net.rejoin(GUEST);
    net.advance_secs(1);
    let beats = net.count_sent("beat");
    net.resume(HOST);
    // Only the Beat the host sends on its return: the guest answers that one with its status
    // alone, and would send its `Hello` again on a later one.
    assert!(net.count_sent("beat") <= beats + 1, "precondition: no later Beat");
    assert_both_ready(&net);
    net.start_round();
    net.advance_secs(30);
    assert_eq!(net.round_finished(GUEST), 1);
}

// ---------------------------------------------------------------------------------------------
// Point 2: a new match starts with nothing kept for a retry
// ---------------------------------------------------------------------------------------------

fn assert_new_match(net: &Net, old: &SessionId) {
    let room = net.snapshot(HOST).room;
    assert_ne!(&room.session_id, old, "a new match");
    assert_eq!((room.phase, room.round, room.picker), (Phase::Idle, 1, HOST));
    assert!(room.history.is_empty());
    assert_eq!((room.scores.iter().map(|s| s.wins).sum::<u32>(), room.draws), (0, 0));
}

/// The settings changes of the review: at once, or in two steps (either order).
fn fix_host_and_lower(net: &mut Net, steps: u8) {
    match steps {
        0 => set(net, PickMode::Host, 1),
        1 => {
            set(net, PickMode::Host, 3);
            set(net, PickMode::Host, 1);
        }
        _ => {
            set(net, PickMode::Alternate, 1);
            set(net, PickMode::Host, 1);
        }
    }
}

fn new_match_case(by_next_round: bool) {
    for steps in 0..3 {
        for back in BACK {
            let mut net = void_round_of_the_guest();
            let old = net.snapshot(HOST).room.session_id;
            fix_host_and_lower(&mut net, steps);
            if by_next_round {
                net.next_round().expect("next round");
            } else {
                both_back_to_select(&mut net);
            }
            assert_new_match(&net, &old);
            set(&mut net, back, 1);
            assert_picks(&mut net, HOST, 1);
        }
    }
}

#[test]
fn i2_next_round_into_a_new_match_keeps_the_host_as_picker() {
    new_match_case(true);
}

#[test]
fn i2_the_automatic_advance_into_a_new_match_keeps_the_host_as_picker() {
    new_match_case(false);
}

/// Comparison: the limit is lowered once the room is `Idle`.
#[test]
fn i2_the_limit_lowered_in_idle_keeps_the_host_as_picker() {
    for back in BACK {
        let mut net = void_round_of_the_guest();
        let old = net.snapshot(HOST).room.session_id;
        set(&mut net, PickMode::Host, 3);
        net.next_round().expect("next round");
        set(&mut net, PickMode::Host, 1);
        assert_new_match(&net, &old);
        set(&mut net, back, 1);
        assert_picks(&mut net, HOST, 1);
    }
}

/// Comparison: the new match begins with a proposal made straight from `Finished`.
#[test]
fn i2_a_direct_proposal_into_a_new_match_keeps_the_host_as_picker() {
    let mut net = void_round_of_the_guest();
    set(&mut net, PickMode::Host, 1);
    assert_picks(&mut net, HOST, 1);
    net.back(HOST).expect("takes it back");
    set(&mut net, PickMode::Alternate, 1);
    assert_picks(&mut net, HOST, 1);
}

// ---------------------------------------------------------------------------------------------
// Point 3: the rounds consumed come from the round number, not the history
// ---------------------------------------------------------------------------------------------

/// A room without a limit (or with `rounds`) whose every round is a draw.
fn draws_room(rounds: u32) -> Net {
    let mut net = Net::duel_with(NetOptions {
        settings: RoomSettings { pick: PickMode::Alternate, rounds },
        ..Default::default()
    });
    for seat in [HOST, GUEST] {
        net.sim(seat).play = Play::Finish { ex: 200 };
    }
    net
}

/// Plays `count` drawn rounds; the last one stays on `Finished`.
fn play_draws(net: &mut Net, count: u32) {
    for i in 0..count {
        if net.phase() == Phase::Finished {
            net.next_round().expect("next round");
        }
        net.start_round();
        net.advance_secs(30);
        assert_eq!(net.phase(), Phase::Finished, "round {i}");
    }
}

/// `count` drawn rounds without a limit.
fn after_draws(count: u32) -> Net {
    let mut net = draws_room(0);
    play_draws(&mut net, count);
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.draws), (count, count), "precondition");
    assert_eq!(room.history.len(), 100.min(count as usize), "precondition");
    net
}

#[test]
fn i3_a_limit_the_match_has_used_begins_a_new_match_on_finished() {
    let mut net = after_draws(101);
    let old = net.snapshot(HOST).room.session_id;
    set(&mut net, PickMode::Alternate, 101);
    assert_picks(&mut net, HOST, 1);
    assert_ne!(net.snapshot(HOST).room.session_id, old);
}

#[test]
fn i3_a_limit_the_match_has_used_begins_a_new_match_in_idle() {
    let mut net = after_draws(101);
    let old = net.snapshot(HOST).room.session_id;
    net.next_round().expect("next round");
    set(&mut net, PickMode::Alternate, 101);
    assert_new_match(&net, &old);
    assert_picks(&mut net, HOST, 1);
}

#[test]
fn i3_a_limit_one_above_ends_the_match_after_that_round() {
    let mut net = after_draws(101);
    let old = net.snapshot(HOST).room.session_id;
    set(&mut net, PickMode::Alternate, 102);
    play_draws(&mut net, 1);
    let room = net.snapshot(HOST).room;
    assert_eq!((room.round, room.session_id), (102, old.clone()), "the same match");
    assert_picks(&mut net, HOST, 1);
    assert_ne!(net.snapshot(HOST).room.session_id, old);
}

#[test]
fn i3_switching_to_unlimited_drops_all_the_excess_history() {
    for idle in [false, true] {
        let mut net = draws_room(110);
        play_draws(&mut net, 102);
        assert_eq!(net.snapshot(HOST).room.history.len(), 102, "precondition");
        if idle {
            net.next_round().expect("next round");
        }
        set(&mut net, PickMode::Alternate, 0);
        for seat in [HOST, GUEST] {
            let history = net.snapshot(seat).room.history;
            assert_eq!(history.len(), 100, "seat {seat}");
            assert_eq!((history[0].round, history[99].round), (3, 102), "the latest rounds");
        }
        play_draws(&mut net, 1);
        assert_eq!(net.snapshot(HOST).room.history.len(), 100);
    }
}

/// Edges: a fresh match is not used up; a limit equal to the decided round ends the match; the
/// number of a void round and of an idle room is not counted.
#[test]
fn i3_the_limit_at_the_edges() {
    let mut net = draws_room(3);
    let old = net.snapshot(HOST).room.session_id;
    set(&mut net, PickMode::Alternate, 1);
    assert_eq!(net.snapshot(HOST).room.session_id, old, "nothing was played");
    play_draws(&mut net, 1);
    assert_picks(&mut net, HOST, 1);
    assert_ne!(net.snapshot(HOST).room.session_id, old, "the only round was played");

    let mut net = draws_room(3);
    let old = net.snapshot(HOST).room.session_id;
    play_draws(&mut net, 1);
    net.next_round().expect("next round");
    set(&mut net, PickMode::Alternate, 2);
    assert_eq!(net.snapshot(HOST).room.session_id, old, "one of two rounds was played");
    assert_picks(&mut net, GUEST, 2);

    // A void round 2 with `rounds` 2: round 2 is still to be played.
    let mut net = void_round_of_the_guest();
    let old = net.snapshot(HOST).room.session_id;
    set(&mut net, PickMode::Alternate, 2);
    assert_picks(&mut net, GUEST, 2);
    assert_eq!(net.snapshot(HOST).room.session_id, old);
}

// ---------------------------------------------------------------------------------------------
// Point 4: the sender keeps the first end of a play that holds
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

/// The clear lamp of `seat` in the record of every `RoundFinished` of `to`.
fn finished_lamps(net: &Net, to: u8, seat: u8) -> Vec<Option<u8>> {
    net.events(to)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { results, .. } => {
                results.iter().find(|(s, _)| *s == seat).map(|(_, r)| r.clear)
            }
            _ => None,
        })
        .collect()
}

fn play_id_of(net: &Net, seat: u8) -> PlayId {
    net.sent(seat, "play_start")
        .into_iter()
        .find_map(|m| match m {
            PeerMessage::Attempt { body: AttemptBody::PlayStart(start), .. } => Some(start.play_id),
            _ => None,
        })
        .expect("a registered play")
}

fn result(play_id: PlayId, clear: u8, ex: u32) -> PlayResult {
    PlayResult {
        play_id,
        ex,
        max_combo: 20,
        bp: 0,
        counts: [ex / 2, ex % 2, 0, 0, 0, 0],
        clear,
        gauge: 80.0,
        score_rate: 50.0,
    }
}

fn enter(net: &mut Net, seat: u8, command: ArenaCommand) {
    net.input(seat, Input::Command(command));
    net.settle();
}

/// The review's steps: 60 s, the guest is cut at 5 s, the host's gauge runs out (EX 35, clear 5)
/// and at 10 s the room has that result.
fn host_result_adopted_while_the_guest_is_cut() -> (Net, PlayResult) {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::GaugeOut { notes: 20, ex: 35 };
    // The gauge runs out at note 20 of 200: 6 s into the chart.
    net.sim(HOST).song = Duration::from_secs(60);
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(5);
    assert!(net.sent(HOST, "result").is_empty(), "precondition: the host still plays");
    net.disconnect(GUEST);
    net.advance_secs(5);
    let first = net
        .sent(HOST, "result")
        .into_iter()
        .find_map(|m| match m {
            PeerMessage::Attempt { body: AttemptBody::Result(result), .. } => Some(result.clone()),
            _ => None,
        })
        .expect("the host sent its result");
    let adopted = net.snapshot(HOST).room.seats.into_iter().find(|s| s.seat == HOST);
    assert_eq!(adopted.and_then(|s| s.result).and_then(|r| r.clear), Some(5), "precondition");
    (net, first)
}

fn run_to_the_end(mut net: Net) -> Net {
    net.advance_secs(80);
    assert_eq!(net.round_finished(HOST), 1);
    assert_eq!(net.round_finished(GUEST), 1);
    net
}

fn assert_five_everywhere(net: &Net) {
    for to in [HOST, GUEST] {
        assert_eq!(finished_lamps(net, to, HOST), vec![Some(5)], "seat {to}");
    }
    assert_eq!(opponent_lamps(net, GUEST), vec![5]);
}

#[derive(Clone, Copy)]
enum Back {
    GuestFirst,
    HostFirst,
}

fn second_result_case(second: Option<u8>, order: Back) {
    let (mut net, first) = host_result_adopted_while_the_guest_is_cut();
    net.disconnect(HOST);
    if let Some(clear) = second {
        enter(&mut net, HOST, ArenaCommand::Result(PlayResult { clear, ..first }));
    }
    net.advance_secs(1);
    match order {
        Back::GuestFirst => {
            net.resume(GUEST);
            net.advance_secs(1);
            net.resume(HOST);
        }
        Back::HostFirst => {
            net.resume(HOST);
            net.advance_secs(1);
            net.resume(GUEST);
        }
    }
    let net = run_to_the_end(net);
    assert_five_everywhere(&net);
}

#[test]
fn i4_a_second_result_resent_on_the_hosts_return_does_not_replace_the_first() {
    second_result_case(Some(10), Back::GuestFirst);
}

#[test]
fn i4_the_comparisons_show_the_first_result() {
    second_result_case(Some(10), Back::HostFirst);
    second_result_case(None, Back::GuestFirst);
    second_result_case(Some(5), Back::GuestFirst);
}

/// Both plays of 60 s are running and neither has sent a result.
fn playing() -> (Net, PlayId, PlayId) {
    let mut net = Net::duel();
    for seat in [HOST, GUEST] {
        net.sim(seat).play = Play::NoResult { ex: 200 };
        net.sim(seat).song = Duration::from_secs(60);
    }
    net.start_round();
    net.advance_secs(10);
    assert_eq!(net.phase(), Phase::Playing, "precondition");
    let (host, guest) = (play_id_of(&net, HOST), play_id_of(&net, GUEST));
    (net, host, guest)
}

/// Both results are entered while the sender is cut: the room is told the first one.
#[test]
fn i4_two_results_entered_while_cut_give_the_first_to_the_room() {
    for seat in [HOST, GUEST] {
        let (mut net, host_play, guest_play) = playing();
        let play = if seat == HOST { host_play } else { guest_play };
        net.disconnect(seat);
        enter(&mut net, seat, ArenaCommand::Result(result(play, 5, 35)));
        enter(&mut net, seat, ArenaCommand::Result(result(play, 10, 35)));
        net.advance_secs(2);
        net.resume(seat);
        let other = if seat == HOST { (GUEST, guest_play) } else { (HOST, host_play) };
        enter(&mut net, other.0, ArenaCommand::Result(result(other.1, 6, 100)));
        net.advance_secs(80);
        assert_eq!(finished_lamps(&net, HOST, seat), vec![Some(5)], "seat {seat}");
        assert_eq!(finished_lamps(&net, GUEST, seat), vec![Some(5)], "seat {seat}");
    }
}

/// A first result out of range holds nothing: the correct one that follows is kept and resent.
#[test]
fn i4_a_first_out_of_range_result_can_be_corrected() {
    for cut in [false, true] {
        let (mut net, host_play, _) = playing();
        if cut {
            net.disconnect(HOST);
        }
        enter(&mut net, HOST, ArenaCommand::Result(result(host_play, 10, 401)));
        enter(&mut net, HOST, ArenaCommand::Result(result(host_play, 5, 35)));
        enter(&mut net, HOST, ArenaCommand::Result(result(host_play, 10, 35)));
        if cut {
            net.advance_secs(2);
            net.resume(HOST);
        }
        let adopted = net.snapshot(GUEST).room.seats.into_iter().find(|s| s.seat == HOST);
        assert_eq!(adopted.and_then(|s| s.result).and_then(|r| r.clear), Some(5), "cut: {cut}");
        assert_eq!(opponent_lamps(&net, GUEST), vec![5], "cut: {cut}");
    }
}

/// Quitting after a result the room can take does not turn the resent play into a forfeit.
#[test]
fn i4_quitting_after_a_result_does_not_replace_it() {
    for seat in [HOST, GUEST] {
        let (mut net, host_play, guest_play) = playing();
        let play = if seat == HOST { host_play } else { guest_play };
        net.disconnect(seat);
        enter(&mut net, seat, ArenaCommand::Result(result(play, 5, 35)));
        let quit = ArenaCommand::PlayEnd { play_id: play, reason: PlayEndReason::Aborted };
        enter(&mut net, seat, quit);
        net.advance_secs(2);
        net.resume(seat);
        net.advance_secs(80);
        for to in [HOST, GUEST] {
            assert_eq!(finished_lamps(&net, to, seat), vec![Some(5)], "seat {seat} to {to}");
        }
    }
}

/// A result after quitting is not sent: the room would not take it.
#[test]
fn i4_a_result_after_quitting_is_not_sent() {
    let (mut net, host_play, _) = playing();
    let quit = ArenaCommand::PlayEnd { play_id: host_play, reason: PlayEndReason::Aborted };
    enter(&mut net, HOST, quit);
    enter(&mut net, HOST, ArenaCommand::Result(result(host_play, 5, 35)));
    assert!(net.sent(HOST, "result").is_empty());
}

/// `PlayEnd(Aborted)`, then a later end of the same play, then a result.
fn quit_then_end(net: &mut Net, seat: u8, play: PlayId, later: PlayEndReason) {
    enter(net, seat, ArenaCommand::PlayEnd { play_id: play, reason: PlayEndReason::Aborted });
    enter(net, seat, ArenaCommand::PlayEnd { play_id: play, reason: later });
    enter(net, seat, ArenaCommand::Result(result(play, 5, 300)));
}

fn assert_forfeit(net: &Net, quitter: u8, winner: u8) {
    let outcome = net.snapshot(HOST).room.last_settled.expect("settled").outcome;
    assert_eq!(outcome, Outcome::Decided { winner: Some(winner), forfeits: vec![quitter] });
}

/// No later end takes the place of a quit: not while cut (the resend would say the play
/// finished), and not while connected (nothing is sent).
#[test]
fn i4_no_later_end_replaces_a_quit() {
    for later in [PlayEndReason::Finished, PlayEndReason::Failed] {
        for seat in [HOST, GUEST] {
            for cut in [true, false] {
                let case = format!("seat {seat}, {later:?}, cut {cut}");
                let (mut net, host_play, guest_play) = playing();
                let (play, other, other_play) = if seat == HOST {
                    (host_play, GUEST, guest_play)
                } else {
                    (guest_play, HOST, host_play)
                };
                if cut {
                    net.disconnect(seat);
                }
                quit_then_end(&mut net, seat, play, later);
                if cut {
                    net.advance_secs(2);
                    net.resume(seat);
                } else {
                    assert_eq!(net.sent(seat, "play_end").len(), 1, "{case}");
                    assert!(net.sent(seat, "result").is_empty(), "{case}");
                }
                enter(&mut net, other, ArenaCommand::Result(result(other_play, 5, 100)));
                net.advance_secs(80);
                assert_forfeit(&net, seat, other);
                assert!(opponent_lamps(&net, other).is_empty(), "{case}");
            }
        }
    }
}

/// Three seats: the third is cut when the guest quits, so it has not seen the `PlayEnd`. What
/// comes after the quit must not show it a lamp that the record does not have.
#[test]
fn i4_a_third_seat_is_not_shown_a_lamp_after_a_quit() {
    for later in [PlayEndReason::Finished, PlayEndReason::Failed] {
        let third = 3;
        let mut net = Net::duel_with(NetOptions { capacity: 3, ..Default::default() });
        net.join(third);
        for seat in [HOST, GUEST, third] {
            net.sim(seat).play = Play::NoResult { ex: 200 };
            net.sim(seat).song = Duration::from_secs(60);
        }
        net.propose(HOST, true).expect("propose");
        net.decide(GUEST).expect("accept");
        net.decide(third).expect("accept");
        net.advance_secs(10);
        assert_eq!(net.phase(), Phase::Playing, "precondition");
        let play = play_id_of(&net, GUEST);
        // The third misses the quit and the states that follow it.
        net.block(GUEST, third);
        net.block(HOST, third);
        enter(
            &mut net,
            GUEST,
            ArenaCommand::PlayEnd { play_id: play, reason: PlayEndReason::Aborted },
        );
        net.clear_drops();
        enter(&mut net, GUEST, ArenaCommand::PlayEnd { play_id: play, reason: later });
        enter(&mut net, GUEST, ArenaCommand::Result(result(play, 5, 300)));
        assert!(opponent_lamps(&net, third).is_empty(), "{later:?}");
        net.advance_secs(80);
        let record = net.snapshot(HOST).room.last_settled.expect("settled");
        let guest = record.results.iter().find(|(s, _)| *s == GUEST).expect("a result");
        assert!(guest.1.forfeited, "{later:?}");
        assert!(
            net.events(third)
                .iter()
                .all(|e| !matches!(e, ArenaEvent::OpponentResult { seat, .. } if *seat == GUEST)),
            "{later:?}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// A round trip through the host-fixed pick does not shift the order
// ---------------------------------------------------------------------------------------------

/// Round 1 won by the host, the room `Idle` with the guest to pick round 2.
fn idle_guest_to_pick() -> Net {
    let mut net = Net::duel_with(NetOptions { settings: three_rounds(), ..Default::default() });
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 100 };
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    let room = net.snapshot(HOST).room;
    assert_eq!((room.phase, room.round, room.picker), (Phase::Idle, 2, GUEST), "precondition");
    net
}

fn idle_after_a_void_round() -> Net {
    let mut net = void_round_of_the_guest();
    both_back_to_select(&mut net);
    assert_eq!(net.phase(), Phase::Idle, "precondition");
    net
}

#[test]
fn i5_a_round_trip_in_idle_returns_the_pick() {
    for make in [idle_guest_to_pick, idle_after_a_void_round] {
        for back in BACK {
            let mut net = make();
            set(&mut net, PickMode::Host, 3);
            assert_eq!(net.snapshot(HOST).room.picker, HOST);
            set(&mut net, PickMode::Host, 3);
            set(&mut net, back, 3);
            set(&mut net, PickMode::Host, 3);
            set(&mut net, back, 3);
            assert_picks(&mut net, GUEST, 2);
        }
    }
}

/// `Host` chosen on the result screen of a decided round, switched back once the room is idle.
#[test]
fn i5_a_round_trip_from_a_decided_round_into_idle_returns_the_pick() {
    for by_next_round in [true, false] {
        for back in BACK {
            let mut net =
                Net::duel_with(NetOptions { settings: three_rounds(), ..Default::default() });
            net.start_round();
            net.advance_secs(30);
            assert_eq!(net.phase(), Phase::Finished, "precondition");
            set(&mut net, PickMode::Host, 3);
            if by_next_round {
                net.next_round().expect("next round");
            } else {
                both_back_to_select(&mut net);
            }
            assert_eq!(net.snapshot(HOST).room.picker, HOST);
            set(&mut net, back, 3);
            assert_picks(&mut net, GUEST, 2);
        }
    }
}

/// Comparisons: the round trip within the result screen, and a room that was host-fixed all along.
#[test]
fn i5_comparisons_of_the_decided_round() {
    let mut net = idle_guest_to_pick();
    net.start_round();
    net.advance_secs(30);
    set(&mut net, PickMode::Host, 3);
    set(&mut net, PickMode::Alternate, 3);
    assert_picks(&mut net, HOST, 3);

    let mut net = Net::duel_with(NetOptions {
        settings: RoomSettings { pick: PickMode::Host, rounds: 3 },
        ..Default::default()
    });
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    set(&mut net, PickMode::Alternate, 3);
    assert_picks(&mut net, HOST, 2);

    // Alternate and back to Host on the result: the room was host-fixed when it was decided.
    let mut net = Net::duel_with(NetOptions {
        settings: RoomSettings { pick: PickMode::Host, rounds: 3 },
        ..Default::default()
    });
    net.start_round();
    net.advance_secs(30);
    set(&mut net, PickMode::Alternate, 3);
    set(&mut net, PickMode::Host, 3);
    net.next_round().expect("next round");
    set(&mut net, PickMode::Alternate, 3);
    assert_picks(&mut net, HOST, 2);
}

/// The record of a round trip goes by the same rules as that of a void round.
#[test]
fn i5_the_idle_record_is_cleared_like_the_void_one() {
    // The guest is replaced; the new match; a proposal accepted and taken back.
    for back in BACK {
        let mut net = idle_guest_to_pick();
        set(&mut net, PickMode::Host, 3);
        net.rejoin(GUEST);
        set(&mut net, back, 3);
        assert_picks(&mut net, HOST, 2);

        let mut net = idle_guest_to_pick();
        set(&mut net, PickMode::Host, 3);
        set(&mut net, PickMode::Host, 1);
        set(&mut net, back, 1);
        assert_picks(&mut net, HOST, 1);

        let mut net = idle_guest_to_pick();
        set(&mut net, PickMode::Host, 3);
        net.propose(HOST, true).expect("propose");
        net.back(HOST).expect("takes it back");
        set(&mut net, back, 3);
        assert_picks(&mut net, HOST, 2);
    }
    // A cut is not leaving.
    let mut net = idle_guest_to_pick();
    set(&mut net, PickMode::Host, 3);
    net.disconnect(GUEST);
    net.advance_secs(5);
    set(&mut net, PickMode::Alternate, 3);
    net.resume(GUEST);
    assert_picks(&mut net, GUEST, 2);
}
