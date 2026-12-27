//! Room conditions: what the host restricts and how the check works in a running room.

mod common;

use std::time::Duration;

use bmz_arena::{Action, ArenaEvent, Input};
use bmz_arena_proto::{
    ConstantRule, ErrorCode, KeyConversion, Outcome, PeerMessage, Phase, PlayExtras, PlayOptions,
    PlayStart, PlayedLn, Restriction, RuleOptions, Scene, SeatPlay, SeatResult, StartStage, assist,
    branches_differ, conditions_differ,
};
use common::*;

fn set_options(net: &mut Net, seat: u8, options: PlayOptions) {
    let sim = net.sim(seat);
    sim.rule_mode = options.rule_mode.clone();
    sim.ln_policy = options.ln_mode.clone();
    sim.options = options;
}

fn decided(winner: Option<u8>, forfeits: Vec<u8>) -> Outcome {
    Outcome::Decided { winner, forfeits }
}

fn guest_picks(net: &mut Net) {
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
}

fn rules(f: impl FnOnce(&mut RuleOptions)) -> Action {
    let mut options = RuleOptions::default();
    f(&mut options);
    Action::SetRules { rules: options, require_same_layout: false }
}

#[test]
fn free_room_accepts_different_options() {
    let mut net = Net::duel();
    let host = PlayOptions {
        arrange: "random".into(),
        arrange_2p: String::new(),
        double_option: "off".into(),
        rule_mode: "beatoraja".into(),
        ln_mode: "auto".into(),
        srandom_algorithm: None,
        constant: true,
        extras: Default::default(),
    };
    let guest = PlayOptions {
        arrange: "off".into(),
        rule_mode: "dx".into(),
        ln_mode: "force_cn".into(),
        constant: false,
        ..host.clone()
    };
    set_options(&mut net, HOST, host);
    set_options(&mut net, GUEST, guest);
    net.start_round();
    net.advance_secs(30);
    let room = net.snapshot(HOST).room;
    assert_eq!(room.phase, Phase::Finished);
    let results = &room.history[0].results;
    let of = |seat: u8| &results.iter().find(|(s, _)| *s == seat).expect("result").1;
    assert_eq!((of(HOST).rule_mode.as_str(), of(HOST).ln_policy.as_str()), ("beatoraja", "auto"));
    assert_eq!((of(GUEST).rule_mode.as_str(), of(GUEST).ln_policy.as_str()), ("dx", "force_cn"));
    assert_eq!((of(HOST).ex, of(HOST).max_ex), (300, 400));
    assert_eq!((of(GUEST).ex, of(GUEST).max_ex), (300, 400));
}

#[test]
fn fixed_rule_refuses_ready_with_the_item() {
    let mut net = Net::duel();
    net.act(HOST, rules(|o| o.rule_mode = Some(Restriction::Fixed("beatoraja".into()))))
        .expect("rules");
    assert_eq!(net.snapshot(GUEST).room.rules.rules_revision, 2);
    let mut options = net.sim(GUEST).options.clone();
    options.rule_mode = "dx".into();
    net.propose(HOST, false).expect("propose");
    let attempt_id = net.attempt_id().expect("attempt");
    let answer = net.act(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options) });
    assert_eq!(answer, Err(ErrorCode::RulesViolation));
    assert_eq!(net.attempt_id(), Some(attempt_id), "the proposal stays");
    assert_eq!(net.phase(), Phase::Confirm);
}

#[test]
fn constant_off_room_refuses_constant_on() {
    let mut net = Net::duel();
    net.act(HOST, rules(|o| o.constant = Some(ConstantRule::Off))).expect("rules");
    let mut on = net.sim(HOST).options.clone();
    on.constant = true;
    set_options(&mut net, HOST, on.clone());
    assert_eq!(net.propose(HOST, true), Err(ErrorCode::RulesViolation));
    let off = net.sim(GUEST).options.clone();
    set_options(&mut net, HOST, off);
    net.propose(HOST, false).expect("propose with CONSTANT off");
    let attempt_id = net.attempt_id().expect("attempt");
    let answer = net.act(GUEST, Action::Ready { attempt_id, ready: true, options: Some(on) });
    assert_eq!(answer, Err(ErrorCode::RulesViolation));
}

#[test]
fn rule_change_before_start_withdraws_the_proposal() {
    let mut net = Net::duel();
    guest_picks(&mut net);
    net.propose(GUEST, false).expect("propose");
    assert_eq!(net.phase(), Phase::Confirm);
    let revision = net.snapshot(HOST).room.rules.rules_revision;
    net.act(HOST, rules(|o| o.rule_mode = Some(Restriction::Fixed("beatoraja".into()))))
        .expect("rules");
    let room = net.snapshot(HOST).room;
    assert_eq!(room.rules.rules_revision, revision + 1);
    assert_eq!(room.phase, Phase::Idle);
    assert_eq!(room.notice.map(|n| n.code), Some(ErrorCode::RulesChanged));
    assert!(!net.snapshot(GUEST).locked);
}

#[test]
fn host_must_cancel_before_changing_rules() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    assert_eq!(net.act(HOST, rules(|_| {})), Err(ErrorCode::Decided));
    net.back(HOST).expect("cancel");
    assert_eq!(net.act(HOST, rules(|_| {})), Ok(()));
}

#[test]
fn rule_change_after_reservation_applies_to_the_next_proposal() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.hold_between(GUEST, HOST, "start_ready");
    net.decide(GUEST).expect("accept");
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    let revision = net.snapshot(HOST).room.rules.rules_revision;
    let attempt = net.snapshot(HOST).room.attempt.expect("attempt");
    net.act(HOST, rules(|o| o.rule_mode = Some(Restriction::Fixed("beatoraja".into()))))
        .expect("rules");
    assert_eq!(
        net.snapshot(HOST).room.rules.rules_revision,
        revision,
        "this attempt keeps the old rules"
    );
    assert_eq!(
        net.snapshot(HOST).room.attempt.expect("attempt").rules_revision,
        attempt.rules_revision
    );
    net.release_held();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.rules.rules_revision, revision + 1);
    assert_eq!(net.snapshot(GUEST).room.rules.rules_revision, revision + 1);
}

#[test]
fn applied_options_are_checked_at_play_start() {
    let mut net = Net::duel();
    net.act(HOST, rules(|o| o.rule_mode = Some(Restriction::Fixed("beatoraja".into()))))
        .expect("rules");
    // The plan agrees with the rules; what the player applies does not.
    net.sim(GUEST).rule_mode = "dx".into();
    net.start_round();
    net.advance_secs(34);
    let aborts = net.aborts();
    assert_eq!(aborts[0].2.code, ErrorCode::RulesViolation);
    assert_eq!(aborts[0].2.seat, Some(GUEST));
    assert_eq!(aborts[0].2.stage, Some(StartStage::Loading));
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0);
    net.assert_quiescent();
}

fn layout_room(guest_hash: Option<&str>, required: bool) -> Net {
    let mut net = Net::duel();
    if required {
        net.act(
            HOST,
            Action::SetRules { rules: RuleOptions::default(), require_same_layout: true },
        )
        .expect("rules");
    }
    net.sim(GUEST).lane_hash = guest_hash.map(str::to_string);
    net.start_round();
    net.advance_secs(34);
    net
}

#[test]
fn same_layout_requires_matching_lane_hash() {
    for guest in [Some("different"), None] {
        let net = layout_room(guest, true);
        let aborts = net.aborts();
        assert_eq!(aborts[0].2.code, ErrorCode::LayoutMismatch, "{guest:?}");
        assert_eq!(net.release_starts(HOST), 0);
        net.assert_quiescent();
    }
    let net = layout_room(Some("lane"), true);
    assert_eq!(net.phase(), Phase::Finished);
}

#[test]
fn layout_is_not_compared_unless_required() {
    let net = layout_room(Some("different"), false);
    assert_eq!(net.phase(), Phase::Finished);
    assert!(net.aborts().is_empty());
}

#[test]
fn rules_are_part_of_the_state_every_device_sees() {
    let mut net = Net::duel();
    net.act(
        HOST,
        rules(|o| o.arrange = Some(Restriction::Allowed(vec!["off".into(), "mirror".into()]))),
    )
    .expect("rules");
    let guest = net.snapshot(GUEST).room.rules;
    assert_eq!(guest, net.snapshot(HOST).room.rules);
    assert_eq!(guest.rules_revision, 2);
    let _ = (Duration::ZERO, PeerMessage::Sync { id: 0, request_id: None });
}

// ---------------------------------------------------------------------------------------------
// Branches: #RANDOM and #SWITCH choices
// ---------------------------------------------------------------------------------------------

/// A duel in which each seat plays by the given rule and made the given branch choices.
fn ruled_room(host_rule: &str, guest_rule: &str, guest_branch: &str, same_layout: bool) -> Net {
    let mut net = Net::duel();
    if same_layout {
        net.act(
            HOST,
            Action::SetRules { rules: RuleOptions::default(), require_same_layout: true },
        )
        .expect("rules");
    }
    for (seat, rule) in [(HOST, host_rule), (GUEST, guest_rule)] {
        let mut options = net.sim(seat).options.clone();
        options.rule_mode = rule.into();
        set_options(&mut net, seat, options);
    }
    net.sim(GUEST).branch_hash = guest_branch.into();
    net
}

fn other_branch() -> String {
    bmz_arena_proto::branch_hash(&[2, 1], &[0])
}

/// Starts the round and runs it past every deadline of the start.
fn run_start(mut net: Net) -> Net {
    net.start_round();
    net.advance_secs(34);
    net
}

fn assert_branch_mismatch(net: &Net, what: &str) {
    let aborts = net.aborts();
    assert!(!aborts.is_empty(), "{what}: the attempt was not aborted");
    assert_eq!(aborts[0].2.code, ErrorCode::BranchMismatch, "{what}");
    assert_eq!(aborts[0].2.stage, Some(StartStage::Loading), "{what}");
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0, "{what}: no release");
    assert_eq!(net.snapshot(HOST).room.notice.map(|n| n.code), Some(ErrorCode::BranchMismatch));
    net.assert_quiescent();
}

/// The branch numbers of the registered plays as `seat` sees them.
fn shown_plays(net: &Net, seat: u8) -> Vec<SeatPlay> {
    net.snapshot(seat).room.seats.iter().filter_map(|s| s.play).collect()
}

fn finished_results(net: &Net, seat: u8) -> Vec<(u8, SeatResult)> {
    net.events(seat)
        .iter()
        .find_map(|e| match e {
            ArenaEvent::RoundFinished { results, .. } => Some(results.clone()),
            _ => None,
        })
        .expect("RoundFinished")
}

#[test]
fn a1_lr2_and_another_rule_may_differ_in_their_branches() {
    let mut net = ruled_room("lr2", "beatoraja", &other_branch(), false);
    net.sim(GUEST).total_notes = 150;
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.propose(HOST, true).expect("propose");
    net.hold_between(GUEST, HOST, "start_ready");
    net.decide(GUEST).expect("accept");
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    for seat in [HOST, GUEST] {
        let plays = shown_plays(&net, seat);
        assert_eq!(plays.len(), 2, "seat {seat}");
        assert!(branches_differ(plays.into_iter()), "seat {seat}: told before the start");
    }
    net.release_held();
    net.advance_secs(30);
    assert_eq!(net.round_outcomes(HOST), vec![decided(Some(HOST), vec![])]);
    assert_eq!(net.round_outcomes(GUEST), vec![decided(Some(HOST), vec![])]);
    let results = finished_results(&net, HOST);
    assert_eq!(finished_results(&net, GUEST), results);
    assert_eq!(results[0].1.play.branch, 0);
    assert_eq!(results[1].1.play.branch, 1);
    assert_eq!((results[0].1.max_ex, results[1].1.max_ex), (400, 300));
    net.assert_quiescent_in(Phase::Finished);
}

#[test]
fn a2_two_lr2_plays_must_match() {
    let net = run_start(ruled_room("lr2", "lr2", &other_branch(), false));
    assert_branch_mismatch(&net, "lr2 and lr2");
}

/// The branch hash is compared whether or not the room asks for the same layout.
#[test]
fn a3_two_plays_without_lr2_must_match() {
    for (host, guest) in [("beatoraja", "dx"), ("lr2oraja", "beatoraja")] {
        for same_layout in [false, true] {
            let net = run_start(ruled_room(host, guest, &other_branch(), same_layout));
            assert_branch_mismatch(&net, &format!("{host} and {guest}, {same_layout}"));
        }
    }
}

#[test]
fn a4_a_room_of_the_same_layout_compares_lr2_with_the_others() {
    let net = run_start(ruled_room("lr2", "beatoraja", &other_branch(), true));
    assert_branch_mismatch(&net, "same layout");
}

/// An old device that sends no branch hash is refused like one that sends another.
#[test]
fn a5_a_malformed_branch_hash_is_refused_between_lr2_and_another_rule() {
    let valid = other_branch();
    for hash in [String::new(), valid[..63].to_string(), valid.to_uppercase()] {
        let net = run_start(ruled_room("lr2", "beatoraja", &hash, false));
        assert_branch_mismatch(&net, &hash);
        assert_eq!(net.aborts()[0].2.seat, Some(GUEST));
    }
}

#[test]
fn a6_the_same_branches_do_not_differ_and_lr2_is_read_as_text() {
    let same = bmz_arena_proto::branch_hash(&[], &[]);
    let net = run_start(ruled_room(" LR2 ", "beatoraja", &same, false));
    assert_eq!(net.phase(), Phase::Finished);
    let results = finished_results(&net, GUEST);
    assert!(!branches_differ(results.iter().map(|(_, r)| r.play)));
    // ` LR2 ` is on LR2's side: it has to match another LR2 play.
    let net = run_start(ruled_room("lr2", " LR2 ", &other_branch(), false));
    assert_branch_mismatch(&net, "lr2 and ` LR2 `");
}

// ---------------------------------------------------------------------------------------------
// FREQ, assists and key mode conversion
// ---------------------------------------------------------------------------------------------

fn extras(freq: i8, assists: u32, key_mode_conversion: KeyConversion) -> PlayExtras {
    PlayExtras { freq, assists, key_mode_conversion }
}

#[test]
fn a7_a_freq_outside_the_range_cannot_be_decided() {
    let mut net = Net::duel();
    let good = net.sim(HOST).options.clone();
    let with = |freq| PlayOptions { extras: extras(freq, 0, KeyConversion::Off), ..good.clone() };
    set_options(&mut net, HOST, with(-1));
    assert_eq!(net.propose(HOST, true), Err(ErrorCode::RulesViolation));
    assert_eq!(net.phase(), Phase::Idle);
    set_options(&mut net, HOST, good.clone());
    net.propose(HOST, true).expect("propose");
    let attempt_id = net.attempt_id().expect("attempt");
    let answer = net.act(GUEST, Action::Ready { attempt_id, ready: true, options: Some(with(13)) });
    assert_eq!(answer, Err(ErrorCode::RulesViolation));
    assert_eq!(net.phase(), Phase::Confirm);
}

/// The guest plans `planned` and applies `applied`.
fn planned_and_applied(planned: PlayExtras, applied: PlayExtras) -> Net {
    let mut net = Net::duel();
    net.sim(GUEST).options.extras = planned;
    net.sim(GUEST).extras = Some(applied);
    run_start(net)
}

fn assert_aborted(net: &Net, code: ErrorCode, what: &str) {
    let aborts = net.aborts();
    assert!(!aborts.is_empty(), "{what}: the attempt was not aborted");
    assert_eq!((aborts[0].2.code, aborts[0].2.seat), (code, Some(GUEST)), "{what}");
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0, "{what}: no release");
    net.assert_quiescent();
}

#[test]
fn a8_the_applied_freq_is_checked() {
    let none = PlayExtras::default();
    let net = planned_and_applied(none, extras(-3, 0, KeyConversion::Off));
    assert_aborted(&net, ErrorCode::RulesViolation, "negative");
    let net = planned_and_applied(none, extras(2, 0, KeyConversion::Off));
    assert_aborted(&net, ErrorCode::OptionsMismatch, "not the planned one");
}

#[test]
fn a9_the_applied_assists_are_a_subset_of_the_planned_ones() {
    let planned = extras(0, assist::EXTRA_NOTE, KeyConversion::Off);
    let unplanned = extras(0, assist::EXTRA_NOTE | assist::MINE_REMOVE, KeyConversion::Off);
    let net = planned_and_applied(planned, unplanned);
    assert_aborted(&net, ErrorCode::OptionsMismatch, "an unplanned assist");
    let net = planned_and_applied(planned, PlayExtras::default());
    assert_eq!(net.phase(), Phase::Finished, "an assist that had no effect on the chart");
}

/// LR2 can read other keys than the library lists, so a planned conversion may not be applied.
/// The results show the applied one.
#[test]
fn a10_the_key_mode_conversion_is_shown_as_applied_and_not_compared() {
    let planned = extras(0, 0, KeyConversion::SevenToNine);
    let net = planned_and_applied(planned, PlayExtras::default());
    assert_eq!(net.phase(), Phase::Finished);
    let results = finished_results(&net, HOST);
    assert_eq!(results[1].1.play.extras.key_mode_conversion, KeyConversion::Off);
}

fn seat_extras(net: &Net, seat: u8, of: u8) -> (PlayExtras, Option<SeatPlay>) {
    let room = net.snapshot(seat).room;
    let view = room.seats.iter().find(|s| s.seat == of).expect("seat");
    (view.extras, view.play)
}

fn send_status(net: &mut Net, seat: u8) {
    let command = net.sim(seat).status_command();
    net.input(seat, Input::Command(command));
    net.settle();
}

#[test]
fn a11_the_extras_of_a_seat_are_shown_and_survive_a_resume() {
    let shown = extras(3, assist::EXTRA_NOTE, KeyConversion::SevenToNine);
    let mut net = Net::duel();
    let before = net.snapshot(HOST).room.host_seq;
    net.sim(GUEST).options.extras = shown;
    send_status(&mut net, GUEST);
    for seat in [HOST, GUEST] {
        assert_eq!(seat_extras(&net, seat, GUEST), (shown, None), "seat {seat}");
    }
    assert!(net.snapshot(HOST).room.host_seq > before);

    net.sim(GUEST).song = Duration::from_secs(60);
    net.sim(HOST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(10);
    assert_eq!(net.phase(), Phase::Playing);
    let playing = seat_extras(&net, HOST, GUEST);
    assert_eq!(playing.1.map(|p| p.extras), Some(shown));
    for during_play in [true, false] {
        if !during_play {
            net.advance_secs(80);
            assert_eq!(net.phase(), Phase::Finished);
        }
        net.disconnect(GUEST);
        net.advance_secs(2);
        net.resume(GUEST);
        net.advance_secs(2);
        for of in [HOST, GUEST] {
            assert_eq!(seat_extras(&net, GUEST, of), seat_extras(&net, HOST, of), "{during_play}");
            assert!(seat_extras(&net, GUEST, of).1.is_some(), "{during_play}");
        }
        assert_eq!(seat_extras(&net, GUEST, GUEST), playing, "{during_play}");
    }
}

#[test]
fn a14_a_lost_status_with_new_extras_is_sent_again_on_the_next_state() {
    let shown = extras(2, 0, KeyConversion::Off);
    let mut net = Net::duel();
    net.sim(GUEST).options.extras = shown;
    net.drop_next(GUEST, HOST, "status");
    send_status(&mut net, GUEST);
    assert_eq!(seat_extras(&net, HOST, GUEST).0, PlayExtras::default(), "precondition: lost");
    // Any change of the room makes a `State`, without waiting for a `Beat`.
    net.set_scene(HOST, Scene::Result);
    assert_eq!(seat_extras(&net, HOST, GUEST).0, shown);
}

#[test]
fn matching_branch_hashes_start() {
    let same = bmz_arena_proto::branch_hash(&[2, 1], &[0]);
    let mut net = Net::duel();
    net.sim(HOST).branch_hash = same.clone();
    net.sim(GUEST).branch_hash = same;
    net.start_round();
    net.advance_secs(34);
    assert_eq!(net.phase(), Phase::Finished);
    assert!(net.aborts().is_empty());
    net.assert_quiescent_in(Phase::Finished);
}

// ---------------------------------------------------------------------------------------------
// Review 3, point 2: a rule set when the round is over replaces the one reserved during the play
// ---------------------------------------------------------------------------------------------

/// A is reserved during the start, the round ends, B is set in `Finished`.
fn reserved_a_then_set_b_when_finished() -> (Net, u32) {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.hold_between(GUEST, HOST, "start_ready");
    net.decide(GUEST).expect("accept");
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    let revision = net.snapshot(HOST).room.rules.rules_revision;
    net.act(HOST, rules(|o| o.rule_mode = Some(Restriction::Fixed("beatoraja".into()))))
        .expect("reserve A");
    net.release_held();
    net.advance_secs(30);
    assert_eq!(net.phase(), Phase::Finished);
    net.act(HOST, rules(|o| o.rule_mode = Some(Restriction::Fixed("lr2".into())))).expect("set B");
    (net, revision)
}

fn assert_b_alone(net: &Net, revision: u32) {
    for seat in [HOST, GUEST] {
        let rules = net.snapshot(seat).room.rules;
        assert_eq!(rules.rules_revision, revision + 1, "seat {seat}: one revision, not two");
        assert_eq!(
            rules.options.rule_mode,
            Some(Restriction::Fixed("lr2".into())),
            "seat {seat}: B, not A"
        );
    }
}

#[test]
fn a_rule_set_when_finished_replaces_the_one_reserved_during_the_play() {
    let (mut net, revision) = reserved_a_then_set_b_when_finished();
    net.next_round().expect("next round");
    assert_b_alone(&net, revision);
    net.advance_secs(5);
    assert_b_alone(&net, revision);
}

#[test]
fn the_same_when_the_next_selection_begins_with_a_proposal() {
    let (mut net, revision) = reserved_a_then_set_b_when_finished();
    // The proposal of the next round starts the selection.
    let mut options = net.node(GUEST).sim.options.clone();
    options.rule_mode = "lr2".into();
    set_options(&mut net, GUEST, options);
    net.propose(GUEST, false).expect("propose");
    assert_b_alone(&net, revision);
    net.advance_secs(5);
    assert_b_alone(&net, revision);
}

#[test]
fn the_same_when_the_room_goes_on_by_itself() {
    let (mut net, revision) = reserved_a_then_set_b_when_finished();
    for seat in [HOST, GUEST] {
        net.set_scene(seat, Scene::Result);
        net.set_scene(seat, Scene::Select);
    }
    assert_eq!(net.phase(), Phase::Idle);
    assert_b_alone(&net, revision);
    net.advance_secs(5);
    assert_b_alone(&net, revision);
}

/// Review 5, point 6: a room fixed to CONSTANT off sends a `State` every device reads back, and
/// every device shows the same rule.
#[test]
fn g6_the_state_of_a_constant_off_room_is_read_back_by_every_device() {
    let mut net = Net::duel();
    net.act(HOST, rules(|o| o.constant = Some(ConstantRule::Off))).expect("rules");
    let states = net.sent(HOST, "state");
    assert!(!states.is_empty());
    for state in states {
        let text = serde_json::to_string(state).expect("text");
        let back: PeerMessage = serde_json::from_str(&text).expect("read back");
        assert_eq!(&back, state);
    }
    assert_eq!(net.snapshot(GUEST).room.rules.options.constant, Some(ConstantRule::Off));
    assert_eq!(net.snapshot(HOST).room.rules.options.constant, Some(ConstantRule::Off));
}

/// LR2 can read a chart listed as DP with one side only: the DOUBLE option and the 2P ARRANGE
/// are then not applied. Nothing else may differ.
#[test]
fn a15_a_side_setting_may_be_dropped_but_not_changed() {
    let run = |double: &str, arrange_2p: &str, edit: fn(&mut PlayStart)| {
        let mut net = Net::duel();
        net.sim(GUEST).options.double_option = double.into();
        net.sim(GUEST).options.arrange_2p = arrange_2p.into();
        net.sim(GUEST).edit_start = Some(edit);
        run_start(net)
    };
    let net = run("flip", "random", |start| {
        start.double_option = "off".into();
        start.arrange_2p = "off".into();
    });
    assert_eq!(net.phase(), Phase::Finished);
    let net = run("flip", "random", |start| start.arrange_2p = String::new());
    assert_eq!(net.phase(), Phase::Finished);

    let refused: [(&str, &str, fn(&mut PlayStart)); 4] = [
        ("off", "off", |start| start.double_option = "flip".into()),
        ("off", "off", |start| start.arrange_2p = "random".into()),
        ("flip", "off", |start| start.double_option = "battle".into()),
        ("off", "random", |start| start.arrange_2p = "mirror".into()),
    ];
    for (double, arrange_2p, edit) in refused {
        let net = run(double, arrange_2p, edit);
        assert_aborted(&net, ErrorCode::OptionsMismatch, &format!("{double} {arrange_2p}"));
    }
}

#[test]
fn a16_the_long_note_kind_of_each_play_is_in_its_result() {
    let mut net = Net::duel();
    net.sim(HOST).played_ln = PlayedLn::Cn;
    net.sim(GUEST).played_ln = PlayedLn::Hcn;
    let net = run_start(net);
    assert_eq!(net.phase(), Phase::Finished);
    let results = finished_results(&net, HOST);
    let kinds = results.iter().map(|(_, r)| r.play.played_ln).collect::<Vec<_>>();
    assert_eq!(kinds, [PlayedLn::Cn, PlayedLn::Hcn]);
    assert!(conditions_differ(&results));
}
