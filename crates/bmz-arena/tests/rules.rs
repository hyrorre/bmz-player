//! Room conditions: what the host restricts and how the check works in a running room.

mod common;

use std::time::Duration;

use bmz_arena::Action;
use bmz_arena_proto::{
    ConstantRule, ErrorCode, PeerMessage, Phase, PlayOptions, Restriction, RuleOptions, Scene,
    StartStage,
};
use common::*;

fn set_options(net: &mut Net, seat: u8, options: PlayOptions) {
    let sim = net.sim(seat);
    sim.rule_mode = options.rule_mode.clone();
    sim.ln_policy = options.ln_mode.clone();
    sim.options = options;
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

fn branch_room(guest_branch: Option<String>, free_layout: bool) -> Net {
    let mut net = Net::duel();
    if !free_layout {
        net.act(
            HOST,
            Action::SetRules { rules: RuleOptions::default(), require_same_layout: true },
        )
        .expect("rules");
    }
    if let Some(hash) = guest_branch {
        net.sim(GUEST).branch_hash = hash;
    }
    net.start_round();
    net.advance_secs(34);
    net
}

/// The branch hash is compared whether or not the room asks for the same layout.
#[test]
fn branch_hashes_must_match_even_when_the_layout_is_free() {
    let other = bmz_arena_proto::branch_hash(&[2, 1], &[0]);
    for free_layout in [true, false] {
        let net = branch_room(Some(other.clone()), free_layout);
        let aborts = net.aborts();
        assert_eq!(aborts[0].2.code, ErrorCode::BranchMismatch, "free layout {free_layout}");
        assert_eq!(aborts[0].2.stage, Some(StartStage::Loading));
        assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0, "no release");
        assert_eq!(net.snapshot(HOST).room.notice.map(|n| n.code), Some(ErrorCode::BranchMismatch));
        net.assert_quiescent();
    }
}

/// An old device that sends no branch hash is refused like one that sends another.
#[test]
fn a_missing_branch_hash_aborts() {
    let net = branch_room(Some(String::new()), true);
    let aborts = net.aborts();
    assert_eq!(aborts[0].2.code, ErrorCode::BranchMismatch);
    assert_eq!(aborts[0].2.seat, Some(GUEST));
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0);
    net.assert_quiescent();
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
