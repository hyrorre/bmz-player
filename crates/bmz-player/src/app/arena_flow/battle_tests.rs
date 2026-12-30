use bmz_arena::{Action, AllowedActions, ArenaSnapshot};
use bmz_arena_proto::{
    AbortReason, AttemptId, ErrorCode, KeyConversion, Outcome, PickMode, PlayExtras, PlayId,
    PlayedLn, Scene, SeatPlay, SeatResult, SeatStart, Standing, StartStage, assist,
};

use super::*;
use crate::app::arena_flow::lines::{ArenaLineInput, arena_lines, next_plan, seat_options};
use crate::app::arena_flow::tests::room_snapshot;
use crate::i18n::{AppLocale, Localizer};

const SHA: &str = "aa";

/// Where the match stands as the room shows it.
fn standing(snapshot: &ArenaSnapshot) -> Option<Standing> {
    Some(Standing { round: snapshot.room.round, scores: snapshot.room.scores.clone() })
}

/// A proposal of seat 2, seen from seat 1.
fn proposed(phase: Phase) -> ArenaSnapshot {
    let mut snapshot = room_snapshot(&["me", "friend"]);
    snapshot.room.phase = phase;
    let mut attempt = AttemptView {
        attempt_id: AttemptId(3),
        chart: Default::default(),
        rules_revision: 0,
        stage: None,
        players: vec![1, 2],
        outcome: None,
        participants: vec![],
        picker: Some(2),
    };
    attempt.chart.sha256 = SHA.into();
    attempt.chart.title = "Example".into();
    snapshot.room.attempt = Some(attempt);
    snapshot
}

fn pending(action: Action) -> Battle {
    Battle {
        pending: Some(Pending { request_id: 1, action, retried: false }),
        ..Default::default()
    }
}

fn propose() -> Action {
    Action::Propose { chart: Default::default(), options: Default::default(), ready: true }
}

fn ready(ready: bool) -> Action {
    Action::Ready { attempt_id: AttemptId(3), ready, options: None }
}

#[test]
fn deciding_proposes_accepts_or_says_why_not() {
    let mut battle = Battle::default();
    assert_eq!(decide(None, &battle, SHA), Decision::Refuse("arena-line-waiting-state"));

    let mut idle = room_snapshot(&["me", "friend"]);
    idle.allowed.propose = Ok(());
    assert_eq!(decide(Some(&idle), &battle, SHA), Decision::Propose);
    idle.allowed.propose = Err(ErrorCode::NotPicker);
    assert_eq!(decide(Some(&idle), &battle, SHA), Decision::Refuse("arena-error-not-picker"));

    let mut offered = proposed(Phase::Proposed);
    offered.allowed.ready = Ok(());
    assert_eq!(decide(Some(&offered), &battle, "bb"), Decision::Refuse("arena-decide-other-chart"));
    // The key held since before the proposal arrived does not accept, however long.
    battle.observe_decide_key(Some(AttemptId(3)), true);
    battle.observe_decide_key(Some(AttemptId(3)), true);
    assert_eq!(decide(Some(&offered), &battle, SHA), Decision::Ignore);
    battle.observe_decide_key(Some(AttemptId(3)), false);
    battle.observe_decide_key(Some(AttemptId(3)), true);
    assert_eq!(decide(Some(&offered), &battle, "AA"), Decision::Accept(AttemptId(3)));
    // The next proposal arms again.
    battle.observe_decide_key(Some(AttemptId(4)), true);
    assert!(!battle.decide_armed(AttemptId(4)) && !battle.decide_armed(AttemptId(3)));

    // Nothing more while something is decided.
    assert_eq!(decide(Some(&idle), &pending(propose()), SHA), Decision::Ignore);
    offered.locked = true;
    assert_eq!(decide(Some(&offered), &Battle::default(), SHA), Decision::Ignore);
}

#[test]
fn the_select_is_locked_by_pending_locked_and_cancelling() {
    let mut snapshot = room_snapshot(&["me", "friend"]);
    let none = Battle::default();
    assert!(!select_locked(Some(&snapshot), &none));
    assert!(select_locked(Some(&snapshot), &pending(propose())));
    snapshot.locked = true;
    assert!(select_locked(Some(&snapshot), &none));
    snapshot.locked = false;
    snapshot.cancelling = true;
    assert!(select_locked(Some(&snapshot), &none));
}

#[test]
fn back_takes_back_what_was_decided() {
    let allow = |mut snapshot: ArenaSnapshot, picker| {
        snapshot.locked = true;
        snapshot.room.attempt.as_mut().unwrap().picker = Some(picker);
        snapshot.allowed = AllowedActions { cancel: Ok(()), unready: Ok(()), ..snapshot.allowed };
        snapshot
    };
    let none = Battle::default();
    let idle = room_snapshot(&["me", "friend"]);
    assert_eq!(back(Some(&idle), &none), Back::Passthrough);
    assert_eq!(back(Some(&idle), &pending(propose())), Back::Cancel(None));
    assert_eq!(back(Some(&idle), &pending(ready(true))), Back::Unready(AttemptId(3)));
    assert_eq!(back(Some(&idle), &pending(ready(false))), Back::Ignore);
    assert_eq!(back(Some(&idle), &pending(Action::Cancel { attempt_id: None })), Back::Ignore);
    let mine = allow(proposed(Phase::Proposed), 1);
    assert_eq!(back(Some(&mine), &none), Back::Cancel(Some(AttemptId(3))));
    let mut theirs = allow(proposed(Phase::Confirm), 2);
    assert_eq!(back(Some(&theirs), &none), Back::Unready(AttemptId(3)));
    theirs.allowed.unready = Err(ErrorCode::AlreadyLoading);
    assert_eq!(back(Some(&theirs), &none), Back::Say("arena-starting"));
    theirs.cancelling = true;
    assert_eq!(back(Some(&theirs), &none), Back::Ignore);
}

#[test]
fn ready_waits_for_the_release_less_its_own_length() {
    let mut start = StartRun::new(AttemptId(1), 2, 3);
    let now = Instant::now();
    let ready = Duration::from_millis(1000);
    assert!(!start.ready_may_begin(now + Duration::from_secs(60), ready), "not released");
    start.release(now, 3000);
    // A repeated release does not move the time.
    start.release(now + Duration::from_secs(5), 3000);
    assert!(!start.ready_may_begin(now + Duration::from_millis(1999), ready));
    assert!(start.ready_may_begin(now + Duration::from_millis(2000), ready));
    // A lead shorter than READY: at once.
    let mut start = StartRun::new(AttemptId(1), 2, 3);
    start.release(now, 100);
    assert!(start.ready_may_begin(now, ready));
}

#[test]
fn judgements_are_batched_and_not_sent_twice() {
    let event = |seq| JudgeEvent {
        seq,
        time_us: 0,
        lane: 0,
        judge: 0,
        side: 0,
        delta_us: 0,
        advances: true,
        note_id: None,
    };
    let now = Instant::now();
    let mut play = LivePlay::new(PlayId(1));
    assert!(play.judges([event(1), event(2)], now).is_empty());
    // The same events again, as long as the screen did not acknowledge them.
    let sent = play.judges([event(1), event(2), event(3)], now + JUDGE_BATCH_INTERVAL);
    assert_eq!(sent, [vec![event(1), event(2), event(3)]]);
    assert!(play.judges([event(3)], now + Duration::from_secs(1)).is_empty());
    let many = (4..4 + JUDGE_BATCH_MAX as u64 + 1).map(event).collect::<Vec<_>>();
    let sent = play.judges(many, now + Duration::from_secs(2));
    assert_eq!(sent.iter().map(Vec::len).collect::<Vec<_>>(), [JUDGE_BATCH_MAX, 1]);

    assert!(play.tick_due(now));
    assert!(!play.tick_due(now + Duration::from_millis(99)));
    assert!(play.tick_due(now + TICK_INTERVAL));
}

#[test]
fn the_room_seed_is_two_seeds_of_24_bits() {
    let seed = 0xffff_abcd_ef12_3456_u64;
    assert_eq!(arrange_seeds(seed), (0x12_3456, 0xab_cdef));
    assert_eq!(start_seed(Some(0x12_3456), Some(0xab_cdef)), 0xabcd_ef12_3456);
    assert_eq!(start_seed(Some(7), None), 7);
}

#[test]
fn a_round_counts_only_for_the_entry_that_played_it() {
    let last = LastRound {
        round: Some(1),
        outcome: Outcome::Decided { winner: Some(1), forfeits: vec![] },
        results: vec![],
        participants: vec![Participant { seat: 1, membership_id: MembershipId(1) }],
        names: vec![(1, "me".into()), (2, "friend".into())],
        scores: None,
    };
    assert!(last.took_part(1, MembershipId(1)));
    assert!(!last.took_part(1, MembershipId(2)));
    assert!(!last.took_part(2, MembershipId(1)));
}

fn lines(snapshot: &ArenaSnapshot, battle: &Battle, scene: Scene) -> Vec<String> {
    let input = ArenaLineInput {
        snapshot: Some(snapshot),
        battle: Some(battle),
        scene,
        reconnecting: false,
        leaving: false,
        leave_progress: None,
        own_freq: 0,
    };
    arena_lines(Localizer::new(AppLocale::En), &input)
        .into_iter()
        .map(|line| line.replace(['\u{2068}', '\u{2069}'], ""))
        .collect()
}

#[test]
fn the_lines_follow_the_battle() {
    let none = Battle::default();
    let mut snapshot = proposed(Phase::Proposed);
    let select = lines(&snapshot, &none, Scene::Select);
    assert_eq!(select[2..], ["Proposed: Example", "Decide to get ready"]);
    snapshot.room.seats[0].have = Some(false);
    assert_eq!(lines(&snapshot, &none, Scene::Select)[3], "You do not have this chart");
    snapshot.locked = true;
    assert_eq!(lines(&snapshot, &none, Scene::Select)[3], "Press Back to cancel and change");
    snapshot.cancelling = true;
    assert_eq!(lines(&snapshot, &none, Scene::Select)[3], "Cancelling");

    let mut starting = proposed(Phase::Starting);
    starting.room.attempt.as_mut().unwrap().stage = Some(StartStage::Loading);
    starting.room.seats[0].start = Some(SeatStart::Held);
    starting.room.seats[1].start = Some(SeatStart::Loading);
    assert_eq!(lines(&starting, &none, Scene::Decide)[1], "Loading 1/2  Waiting 1/2");
    assert_eq!(lines(&proposed(Phase::Playing), &none, Scene::Play).len(), 1);
}

#[test]
fn the_result_says_who_won_and_who_chooses_next() {
    let mut snapshot = proposed(Phase::Finished);
    let outcome = Outcome::Decided { winner: Some(1), forfeits: vec![2] };
    snapshot.room.attempt.as_mut().unwrap().outcome = Some(outcome.clone());
    snapshot.room.scores = vec![bmz_arena_proto::Score { seat: 1, wins: 2 }];
    snapshot.room.seats[1].scene = Scene::Play;
    assert_eq!(next_plan(&snapshot).1, 1, "after the seat that chose");
    snapshot.room.settings.pick = PickMode::Host;
    assert_eq!(next_plan(&snapshot).1, snapshot.room.host);

    let battle = Battle {
        last_round: Some(LastRound {
            round: Some(2),
            outcome,
            results: vec![],
            participants: vec![Participant { seat: 1, membership_id: MembershipId(1) }],
            names: vec![(1, "me".into()), (2, "friend".into())],
            scores: Some(snapshot.room.scores.clone()),
        }),
        ..Default::default()
    };
    let shown = lines(&snapshot, &battle, Scene::Result);
    assert!(shown[0].contains("Win (opponent forfeited) (total 2-0)"), "{shown:?}");
    assert!(shown[1].contains("Next to choose") && shown[1].contains("return: 1"), "{shown:?}");
    // Another entry in the same seat is not told that it won.
    snapshot.my_membership_id = MembershipId(9);
    assert!(!lines(&snapshot, &battle, Scene::Result)[0].contains("Win"));
}

/// The room may already show the proposal while its answer is still on the way; a cancel that
/// names the number would be refused then.
#[test]
fn back_before_the_answer_of_a_proposal_cancels_it_without_a_number() {
    let mut snapshot = proposed(Phase::Proposed);
    snapshot.room.attempt.as_mut().unwrap().picker = Some(1);
    assert_eq!(back(Some(&snapshot), &pending(propose())), Back::Cancel(None));
}

#[test]
fn the_play_takes_longer_at_a_lower_speed() {
    assert_eq!(real_duration_us(1_000_000, 100), 1_000_000);
    assert_eq!(real_duration_us(1_000_000, 0), 1_000_000);
    assert_eq!(real_duration_us(1_000_000, 50), 2_000_000);
    assert_eq!(real_duration_us(1_000_000, 200), 500_000);
    assert_eq!(real_duration_us(1_000_000, 75), 1_333_334, "rounded up");
}

/// A decided round `round` of `rounds`, chosen by the host.
fn finished(round: u32, rounds: u32) -> ArenaSnapshot {
    let mut snapshot = proposed(Phase::Finished);
    snapshot.room.round = round;
    snapshot.room.picker = 1;
    snapshot.room.settings.rounds = rounds;
    let attempt = snapshot.room.attempt.as_mut().unwrap();
    attempt.picker = Some(1);
    attempt.outcome = Some(Outcome::Decided { winner: None, forfeits: vec![] });
    snapshot
}

#[test]
fn after_the_last_round_the_host_chooses_the_first_of_the_next_match() {
    assert_eq!(next_plan(&finished(2, 3)), (3, 2));
    assert_eq!(next_plan(&finished(3, 3)), (1, 1));
    assert_eq!(next_plan(&finished(3, 0)), (4, 2), "without a limit the rotation goes on");
}

#[test]
fn while_the_other_player_has_not_returned_the_select_waits() {
    let mut snapshot = finished(1, 3);
    snapshot.my_seat = 2;
    snapshot.allowed.propose = Ok(());
    snapshot.room.seats[0].scene = Scene::Result;
    let none = Battle::default();
    assert_eq!(decide(Some(&snapshot), &none, SHA), Decision::Refuse("arena-line-waiting-return"));
    let shown = lines(&snapshot, &none, Scene::Select);
    assert!(shown[0].contains("Round 2 of 3"), "the next round: {shown:?}");
    assert!(shown[1].starts_with("Picker You"), "the next picker: {shown:?}");
    assert_eq!(shown[2], "Waiting for the others to return");
    snapshot.room.seats[0].scene = Scene::Select;
    assert_eq!(decide(Some(&snapshot), &none, SHA), Decision::Propose);
}

#[test]
fn the_first_to_finish_is_told_what_it_waits_for() {
    let snapshot = proposed(Phase::Playing);
    let none = Battle::default();
    for scene in [Scene::Result, Scene::Select] {
        let shown = lines(&snapshot, &none, scene);
        assert_eq!(
            shown.last().unwrap(),
            "Waiting for the others to finish",
            "{scene:?}: {shown:?}"
        );
    }
    assert_eq!(lines(&snapshot, &none, Scene::Play).len(), 1);
    assert_eq!(decide(Some(&snapshot), &none, SHA), Decision::Refuse("arena-line-waiting-finish"));
}

fn extras(freq: i8, assists: u32) -> PlayExtras {
    PlayExtras { freq, assists, ..Default::default() }
}

#[test]
fn the_select_lists_the_seats_that_are_not_on_the_defaults() {
    let mut snapshot = room_snapshot(&["me", "friend"]);
    let none = Battle::default();
    let plain = lines(&snapshot, &none, Scene::Select);
    assert_eq!(plain.len(), 3);

    let three = assist::EXPAND_JUDGE | assist::BPM_GUIDE | assist::EXTRA_NOTE;
    snapshot.room.seats[1].extras =
        PlayExtras { key_mode_conversion: KeyConversion::SevenToNineKeys9, ..extras(0, three) };
    let shown = lines(&snapshot, &none, Scene::Select);
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert_eq!(shown[2], "Options  friend: 7K TO 9K (9K), EXPAND JUDGE, BPM GUIDE +1");
    assert_eq!(seat_options(snapshot.room.seats[1].extras, usize::MAX).matches(", ").count(), 3);

    snapshot.room.seats[0].extras = extras(3, 1 << 31);
    let shown = lines(&snapshot, &none, Scene::Select);
    assert!(shown[2].starts_with("Options  You: FREQ +3, ASSIST ?   friend: "), "{shown:?}");
    // Not over a play.
    assert_eq!(lines(&snapshot, &none, Scene::Play).len(), 1);
}

#[test]
fn the_select_keeps_saying_that_a_negative_freq_cannot_be_used() {
    let snapshot = room_snapshot(&["me", "friend"]);
    let none = Battle::default();
    let input = |scene| ArenaLineInput {
        snapshot: Some(&snapshot),
        battle: Some(&none),
        scene,
        reconnecting: false,
        leaving: false,
        leave_progress: None,
        own_freq: -3,
    };
    let text = Localizer::new(AppLocale::En);
    let select = arena_lines(text, &input(Scene::Select));
    assert_eq!(select.len(), 4, "{select:?}");
    let last = select[3].replace(['\u{2068}', '\u{2069}'], "");
    assert_eq!(last, "Set FREQ to 0 to +12 in the arena (now -3)");
    assert_eq!(arena_lines(text, &input(Scene::Play)).len(), 1);
}

#[test]
fn a_differing_branch_is_told_while_the_start_waits() {
    let mut snapshot = proposed(Phase::Starting);
    snapshot.room.attempt.as_mut().unwrap().stage = Some(StartStage::Loading);
    for (view, branch) in snapshot.room.seats.iter_mut().zip([0, 1]) {
        view.play = Some(SeatPlay { branch, ..Default::default() });
    }
    let none = Battle::default();
    let shown = lines(&snapshot, &none, Scene::Decide);
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert_eq!(shown[2], "#RANDOM branches differ from the opponent's (for reference)");

    snapshot.room.phase = Phase::Playing;
    assert_eq!(lines(&snapshot, &none, Scene::Play).len(), 1);
    snapshot.room.phase = Phase::Starting;
    snapshot.room.seats[1].play = Some(SeatPlay::default());
    assert_eq!(lines(&snapshot, &none, Scene::Decide).len(), 2);
}

#[test]
fn a_result_under_different_conditions_is_marked_for_reference() {
    let mut snapshot = proposed(Phase::Finished);
    let outcome = Outcome::Decided { winner: Some(1), forfeits: vec![] };
    snapshot.room.attempt.as_mut().unwrap().outcome = Some(outcome.clone());
    let result = |play| SeatResult {
        play_id: PlayId(1),
        ex: 10,
        max_ex: 20,
        rule_mode: "beatoraja".into(),
        ln_policy: "auto".into(),
        clear: Some(5),
        forfeited: false,
        play,
    };
    let shown = |mine: SeatPlay, theirs: SeatPlay| {
        let battle = Battle {
            last_round: Some(LastRound {
                round: Some(1),
                outcome: outcome.clone(),
                results: vec![(1, result(mine)), (2, result(theirs))],
                participants: vec![Participant { seat: 1, membership_id: MembershipId(1) }],
                names: vec![(1, "me".into()), (2, "friend".into())],
                scores: Some(snapshot.room.scores.clone()),
            }),
            ..Default::default()
        };
        lines(&snapshot, &battle, Scene::Result)
    };
    let plain = shown(SeatPlay::default(), SeatPlay::default());
    assert!(!plain[0].contains("(reference)"), "{plain:?}");

    let freq = SeatPlay { extras: extras(3, 0), ..Default::default() };
    let assisted =
        SeatPlay { extras: extras(0, assist::EXPAND_JUDGE), branch: 1, ..Default::default() };
    let differing = shown(freq, assisted);
    assert_eq!(differing.len(), plain.len() + 1, "{differing:?}");
    assert!(differing[0].ends_with(" (reference)"), "{differing:?}");
    assert_eq!(
        differing[2],
        "For reference: #RANDOM branches differ   You: FREQ +3   friend: EXPAND JUDGE"
    );
    // The same settings on both sides: listed, but the comparison is a fair one.
    let same = shown(freq, freq);
    assert!(!same[0].contains("(reference)"), "{same:?}");
    assert_eq!(same[2], "Options  You: FREQ +3   friend: FREQ +3");

    // The LN kind is named for every seat when it differs, also for one on the defaults.
    let played = |played_ln| SeatPlay { played_ln, ..Default::default() };
    let ln = shown(played(PlayedLn::Cn), played(PlayedLn::Hcn));
    assert!(ln[0].ends_with(" (reference)"), "{ln:?}");
    assert_eq!(ln[2], "For reference: You: CN   friend: HCN");
    let ln = shown(freq, played(PlayedLn::Ln));
    assert_eq!(ln[2], "For reference: You: FREQ +3, NO LN   friend: LN");
}

#[test]
fn a_result_decided_by_a_forfeit_is_not_marked_for_reference() {
    let mut snapshot = proposed(Phase::Finished);
    snapshot.room.seats[1].result = None;
    let result = |freq| SeatResult {
        play_id: PlayId(1),
        ex: 10,
        max_ex: 20,
        rule_mode: "beatoraja".into(),
        ln_policy: "auto".into(),
        clear: None,
        forfeited: false,
        play: SeatPlay { extras: extras(freq, 0), ..Default::default() },
    };
    let shown = |outcome: Outcome, results: Vec<(u8, SeatResult)>| {
        let participants = vec![Participant { seat: 1, membership_id: MembershipId(1) }];
        let round = LastRound::new(None, outcome, results, participants, standing(&snapshot));
        let battle = Battle { last_round: Some(round), ..Default::default() };
        lines(&snapshot, &battle, Scene::Result)
    };
    let both = || vec![(1, result(3)), (2, result(0))];
    let forfeit = shown(Outcome::Decided { winner: Some(1), forfeits: vec![2] }, both());
    assert!(!forfeit[0].contains("(reference)"), "{forfeit:?}");
    assert_eq!(forfeit[2], "Options  You: FREQ +3");
    let played = shown(Outcome::Decided { winner: Some(1), forfeits: vec![] }, both());
    assert!(played[0].ends_with(" (reference)"), "{played:?}");
    assert_eq!(played[2], "For reference: You: FREQ +3");
    let alone = shown(Outcome::Decided { winner: Some(1), forfeits: vec![] }, vec![(1, result(3))]);
    assert_eq!(alone[2], "Options  You: FREQ +3");
}

/// The names are those of the round: the peer may leave, and another one take its seat, before
/// the result arrives. A player that was not seen is told by the seat number.
#[test]
fn a_result_keeps_the_names_of_the_round() {
    let participants = [(1, 1), (2, 2)]
        .map(|(seat, id)| Participant { seat, membership_id: MembershipId(id) })
        .to_vec();
    let result = SeatResult {
        play_id: PlayId(1),
        ex: 10,
        max_ex: 20,
        rule_mode: "beatoraja".into(),
        ln_policy: "auto".into(),
        clear: None,
        forfeited: false,
        play: SeatPlay::default(),
    };
    let finish = |battle: &mut Battle, snapshot: &ArenaSnapshot| {
        battle.finish_round(
            AttemptId(3),
            Outcome::Decided { winner: None, forfeits: vec![] },
            vec![(1, result.clone()), (2, result.clone())],
            participants.clone(),
            standing(snapshot),
        );
        lines(snapshot, battle, Scene::Result)[1].clone()
    };
    let mut starting = proposed(Phase::Starting);
    starting.room.attempt.as_mut().unwrap().participants = participants.clone();
    let mut battle = Battle::default();
    battle.observe_attempt(&starting);

    // The peer left and another one took its seat: no longer a player of the attempt.
    let mut finished = starting.clone();
    finished.room.phase = Phase::Finished;
    finished.room.attempt.as_mut().unwrap().players = vec![1];
    finished.room.seats[1].name = "stranger".into();
    battle.observe_attempt(&finished);
    let shown = finish(&mut battle, &finished);
    assert!(shown.contains("friend EX 10"), "{shown}");
    finished.room.seats.pop();
    battle.observe_attempt(&finished);
    assert_eq!(finish(&mut battle, &finished), shown);

    // Never seen while it went on: not the name of whoever sits there now.
    let shown = finish(&mut Battle::default(), &finished);
    assert!(shown.contains("Seat 2 EX 10"), "{shown}");
}

/// A result told after the room went on to the next match keeps its own round and tally; what
/// the host did not send is left out, not taken from the room.
#[test]
fn a_result_does_not_take_its_round_and_tally_from_the_room() {
    let mut snapshot = room_snapshot(&["me", "friend"]);
    snapshot.room.round = 1;
    snapshot.room.scores = vec![Score { seat: 1, wins: 0 }, Score { seat: 2, wins: 0 }];
    let me = Participant { seat: snapshot.my_seat, membership_id: snapshot.my_membership_id };
    let head = |standing: Option<Standing>| {
        let mut battle = Battle::default();
        battle.finish_round(
            AttemptId(3),
            Outcome::Decided { winner: Some(2), forfeits: vec![] },
            vec![],
            vec![me],
            standing,
        );
        lines(&snapshot, &battle, Scene::Result)[0].replace(['\u{2068}', '\u{2069}'], "")
    };

    let scores = vec![Score { seat: 1, wins: 0 }, Score { seat: 2, wins: 3 }];
    let shown = head(Some(Standing { round: 3, scores }));
    assert!(shown.contains("Round 3 of 3"), "{shown}");
    assert!(shown.contains("(total 0-3)"), "{shown}");

    let shown = head(None);
    assert!(!shown.contains("Round") && !shown.contains("total"), "{shown}");
}

/// The other side lacks the chart: the proposer is told until the next proposal.
#[test]
fn a_proposal_the_other_side_cannot_play_says_why() {
    let text = "The opponent does not have this chart";
    let none = Battle::default();
    let mut snapshot = room_snapshot(&["me", "friend"]);
    snapshot.room.notice =
        Some(AbortReason { code: ErrorCode::ChartNotFound, seat: Some(2), stage: None });
    let shown = |snapshot: &ArenaSnapshot, battle: &Battle| {
        lines(snapshot, battle, Scene::Select).iter().any(|line| line == text)
    };
    assert!(shown(&snapshot, &none));
    assert!(!shown(&snapshot, &pending(propose())), "the next proposal is on its way");

    let mut proposing = proposed(Phase::Proposed);
    proposing.room.notice = snapshot.room.notice;
    assert!(!shown(&proposing, &none), "the next proposal");

    // The side without the chart was told when it was asked.
    snapshot.my_seat = 2;
    assert!(!shown(&snapshot, &none));
    snapshot.my_seat = 1;
    snapshot.room.seats.pop();
    assert!(!shown(&snapshot, &none), "it left");
}
