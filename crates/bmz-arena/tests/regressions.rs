//! Regression tests for the findings of the owner's review of PR #329 (hyrorre/bmz-player, issue
//! comment 7888955214). These are stage 1 of docs/arena-session-rework-spec.md section 10: each
//! test uses the current API and asserts the behaviour agreed for the rework.
//!
//! Every test is `#[ignore = "fixed by the session rework"]`, so the commits before the rework stay
//! green. Run them with `cargo test -p bmz-arena --test regressions -- --ignored`. On the current
//! implementation they are expected to fail, except the ones noted as passing in their comments.
//!
//! The comment above each test names the finding it reproduces: ① to ⑥ are the numbered findings,
//! "other N" is the Nth item of "その他", and "supplement N" is the supplement of section 10.3.

mod common;

use std::time::Duration;

use bmz_arena::{
    Action, ArenaCommand, ArenaEvent, IdSource, Input, Member, Session, SessionConfig, Timeouts,
};
use bmz_arena_proto::{
    ErrorCode, Outcome, PeerMessage, Phase, Restriction, RoomId, RoomRules, RoomSettings,
    RuleOptions, Scene, Seat,
};
use common::*;

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

fn other(seat: Seat) -> Seat {
    if seat == HOST { GUEST } else { HOST }
}

fn decided(winner: Option<Seat>, forfeits: Vec<Seat>) -> Outcome {
    Outcome::Decided { winner, forfeits }
}

/// The outcomes of the rounds a seat reported, in order (as in `stalls.rs`).
fn round_outcomes(net: &Net, seat: Seat) -> Vec<Outcome> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn closed(net: &Net, seat: Seat) -> bool {
    net.count_events(seat, |e| matches!(e, ArenaEvent::Closed { .. })) > 0
}

fn state_changes(net: &Net, seat: Seat) -> usize {
    net.count_events(seat, |e| matches!(e, ArenaEvent::StateChanged))
}

fn guest_result_seen_by_host(net: &Net) -> bool {
    net.snapshot(HOST).room.seats.iter().any(|s| s.seat == GUEST && s.result.is_some())
}

/// The seat won by its own EX or by a forfeit of the other one.
fn won_by(outcomes: &[Outcome], seat: Seat) -> bool {
    outcomes.iter().any(|o| matches!(o, Outcome::Decided { winner: Some(w), .. } if *w == seat))
}

/// Runs the clock until the host's room is `Finished`, at most 200 s.
fn run_until_finished(net: &mut Net) {
    for _ in 0..200 {
        if net.phase() == Phase::Finished {
            return;
        }
        net.advance_secs(1);
    }
    panic!("the round never finished on the host");
}

fn host_config() -> SessionConfig {
    SessionConfig {
        generation: 2,
        room_id: RoomId("room".into()),
        capacity: 2,
        my_seat: HOST,
        host_seat: HOST,
        my_name: "player1".into(),
        members: vec![Member { seat: GUEST, name: "player2".into() }],
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
        version: "test".into(),
        timeouts: Timeouts::default(),
    }
}

fn fresh_ids() -> IdSource {
    let mut n = 7_000u64;
    Box::new(move || {
        n += 1;
        n.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    })
}

/// Replaces the host's application by a new one, as `restart.rs` does. The new host counts its
/// attempts from 1 again.
fn replace_host(net: &mut Net) {
    let now = net.now;
    let node = net.node_mut(HOST);
    node.session = Session::new(host_config(), fresh_ids(), now);
    node.sim = SimPlayer::new(HOST);
}

/// Two seats play round 1 of a match of `rounds` rounds.
fn duel_with_rounds(rounds: u32) -> Net {
    Net::duel_with(NetOptions {
        settings: RoomSettings { rounds, ..RoomSettings::default() },
        ..NetOptions::default()
    })
}

/// The guest's gauge runs out after a quarter of the chart (its result comes first). The host
/// plays to the end, which is 5 s after the chart starts (`song` 5 s, lead 2 s). The host is cut
/// 1 s before its own end and comes back after `away`.
fn host_cut_after_the_guest_result(away: Duration) -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::GaugeOut { notes: 50, ex: 200 };
    net.start_round();
    net.advance_secs(4);
    assert!(guest_result_seen_by_host(&net), "precondition: the host has the guest's result");
    net.advance_ms(2_100);
    assert_eq!(net.phase(), Phase::Playing, "precondition: the host is still playing");
    net.disconnect(HOST);
    net.advance(away);
    net.resume(HOST);
    net.advance_secs(60);
    net
}

/// A round where the guest's result is held, the host's `State` that settles it is dropped, and
/// the host has decided. This is finding ⑤ (the round ends on the host only).
fn lost_settling_state(rounds: u32) -> Net {
    let mut net = duel_with_rounds(rounds);
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.start_round();
    net.advance_secs(1);
    net.hold_between(GUEST, HOST, "result");
    net.advance_secs(10);
    // Both players are on RESULT before the decision. A RESULT reported after the decision makes
    // the guest get the outcome again (the host sends a State for the change), so it is reported
    // first.
    net.set_scene(HOST, Scene::Result);
    net.set_scene(GUEST, Scene::Result);
    // The host sends the settling State several times in one step, so one dropped message does
    // not keep the outcome from the guest. Every State of that step is dropped here, and the
    // drops end after it: later States (which carry no RoundFinished) reach the guest.
    net.drop_all_between(HOST, GUEST, "state");
    net.release_held();
    net.clear_drops();
    assert_eq!(net.phase(), Phase::Finished, "precondition: the host decided");
    assert_eq!(net.round_finished(GUEST), 0, "precondition: the guest did not get the outcome");
    net
}

/// Both seats got the round's `RoundFinished` once, with the same outcome.
fn assert_round_finished_once_on_both(net: &Net) {
    assert_eq!(net.round_finished(HOST), 1, "RoundFinished on the host");
    assert_eq!(net.round_finished(GUEST), 1, "RoundFinished on the guest");
    assert_eq!(round_outcomes(net, GUEST), round_outcomes(net, HOST), "outcomes differ");
}

// ---------------------------------------------------------------------------------------------
// Finding ①: a Release from before a host restart starts the guest
// ---------------------------------------------------------------------------------------------

/// Finding ① (the `Release` has no `epoch`; a restarted host numbers attempts from 1 again).
///
/// The first attempt's `Release` is held. The host is replaced by a new application, which
/// starts an attempt numbered 1 again, and it is still loading when the held `Release` arrives.
///
/// Expected: the guest does not start (no `ReleaseStart`, `started` is false). The new host stays
/// in `Starting`. Current: the guest starts on the old `Release`.
#[test]
#[ignore = "fixed by the session rework"]
fn r1_release_from_before_a_host_restart_does_not_start_the_guest() {
    let mut net = Net::duel();
    net.hold_between(HOST, GUEST, "release");
    net.start_round();
    net.advance_secs(1);
    assert!(net.node(GUEST).sim.held, "precondition: the guest waits for the held release");

    net.disconnect(HOST);
    net.advance_secs(3);
    replace_host(&mut net);
    net.sim(HOST).load = Load::Never;
    net.resume(HOST);
    net.set_scene(HOST, Scene::Select);
    // The guest takes the new host's state first (as in restart.rs), then the new host starts.
    net.advance_secs(20);
    net.start_round();
    net.advance_secs(1);
    assert!(net.node(HOST).sim.loading, "precondition: the new host is loading");
    assert!(net.node(GUEST).sim.held, "precondition: the guest loaded and waits for the release");

    let before = net.release_starts(GUEST);
    net.release_held();
    net.advance_secs(3);
    assert_eq!(net.release_starts(GUEST), before, "the guest started on an old release");
    assert!(!net.node(GUEST).sim.started, "the guest's play clock runs");
    assert_eq!(net.phase(), Phase::Starting, "the new host left Starting");
}

// ---------------------------------------------------------------------------------------------
// Finding ②: the host's result is decided while the host is disconnected
// ---------------------------------------------------------------------------------------------

/// Finding ② (2 s). The host is cut for 2 s while it plays; the round is normal.
///
/// Expected: both seats `Decided { winner: HOST, forfeits: [] }`. Passes on the current
/// implementation, as section 10.1 predicts: it stays as a regression test.
#[test]
#[ignore = "fixed by the session rework"]
fn r2_host_down_2s_after_the_guest_result_is_a_normal_round() {
    let net = host_cut_after_the_guest_result(Duration::from_secs(2));
    for seat in [HOST, GUEST] {
        assert_eq!(round_outcomes(&net, seat), vec![decided(Some(HOST), vec![])], "seat {seat}");
    }
}

/// Finding ② (16 s). The host is cut for 16 s: after 15 s the host forfeits.
///
/// Expected: both seats `Decided { winner: GUEST, forfeits: [HOST] }`. Current: the host's seat
/// decides a win for the host with no forfeit.
#[test]
#[ignore = "fixed by the session rework"]
fn r2_host_down_16s_after_the_guest_result_forfeits_the_host() {
    let net = host_cut_after_the_guest_result(Duration::from_secs(16));
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![decided(Some(GUEST), vec![HOST])],
            "seat {seat}"
        );
    }
}

/// Finding ② (31 s). The host is cut for 31 s: the room is kept 30 s, then closed.
///
/// Expected: both seats `Void`, both seats `Closed`, no wins. Current: the host's seat decides a
/// win for the host.
#[test]
#[ignore = "fixed by the session rework"]
fn r2_host_down_31s_after_the_guest_result_is_void_on_both() {
    let net = host_cut_after_the_guest_result(Duration::from_secs(31));
    for seat in [HOST, GUEST] {
        let outcomes = round_outcomes(&net, seat);
        assert_eq!(outcomes.len(), 1, "seat {seat}: one RoundFinished");
        assert!(matches!(outcomes[0], Outcome::Void { .. }), "seat {seat}: {:?}", outcomes[0]);
        assert!(closed(&net, seat), "seat {seat} is not closed");
        assert!(
            net.snapshot(seat).room.scores.iter().all(|s| s.wins == 0),
            "seat {seat} counted a win"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Finding ③: both seats come back within 3 s, but the guest forfeits
// ---------------------------------------------------------------------------------------------

/// Finding ③. The 40 s chart. Both seats are cut within 1 s of each other and both come back
/// within 3 s, in each of the four orders (the first cut seat, the first seat back).
///
/// Expected: in every order both seats `Decided { winner: HOST, forfeits: [] }`. The four orders
/// are all run and the failures are reported together. Current: only the order with the host cut
/// first and the guest back first forfeits the guest; the other three orders pass.
#[test]
#[ignore = "fixed by the session rework"]
fn r3_both_back_within_3s_is_a_normal_round() {
    let mut failures = Vec::new();
    for (first_cut, first_back) in [(HOST, HOST), (GUEST, HOST), (HOST, GUEST), (GUEST, GUEST)] {
        let mut net = Net::duel();
        net.sim(HOST).play = Play::Finish { ex: 300 };
        net.sim(GUEST).play = Play::Finish { ex: 200 };
        net.sim(HOST).song = Duration::from_secs(40);
        net.sim(GUEST).song = Duration::from_secs(40);
        net.start_round();
        net.advance_secs(5);
        net.disconnect(first_cut);
        net.advance_secs(1);
        net.disconnect(other(first_cut));
        net.advance_secs(1);
        net.resume(first_back);
        net.advance_secs(1);
        net.resume(other(first_back));
        net.advance_secs(60);
        for seat in [HOST, GUEST] {
            let outcomes = round_outcomes(&net, seat);
            if outcomes != [decided(Some(HOST), vec![])] {
                failures.push(format!(
                    "cut {first_cut} first, back {first_back} first, seat {seat}: {outcomes:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---------------------------------------------------------------------------------------------
// Finding ④: a void attempt keeps the guest's start waiting
// ---------------------------------------------------------------------------------------------

/// Finding ④ (both the `Release` and the `Abort` are lost). The host ends the attempt as void;
/// the guest keeps its reservation and its wait for the release.
///
/// Expected: once the host is `Finished` and a heartbeat has passed, the guest holds nothing and
/// has no deadline. Current: the guest still holds its reservation and its wait.
#[test]
#[ignore = "fixed by the session rework"]
fn r4_lost_release_and_abort_do_not_keep_the_guest_waiting() {
    let mut net = Net::duel();
    net.drop_all_between(HOST, GUEST, "release");
    net.drop_all_between(HOST, GUEST, "abort");
    net.start_round();
    run_until_finished(&mut net);
    net.advance(Timeouts::default().heartbeat + Duration::from_secs(1));
    assert!(net.node(GUEST).sim.is_clear(), "the guest still holds a reservation or a wait");
    assert_eq!(net.node(GUEST).session.pending_deadline(), None, "a deadline is left");
}

/// Finding ④ (the `Abort` is lost, the `Release` arrives after the attempt was void).
///
/// Expected: the guest does not start when the late `Release` arrives. Current: the guest starts.
#[test]
#[ignore = "fixed by the session rework"]
fn r4_late_release_after_a_void_does_not_start_the_guest() {
    let mut net = Net::duel();
    net.hold_between(HOST, GUEST, "release");
    net.drop_all_between(HOST, GUEST, "abort");
    net.start_round();
    run_until_finished(&mut net);
    let before = net.release_starts(GUEST);
    net.release_held();
    net.advance_secs(3);
    assert_eq!(net.release_starts(GUEST), before, "the guest started after a void");
    assert!(!net.node(GUEST).sim.started, "the guest's play clock runs");
}

// ---------------------------------------------------------------------------------------------
// Finding ⑤: the State that settles a round is lost on the last round
// ---------------------------------------------------------------------------------------------

/// Finding ⑤ (automatic). The round's settling `State` is lost; both seats go back to SELECT and
/// the next selection is automatic.
///
/// Expected: each seat has one `RoundFinished` with the same outcome. Passes on the current
/// implementation: once the guest's selection changes, the guest gets the outcome again. The
/// manual variant below is the one that reproduces the finding.
#[test]
#[ignore = "fixed by the session rework"]
fn r5_lost_final_state_still_finishes_the_round_on_the_guest_auto() {
    let mut net = lost_settling_state(1);
    net.set_scene(HOST, Scene::Select);
    net.set_scene(GUEST, Scene::Select);
    net.advance_secs(30);
    assert_round_finished_once_on_both(&net);
}

/// Finding ⑤ (manual). The same as the automatic case, but the host moves on by `next_round`.
///
/// Expected: each seat has one `RoundFinished` with the same outcome. Current: the guest has none.
#[test]
#[ignore = "fixed by the session rework"]
fn r5_lost_final_state_still_finishes_the_round_on_the_guest_manual() {
    let mut net = lost_settling_state(1);
    net.next_round().expect("next round");
    net.advance_secs(30);
    assert_round_finished_once_on_both(&net);
}

// ---------------------------------------------------------------------------------------------
// Finding ⑥: a delayed Started makes the forfeit a void
// ---------------------------------------------------------------------------------------------

/// Plays where the host quits right after the start and the guest plays to the end. The guest's
/// `Started` reaches the host `delay` late.
fn quit_right_after_the_start(delay: Duration) -> Net {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 1 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.delay(GUEST, HOST, "started", delay);
    net.start_round();
    net.advance_secs(60);
    net
}

/// Finding ⑥ (100 ms). The `Started` arrives before the host quits.
///
/// Expected: both seats `Decided { winner: GUEST, forfeits: [HOST] }`. Passes on the current
/// implementation, as section 10.1 predicts.
#[test]
#[ignore = "fixed by the session rework"]
fn r6_abort_right_after_the_start_is_a_forfeit_with_started_delayed_100ms() {
    let net = quit_right_after_the_start(Duration::from_millis(100));
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![decided(Some(GUEST), vec![HOST])],
            "seat {seat}"
        );
    }
}

/// Finding ⑥ (3 s). The host's `PlayEnd(Aborted)` reaches the host before the guest's `Started`.
///
/// Expected: both seats `Decided { winner: GUEST, forfeits: [HOST] }`. Current: both seats get
/// `Void` with `ResultMissing`.
#[test]
#[ignore = "fixed by the session rework"]
fn r6_abort_right_after_the_start_is_a_forfeit_with_started_delayed_3s() {
    let delay = Duration::from_secs(3);
    let net = quit_right_after_the_start(delay);
    let end = net
        .log
        .iter()
        .zip(&net.log_at)
        .find(|((from, _, m), _)| *from == HOST && kind_of(m) == "play_end")
        .map(|(_, at)| *at)
        .expect("the host sent its PlayEnd");
    let started = net
        .log
        .iter()
        .zip(&net.log_at)
        .find(|((from, _, m), _)| *from == GUEST && kind_of(m) == "started")
        .map(|(_, at)| *at)
        .expect("the guest sent its Started");
    assert!(
        end < started + delay,
        "precondition: the host's PlayEnd ({end:?}) must reach the host before the guest's Started"
    );
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![decided(Some(GUEST), vec![HOST])],
            "seat {seat}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Other 1: the applied options are not compared with the planned ones
// ---------------------------------------------------------------------------------------------

/// Other 1. Both seats planned ARRANGE OFF and accepted. The guest then plays with MIRROR: the
/// `Load` is held until the guest has changed its option, so the change comes before the load.
///
/// Expected: nobody starts (no `ReleaseStart`), and the room has a `notice`. Current: both seats
/// start.
#[test]
#[ignore = "fixed by the session rework"]
fn o1_applied_options_must_match_the_planned_ones() {
    let mut net = Net::duel();
    net.hold("load");
    net.start_round();
    net.sim(GUEST).options.arrange = "mirror".into();
    net.release_held();
    net.advance_secs(34);
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0, "a seat started");
    assert!(net.snapshot(HOST).room.notice.is_some(), "no notice for the mismatch");
}

// ---------------------------------------------------------------------------------------------
// Other 2: a missing S-RANDOM algorithm id is accepted
// ---------------------------------------------------------------------------------------------

/// Other 2 (at the ready). The room fixes the S-RANDOM algorithm; the guest plays S-RANDOM with no
/// algorithm id and accepts.
///
/// Expected: the guest's `Ready` is refused with `RulesViolation`. Current: it is accepted; the
/// check only compares an algorithm id that is present.
#[test]
#[ignore = "fixed by the session rework"]
fn o2_srandom_room_refuses_a_missing_algorithm_at_ready() {
    let mut net = Net::duel();
    let rules = RuleOptions {
        srandom_algorithm: Some(Restriction::Fixed("x".into())),
        ..RuleOptions::default()
    };
    net.act(HOST, Action::SetRules { rules, require_same_layout: false }).expect("rules");
    net.propose(HOST, false).expect("propose");
    let attempt_id = net.attempt_id().expect("attempt");
    let mut options = net.sim(GUEST).options.clone();
    options.arrange = "s-random".into();
    options.srandom_algorithm = None;
    let answer = net.act(GUEST, Action::Ready { attempt_id, ready: true, options: Some(options) });
    assert_eq!(answer, Err(ErrorCode::RulesViolation));
}

/// Other 2 (at the play start). The guest accepts with the algorithm id and then plays without it.
///
/// Expected: nobody starts. Current: both seats start.
#[test]
#[ignore = "fixed by the session rework"]
fn o2_srandom_room_aborts_a_missing_algorithm_at_play_start() {
    let mut net = Net::duel();
    let rules = RuleOptions {
        srandom_algorithm: Some(Restriction::Fixed("x".into())),
        ..RuleOptions::default()
    };
    net.act(HOST, Action::SetRules { rules, require_same_layout: false }).expect("rules");
    let guest = &mut net.sim(GUEST).options;
    guest.arrange = "s-random".into();
    guest.srandom_algorithm = Some("x".into());
    net.hold("load");
    net.start_round();
    net.sim(GUEST).options.srandom_algorithm = None;
    net.release_held();
    net.advance_secs(34);
    assert_eq!(net.release_starts(HOST) + net.release_starts(GUEST), 0, "a seat started");
}

// ---------------------------------------------------------------------------------------------
// Other 3: an EX above the maximum is taken
// ---------------------------------------------------------------------------------------------

/// Other 3. A 200-note chart has a maximum EX of 400. The guest reports 401.
///
/// Expected: the guest does not win, and no `SeatResult` has an EX above its maximum. Current: the
/// guest wins with 401.
#[test]
#[ignore = "fixed by the session rework"]
fn o3_ex_above_the_maximum_is_not_taken() {
    let mut net = Net::duel();
    net.sim(HOST).total_notes = 200;
    net.sim(GUEST).total_notes = 200;
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 401 };
    net.start_round();
    net.advance_secs(60);
    for seat in [HOST, GUEST] {
        assert!(
            !won_by(&round_outcomes(&net, seat), GUEST),
            "seat {seat}: the guest won with an EX above the maximum"
        );
    }
    let room_results = |seat: Seat| {
        let room = net.snapshot(seat).room;
        let mut all: Vec<_> = room.history.iter().flat_map(|r| r.results.clone()).collect();
        all.extend(room.seats.iter().filter_map(|s| s.result.clone().map(|r| (s.seat, r))));
        all
    };
    for seat in [HOST, GUEST] {
        for (who, result) in room_results(seat) {
            assert!(
                result.ex <= result.max_ex,
                "seat {seat}: seat {who} has EX {} above {}",
                result.ex,
                result.max_ex
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Other 4: the revision does not move when the rounds or the opponent's screen change
// ---------------------------------------------------------------------------------------------

/// Other 4 (the rounds change). The host changes the number of rounds while idle.
///
/// Expected: both revisions move and both seats get a `StateChanged`; the guest sees the new
/// rounds. Current: the revision does not move.
#[test]
#[ignore = "fixed by the session rework"]
fn o4_revision_moves_when_the_rounds_change() {
    let mut net = Net::duel();
    let revisions = [net.snapshot(HOST).revision, net.snapshot(GUEST).revision];
    let changes = [state_changes(&net, HOST), state_changes(&net, GUEST)];
    let settings = RoomSettings { rounds: 5, ..RoomSettings::default() };
    net.act(HOST, Action::SetSettings { settings }).expect("settings");
    for (i, seat) in [HOST, GUEST].into_iter().enumerate() {
        assert!(net.snapshot(seat).revision > revisions[i], "seat {seat}: revision did not move");
        assert!(state_changes(&net, seat) > changes[i], "seat {seat}: no StateChanged");
    }
    assert_eq!(net.snapshot(GUEST).room.settings.rounds, 5, "the guest has the old rounds");
}

/// Other 4 (the opponent returns to SELECT). After a round, the guest goes back to SELECT while
/// the host stays on RESULT.
///
/// Expected: the host's revision moves and the host gets a `StateChanged`; the host's room shows the
/// guest on SELECT. Current: the host's revision does not move.
#[test]
#[ignore = "fixed by the session rework"]
fn o4_revision_moves_when_the_opponent_returns_to_select() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    net.set_scene(HOST, Scene::Result);
    net.set_scene(GUEST, Scene::Result);
    let revision = net.snapshot(HOST).revision;
    let changes = state_changes(&net, HOST);
    net.set_scene(GUEST, Scene::Select);
    assert!(net.snapshot(HOST).revision > revision, "the host's revision did not move");
    assert!(state_changes(&net, HOST) > changes, "the host got no StateChanged");
    let guest_scene =
        net.snapshot(HOST).room.seats.iter().find(|s| s.seat == GUEST).map(|s| s.scene);
    assert_eq!(guest_scene, Some(Scene::Select), "the host does not see the guest on SELECT");
}

// ---------------------------------------------------------------------------------------------
// Other 5: OpponentEnd is missing when the load fails after OpponentBegin
// ---------------------------------------------------------------------------------------------

/// Other 5. The guest's `PlayStart` reaches the host, which emits `OpponentBegin`; then the host's
/// own loading fails.
///
/// `Load::Fail` fails at once, before the guest's `PlayStart` can arrive, so the host's load never
/// completes (`Load::Never`) and the failure is sent later as `StartFailed`, as the simulated
/// player would send it.
///
/// Expected: for each seat, the number of `OpponentEnd` equals the number of `OpponentBegin`.
/// Current: the host has an `OpponentBegin` and no `OpponentEnd`.
#[test]
#[ignore = "fixed by the session rework"]
fn o5_opponent_end_follows_opponent_begin_when_the_load_fails() {
    let mut net = Net::duel();
    net.sim(HOST).load = Load::Never;
    net.start_round();
    net.advance_secs(1);
    let begins = net.count_events(HOST, |e| matches!(e, ArenaEvent::OpponentBegin { .. }));
    assert!(begins > 0, "precondition: the host got the guest's OpponentBegin");
    let attempt_id = net.attempt_id().expect("attempt");
    net.input(
        HOST,
        Input::Command(ArenaCommand::StartFailed { attempt_id, error: ErrorCode::LoadFailed }),
    );
    net.settle();
    net.advance_secs(60);
    for seat in [HOST, GUEST] {
        let begin = net.count_events(seat, |e| matches!(e, ArenaEvent::OpponentBegin { .. }));
        let end = net.count_events(seat, |e| matches!(e, ArenaEvent::OpponentEnd));
        assert_eq!(begin, end, "seat {seat}: OpponentBegin and OpponentEnd differ");
    }
}

// ---------------------------------------------------------------------------------------------
// Supplement 1: a seat cut after lost messages resyncs
// ---------------------------------------------------------------------------------------------

/// Supplement 1 (during a play). The host's messages to the guest are lost for 2 s while the
/// guest plays; the guest is disconnected, then comes back 3 s later.
///
/// Expected: both seats `Decided { winner: HOST, forfeits: [] }`, one `RoundFinished` each.
/// Passes on the current implementation, as section 10.3 predicts.
#[test]
#[ignore = "fixed by the session rework"]
fn s1_a_seat_cut_after_lost_messages_resyncs_during_a_play() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing, "precondition: a play runs");
    net.block(HOST, GUEST);
    net.advance_secs(2);
    net.disconnect(GUEST);
    net.clear_drops();
    net.advance_secs(3);
    net.resume(GUEST);
    net.advance_secs(60);
    for seat in [HOST, GUEST] {
        assert_eq!(round_outcomes(&net, seat), vec![decided(Some(HOST), vec![])], "seat {seat}");
    }
    assert_round_finished_once_on_both(&net);
}

/// Supplement 1 (before the start). The same loss happens while the proposal waits for the
/// guest's acceptance. After the resync the guest can play a round.
///
/// Expected: the guest's room equals the host's room, and a round then finishes on both seats.
#[test]
#[ignore = "fixed by the session rework"]
fn s1_a_seat_cut_after_lost_messages_resyncs_before_the_start() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    assert_eq!(net.phase(), Phase::Confirm, "precondition: the proposal waits for the guest");
    net.block(HOST, GUEST);
    net.advance_secs(2);
    net.disconnect(GUEST);
    net.clear_drops();
    net.advance_secs(3);
    net.resume(GUEST);
    net.advance_secs(20);
    assert_eq!(
        net.snapshot(GUEST).room,
        net.snapshot(HOST).room,
        "the guest's room is not the host's room"
    );
    // The disconnect withdrew the proposal, so the picker proposes again and the round is played.
    net.start_round();
    net.advance_secs(60);
    assert_round_finished_once_on_both(&net);
}

// ---------------------------------------------------------------------------------------------
// Supplement 2: start messages of a finished attempt are ignored
// ---------------------------------------------------------------------------------------------

/// Supplement 2. After round 1 is finished, the picker proposes attempt 2. Attempt 1's `Prepare`,
/// `Load` and `Release` then reach the guest late.
///
/// Expected: the guest's events for attempt 1 do not change (no `PrepareStart`, `StartChart` or
/// `ReleaseStart` for it), and attempt 2 goes on as usual. Passes on the current implementation.
#[test]
#[ignore = "fixed by the session rework"]
fn s2_start_orders_of_a_finished_attempt_are_ignored() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    let first = net.attempt_id().expect("attempt 1");
    net.next_round().expect("next round");
    let picker = net.snapshot(HOST).room.picker;
    net.decide(picker).expect("propose attempt 2");

    let of_first = |e: &ArenaEvent| {
        matches!(e, ArenaEvent::PrepareStart { attempt_id, .. } if *attempt_id == first)
            || matches!(e, ArenaEvent::StartChart { attempt_id, .. } if *attempt_id == first)
            || matches!(e, ArenaEvent::ReleaseStart { attempt_id, .. } if *attempt_id == first)
    };
    let before = net.count_events(GUEST, of_first);
    let sha256 = chart().sha256;
    net.inject(
        GUEST,
        HOST,
        PeerMessage::Prepare {
            attempt_id: first,
            sha256,
            rules_revision: 1,
            players: vec![HOST, GUEST],
            seed: 1,
            bms_random_seed: 1,
        },
    );
    net.inject(GUEST, HOST, PeerMessage::Load { attempt_id: first });
    net.inject(GUEST, HOST, PeerMessage::Release { attempt_id: first, lead_ms: 2_000 });
    assert_eq!(net.count_events(GUEST, of_first), before, "the guest acted on attempt 1");

    net.decide(other(picker)).expect("accept attempt 2");
    net.advance_secs(30);
    for seat in [HOST, GUEST] {
        assert_eq!(round_outcomes(&net, seat).len(), 2, "seat {seat}: attempt 2 did not finish");
    }
    assert_eq!(round_outcomes(&net, GUEST), round_outcomes(&net, HOST), "outcomes differ");
}
