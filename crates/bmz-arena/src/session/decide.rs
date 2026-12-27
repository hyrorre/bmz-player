//! The decision of how an attempt ended. Messages, deadlines and disconnections only add facts;
//! [`decide`] is the one place that turns facts into an outcome.

use bmz_arena_proto::{
    AbortReason, ErrorCode, Outcome, PlayExtras, PlayId, PlayResult, PlayTrack, PlayedLn, Seat,
    SeatPlay, SeatResult, StartStage,
};

use super::match_::Attempt;
use super::seats::{SeatMap, SeatSet};
use crate::clean::clean_result;

/// A `PlayStart` that passed the checks of the loading stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckedPlay {
    pub play_id: PlayId,
    pub total_notes: u32,
    pub end_time_us: i64,
    pub rule_mode: String,
    pub ln_policy: String,
    pub lane_hash: Option<String>,
    pub branch_hash: String,
    pub extras: PlayExtras,
    pub played_ln: PlayedLn,
}

/// What `play` applied, its branch group numbered by first appearance in `all` (in seat order).
pub(crate) fn seat_play<'a>(
    all: impl Iterator<Item = &'a CheckedPlay>,
    play: &CheckedPlay,
) -> SeatPlay {
    let mut hashes: Vec<&str> = Vec::new();
    for other in all {
        if !hashes.contains(&other.branch_hash.as_str()) {
            hashes.push(&other.branch_hash);
        }
    }
    let branch = hashes.iter().position(|hash| *hash == play.branch_hash).unwrap_or(0) as u8;
    SeatPlay { extras: play.extras, branch, played_ln: play.played_ln }
}

/// A `Result` whose values are possible for the play it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CheckedResult(pub PlayResult);

impl CheckedResult {
    /// `None` for a result that cannot belong to the play (it is taken as not arrived). The check
    /// is made on the values as they arrived; only then are `gauge` and `score_rate` corrected.
    pub fn check(result: PlayResult, play: &CheckedPlay) -> Option<Self> {
        result_fits(&result, play.play_id, play.total_notes).then(|| Self(clean_result(result)))
    }
}

/// Whether the values can be those of a result of the play `play_id` of `total_notes` notes.
/// They are checked as they arrived (before any correction). The room and the opponent's display
/// both go by this, so that what one takes the other takes.
pub(crate) fn result_fits(result: &PlayResult, play_id: PlayId, total_notes: u32) -> bool {
    result.play_id == play_id
        && u64::from(result.ex) <= u64::from(total_notes) * 2
        && result.max_combo <= total_notes
        && result.clear <= 10
}

/// How a seat's play ended. The first one that holds is kept.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum End {
    Result(CheckedResult),
    /// Quit by hand.
    Quit,
    /// Left the room.
    Left,
    /// Disconnected for `play_resume` or longer.
    Lapsed,
}

impl End {
    pub fn is_forfeit(&self) -> bool {
        !matches!(self, End::Result(_))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SeatFacts {
    pub play: CheckedPlay,
    pub started: bool,
    pub start_failed: Option<ErrorCode>,
    pub end: Option<End>,
    /// The judge sequence; incomplete when `gap` is set.
    pub track: PlayTrack,
    pub next_batch: u32,
    pub gap: bool,
}

impl SeatFacts {
    pub fn new(play: CheckedPlay) -> Self {
        let track = PlayTrack::new(play.total_notes);
        Self {
            play,
            started: false,
            start_failed: None,
            end: None,
            track,
            next_batch: 0,
            gap: false,
        }
    }

    fn track_complete(&self) -> bool {
        !self.gap && self.track.past_notes() == self.play.total_notes
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Facts {
    /// The players only.
    pub seats: SeatMap<SeatFacts>,
    pub start_timeout: bool,
    /// The seats that were disconnected when the start confirmation ran out.
    pub down_at_timeout: SeatSet,
    pub result_timeout: bool,
    /// The host was away for `play_resume` or longer and no other player was connected when it
    /// came back: the seat is the host's.
    pub host_alone: Option<Seat>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Verdict {
    Wait,
    Done { outcome: Outcome, results: Vec<(Seat, SeatResult)> },
}

fn void(code: ErrorCode, seat: Option<Seat>, stage: Option<StartStage>) -> Outcome {
    Outcome::Void { reason: AbortReason { code, seat, stage } }
}

fn seat_result(all: &Facts, facts: &SeatFacts, ex: u32, forfeited: bool) -> SeatResult {
    SeatResult {
        play: seat_play(all.seats.values().map(|f| &f.play), &facts.play),
        play_id: facts.play.play_id,
        ex,
        max_ex: facts.play.total_notes.saturating_mul(2),
        rule_mode: facts.play.rule_mode.clone(),
        ln_policy: facts.play.ln_policy.clone(),
        clear: match &facts.end {
            Some(End::Result(result)) if !forfeited => Some(result.0.clear),
            _ => None,
        },
        forfeited,
    }
}

/// The results of the seats that have ended, for the room state.
pub(crate) fn seat_results(attempt: &Attempt, facts: &Facts) -> Vec<(Seat, SeatResult)> {
    attempt
        .players
        .iter()
        .filter_map(|seat| {
            let f = facts.seats.get(seat)?;
            let end = f.end.as_ref()?;
            let ex = match end {
                End::Result(result) => result.0.ex,
                _ => f.track.ex_score(),
            };
            Some((*seat, seat_result(facts, f, ex, end.is_forfeit())))
        })
        .collect()
}

/// Whether the facts settle the attempt, and how.
pub(crate) fn decide(attempt: &Attempt, facts: &Facts) -> Verdict {
    let seats = &facts.seats;
    // 1. A seat that did not start has failed, ended, or the confirmation ran out.
    let unstarted: Vec<Seat> = seats.iter().filter(|(_, f)| !f.started).map(|(s, _)| *s).collect();
    let broken = unstarted
        .iter()
        .copied()
        .find(|seat| seats[seat].start_failed.is_some() || seats[seat].end.is_some());
    let stage = Some(StartStage::Released);
    if let Some(seat) = broken {
        let f = &seats[&seat];
        let code = if let Some(code) = f.start_failed {
            code
        } else {
            match &f.end {
                Some(End::Quit) => ErrorCode::Interrupted,
                Some(End::Left | End::Lapsed) => ErrorCode::Disconnected,
                _ => ErrorCode::Failed,
            }
        };
        return Verdict::Done {
            outcome: void(code, Some(seat), stage),
            results: seat_results(attempt, facts),
        };
    }
    if facts.start_timeout
        && let Some(&seat) = unstarted.first()
    {
        let code = if facts.down_at_timeout.contains(&seat) {
            ErrorCode::Disconnected
        } else {
            ErrorCode::Timeout
        };
        return Verdict::Done {
            outcome: void(code, Some(seat), stage),
            results: seat_results(attempt, facts),
        };
    }
    // 2.
    if !unstarted.is_empty() {
        return Verdict::Wait;
    }
    // 3.
    if let Some(host) = facts.host_alone {
        return Verdict::Done {
            outcome: void(ErrorCode::Disconnected, Some(host), None),
            results: seat_results(attempt, facts),
        };
    }
    // 4.
    let open: Vec<Seat> = seats.iter().filter(|(_, f)| f.end.is_none()).map(|(s, _)| *s).collect();
    if !open.is_empty() && !facts.result_timeout {
        return Verdict::Wait;
    }
    // 5.
    let forfeit_of = |f: &SeatFacts| matches!(f.end, Some(End::Quit | End::Left | End::Lapsed));
    if !seats.is_empty() && seats.values().all(forfeit_of) {
        let quit = seats.values().any(|f| f.end == Some(End::Quit));
        let code = if quit { ErrorCode::Interrupted } else { ErrorCode::Disconnected };
        return Verdict::Done {
            outcome: void(code, None, None),
            results: seat_results(attempt, facts),
        };
    }
    // 6. After the result timeout a seat without an end counts by its judge sequence, when that
    // is complete.
    let standing: Vec<Seat> =
        seats.iter().filter(|(_, f)| !forfeit_of(f)).map(|(s, _)| *s).collect();
    let ex_of = |seat: Seat| -> Option<u32> {
        let f = &seats[&seat];
        match &f.end {
            Some(End::Result(result)) => Some(result.0.ex),
            None if f.track_complete() => Some(f.track.ex_score()),
            _ => None,
        }
    };
    // 7.
    if standing.len() >= 2
        && let Some(&seat) = standing.iter().find(|s| ex_of(**s).is_none())
    {
        return Verdict::Done {
            outcome: void(ErrorCode::ResultMissing, Some(seat), None),
            results: seat_results(attempt, facts),
        };
    }
    // 8.
    let forfeits: Vec<Seat> =
        seats.iter().filter(|(_, f)| forfeit_of(f)).map(|(s, _)| *s).collect();
    let exes: Vec<(Seat, u32)> = standing
        .iter()
        .map(|s| (*s, ex_of(*s).unwrap_or_else(|| seats[s].track.ex_score())))
        .collect();
    let best = exes.iter().map(|(_, ex)| *ex).max().unwrap_or(0);
    let top: Vec<Seat> = exes.iter().filter(|(_, ex)| *ex == best).map(|(s, _)| *s).collect();
    let winner = if top.len() == 1 { Some(top[0]) } else { None };
    let mut results = Vec::new();
    for seat in &attempt.players {
        let Some(f) = seats.get(seat) else { continue };
        let forfeited = forfeit_of(f);
        let ex = if forfeited {
            f.track.ex_score()
        } else {
            exes.iter().find(|(s, _)| s == seat).map_or(0, |(_, ex)| *ex)
        };
        results.push((*seat, seat_result(facts, f, ex, forfeited)));
    }
    Verdict::Done { outcome: Outcome::Decided { winner, forfeits }, results }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use bmz_arena_proto::ChartInfo;

    use super::*;
    use crate::session::release::Pings;

    fn play(seat: Seat) -> CheckedPlay {
        CheckedPlay {
            play_id: PlayId(u64::from(seat)),
            total_notes: 10,
            end_time_us: 1_000_000,
            rule_mode: "beatoraja".into(),
            ln_policy: "auto".into(),
            lane_hash: None,
            branch_hash: String::new(),
            extras: PlayExtras::default(),
            played_ln: Default::default(),
        }
    }

    fn attempt() -> Attempt {
        Attempt {
            id: bmz_arena_proto::AttemptId(1),
            chart: ChartInfo::default(),
            rules_revision: 1,
            players: vec![1, 2],
            participants: Vec::new(),
            planned: BTreeMap::new(),
            seed: 1,
            bms_random_seed: 1,
            pings: Pings::default(),
        }
    }

    fn started(seat: Seat) -> SeatFacts {
        let mut f = SeatFacts::new(play(seat));
        f.started = true;
        f
    }

    fn result(seat: Seat, ex: u32) -> End {
        let result = PlayResult {
            play_id: PlayId(u64::from(seat)),
            ex,
            max_combo: 5,
            bp: 0,
            counts: [0; 6],
            clear: 5,
            gauge: 80.0,
            score_rate: 50.0,
        };
        End::Result(CheckedResult(result))
    }

    fn facts(seats: Vec<(Seat, SeatFacts)>) -> Facts {
        Facts { seats: seats.into_iter().collect(), ..Facts::default() }
    }

    fn outcome(facts: &Facts) -> Option<Outcome> {
        match decide(&attempt(), facts) {
            Verdict::Done { outcome, .. } => Some(outcome),
            Verdict::Wait => None,
        }
    }

    fn fit(ex: u32, max_combo: u32, clear: u8, play_id: u64) -> bool {
        let result = PlayResult {
            play_id: PlayId(play_id),
            ex,
            max_combo,
            bp: 0,
            counts: [0; 6],
            clear,
            gauge: 80.0,
            score_rate: 50.0,
        };
        result_fits(&result, PlayId(7), 200)
    }

    /// The edges of what a result of a play of 200 notes may hold (Review 4, point 6).
    #[test]
    fn result_fits_at_the_edges() {
        assert!(fit(400, 200, 10, 7));
        assert!(!fit(401, 200, 10, 7), "EX over twice the notes");
        assert!(!fit(400, 201, 10, 7), "a combo over the notes");
        assert!(!fit(400, 200, 11, 7), "a lamp over 10");
        assert!(!fit(400, 200, 10, 8), "another play");
        assert!(fit(0, 0, 0, 7));
    }

    fn void_reason(outcome: Option<Outcome>) -> AbortReason {
        match outcome {
            Some(Outcome::Void { reason }) => reason,
            other => panic!("expected a void attempt, got {other:?}"),
        }
    }

    /// Row 1: a seat that did not start has failed.
    #[test]
    fn row1_a_start_failure_is_void_with_its_code() {
        let mut one = SeatFacts::new(play(1));
        one.start_failed = Some(ErrorCode::LoadFailed);
        let f = facts(vec![(1, one), (2, started(2))]);
        let reason = void_reason(outcome(&f));
        assert_eq!(
            reason,
            AbortReason {
                code: ErrorCode::LoadFailed,
                seat: Some(1),
                stage: Some(StartStage::Released)
            }
        );
    }

    #[test]
    fn row1_the_lowest_seat_names_the_reason() {
        let mut one = SeatFacts::new(play(1));
        one.end = Some(End::Quit);
        let mut two = SeatFacts::new(play(2));
        two.start_failed = Some(ErrorCode::Failed);
        let f = facts(vec![(1, one), (2, two)]);
        let reason = void_reason(outcome(&f));
        assert_eq!((reason.code, reason.seat), (ErrorCode::Interrupted, Some(1)));
    }

    #[test]
    fn row1_a_lapsed_seat_that_never_started_is_disconnected() {
        let mut two = SeatFacts::new(play(2));
        two.end = Some(End::Lapsed);
        let f = facts(vec![(1, started(1)), (2, two)]);
        assert_eq!(void_reason(outcome(&f)).code, ErrorCode::Disconnected);
    }

    #[test]
    fn row1_the_start_timeout_names_the_first_unstarted_seat() {
        let mut f = facts(vec![(1, started(1)), (2, SeatFacts::new(play(2)))]);
        f.start_timeout = true;
        let reason = void_reason(outcome(&f));
        assert_eq!((reason.code, reason.seat), (ErrorCode::Timeout, Some(2)));
        f.down_at_timeout.insert(2);
        assert_eq!(void_reason(outcome(&f)).code, ErrorCode::Disconnected);
    }

    /// Row 2.
    #[test]
    fn row2_an_unstarted_seat_waits() {
        let f = facts(vec![(1, started(1)), (2, SeatFacts::new(play(2)))]);
        assert_eq!(outcome(&f), None);
    }

    /// Row 3.
    #[test]
    fn row3_a_host_that_came_back_alone_is_void() {
        let mut one = started(1);
        one.end = Some(End::Lapsed);
        let mut f = facts(vec![(1, one), (2, started(2))]);
        f.host_alone = Some(1);
        let reason = void_reason(outcome(&f));
        assert_eq!((reason.code, reason.seat), (ErrorCode::Disconnected, Some(1)));
    }

    /// Row 4: an open seat is waited for until the result timeout.
    #[test]
    fn row4_an_open_seat_waits_until_the_result_timeout() {
        let mut one = started(1);
        one.end = Some(result(1, 8));
        let f = facts(vec![(1, one), (2, started(2))]);
        assert_eq!(outcome(&f), None);
    }

    /// Row 5: everyone forfeited.
    #[test]
    fn row5_everyone_forfeited_is_void_and_a_quit_is_interrupted() {
        let mut one = started(1);
        one.end = Some(End::Quit);
        let mut two = started(2);
        two.end = Some(End::Quit);
        assert_eq!(
            void_reason(outcome(&facts(vec![(1, one.clone()), (2, two)]))),
            AbortReason { code: ErrorCode::Interrupted, seat: None, stage: None }
        );
        let mut two = started(2);
        two.end = Some(End::Left);
        assert_eq!(
            void_reason(outcome(&facts(vec![(1, one), (2, two)]))).code,
            ErrorCode::Interrupted
        );
        let mut one = started(1);
        one.end = Some(End::Lapsed);
        let mut two = started(2);
        two.end = Some(End::Left);
        assert_eq!(
            void_reason(outcome(&facts(vec![(1, one), (2, two)]))).code,
            ErrorCode::Disconnected
        );
    }

    /// Row 6: after the result timeout a complete judge sequence counts as the result.
    #[test]
    fn row6_a_complete_track_stands_in_for_a_missing_result() {
        let mut one = started(1);
        one.end = Some(result(1, 12));
        let mut two = started(2);
        for _ in 0..10 {
            two.track.push_code(0);
        }
        let mut f = facts(vec![(1, one), (2, two)]);
        f.result_timeout = true;
        match outcome(&f) {
            Some(Outcome::Decided { winner, forfeits }) => {
                // The track has EX 20, more than the 12 reported by seat 1.
                assert_eq!((winner, forfeits), (Some(2), vec![]));
            }
            other => panic!("{other:?}"),
        }
    }

    /// Row 7: two seats that did not forfeit and one has nothing to count.
    #[test]
    fn row7_a_missing_result_without_a_track_is_void() {
        let mut one = started(1);
        one.end = Some(result(1, 12));
        let mut f = facts(vec![(1, one), (2, started(2))]);
        f.result_timeout = true;
        let reason = void_reason(outcome(&f));
        assert_eq!((reason.code, reason.seat), (ErrorCode::ResultMissing, Some(2)));
    }

    #[test]
    fn row7_a_track_with_a_gap_is_not_counted() {
        let mut one = started(1);
        one.end = Some(result(1, 12));
        let mut two = started(2);
        for _ in 0..10 {
            two.track.push_code(0);
        }
        two.gap = true;
        let mut f = facts(vec![(1, one), (2, two)]);
        f.result_timeout = true;
        assert_eq!(void_reason(outcome(&f)).code, ErrorCode::ResultMissing);
    }

    /// Row 8: the higher EX wins, equal is a draw, forfeits are listed.
    #[test]
    fn row8_the_higher_ex_wins_and_equal_is_a_draw() {
        let mut one = started(1);
        one.end = Some(result(1, 12));
        let mut two = started(2);
        two.end = Some(result(2, 8));
        let f = facts(vec![(1, one.clone()), (2, two)]);
        assert_eq!(outcome(&f), Some(Outcome::Decided { winner: Some(1), forfeits: vec![] }));
        let mut two = started(2);
        two.end = Some(result(2, 12));
        let f = facts(vec![(1, one), (2, two)]);
        assert_eq!(outcome(&f), Some(Outcome::Decided { winner: None, forfeits: vec![] }));
    }

    #[test]
    fn row8_the_seat_left_standing_wins_without_a_result() {
        let mut one = started(1);
        one.end = Some(End::Lapsed);
        let mut f = facts(vec![(1, one), (2, started(2))]);
        f.result_timeout = true;
        assert_eq!(outcome(&f), Some(Outcome::Decided { winner: Some(2), forfeits: vec![1] }));
    }

    /// The facts of a seat are fixed once it ended, so the order in which the seats' facts were
    /// added does not matter: every order of two ends gives the same verdict.
    #[test]
    fn the_verdict_does_not_depend_on_the_order_of_the_facts() {
        let ends: Vec<Option<End>> =
            vec![None, Some(End::Quit), Some(End::Left), Some(End::Lapsed), Some(result(1, 12))];
        for a in &ends {
            for b in &ends {
                for timeout in [false, true] {
                    let build = |first: bool| {
                        let mut one = started(1);
                        let mut two = started(2);
                        let mut f = Facts::default();
                        let mut add = |seat: Seat, f: &mut Facts| {
                            if seat == 1 {
                                one.end = a.clone().map(|e| match e {
                                    End::Result(_) => result(1, 12),
                                    other => other,
                                });
                                f.seats.insert(1, one.clone());
                            } else {
                                two.end = b.clone().map(|e| match e {
                                    End::Result(_) => result(2, 12),
                                    other => other,
                                });
                                f.seats.insert(2, two.clone());
                            }
                        };
                        if first {
                            add(1, &mut f);
                            add(2, &mut f);
                        } else {
                            add(2, &mut f);
                            add(1, &mut f);
                        }
                        f.result_timeout = timeout;
                        f
                    };
                    let forward = decide(&attempt(), &build(true));
                    let backward = decide(&attempt(), &build(false));
                    assert_eq!(forward, backward, "ends {a:?} / {b:?}, timeout {timeout}");
                }
            }
        }
    }

    /// A value that cannot belong to the play is not a result.
    #[test]
    fn a_result_above_the_maximum_is_not_checked() {
        let p = play(1);
        let mut r = PlayResult {
            play_id: p.play_id,
            ex: 21,
            max_combo: 5,
            bp: 0,
            counts: [0; 6],
            clear: 5,
            gauge: 1.0,
            score_rate: 1.0,
        };
        assert!(CheckedResult::check(r.clone(), &p).is_none(), "ex above 2 * total");
        r.ex = 20;
        assert!(CheckedResult::check(r.clone(), &p).is_some());
        r.max_combo = 11;
        assert!(CheckedResult::check(r.clone(), &p).is_none(), "combo above total");
        r.max_combo = 10;
        r.clear = 11;
        assert!(CheckedResult::check(r.clone(), &p).is_none(), "clear above 10");
        r.clear = 10;
        r.play_id = PlayId(99);
        assert!(CheckedResult::check(r, &p).is_none(), "another play");
    }
}
