//! `Match`: how the host's attempt proceeds and is settled. Every stage keeps only the data and
//! the deadline it needs; leaving the stage drops both. The host's own seat goes through the same
//! transitions as any other seat.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bmz_arena_proto::{
    AbortReason, AttemptBody, AttemptId, ChartInfo, ErrorCode, JudgeEvent, KeyConversion,
    MembershipId, Outcome, Participant, PickMode, PlayEndReason, PlayId, PlayOptions, PlayResult,
    PlayStart, Recipient, RoomRules, RoomSettings, RoundRecord, RuleOptions, Scene, Score, Seat,
    SeatLink, SeatResult, SessionId, SettledRecord, Standing, StartStage,
};

use super::decide::{
    CheckedPlay, CheckedResult, End, Facts, SeatFacts, Verdict, decide, seat_results,
};
use super::plus;
use super::release::{Pings, RoundPlan, Shown, Turn, release_plan, rotation, rounds_reached};
use super::seats::{Presence, SeatMap, SeatSet, Seats, eligible_seats};
use crate::api::{IdSource, Timeouts};
use crate::clean::{JUDGES_PER_MESSAGE, clean_chart, clean_play_start, same_sha};

/// Rounds kept in the history of a room without a round limit.
const MAX_HISTORY: usize = 100;
/// Most batches that may be missing between two received `Judges`.
const MAX_BATCH_JUMP: u32 = 1024;
/// A deadline that is never reached.
const NEVER: Duration = Duration::from_secs(10 * 365 * 86_400);

pub(crate) struct Proposal {
    pub attempt_id: AttemptId,
    pub chart: ChartInfo,
    pub picker: Seat,
    pub rules_revision: u32,
    /// Seats that said they own the chart (filled when the answers are in).
    pub invited: SeatSet,
    /// Ready seats and what they plan to play with.
    pub ready: SeatMap<PlayOptions>,
}

pub(crate) struct Attempt {
    pub id: AttemptId,
    pub chart: ChartInfo,
    pub rules_revision: u32,
    pub players: Vec<Seat>,
    /// The entries of the players when the start procedure began (`Preparing` was decided).
    /// Fixed for the attempt, whoever takes a seat later.
    pub participants: Vec<Participant>,
    pub planned: SeatMap<PlayOptions>,
    pub seed: u64,
    pub bms_random_seed: u64,
    pub pings: Pings,
}

#[allow(clippy::large_enum_variant)]
pub(crate) enum Match {
    Idle,
    Proposed {
        proposal: Proposal,
        have: SeatMap<Option<bool>>,
        deadline: Instant,
    },
    Confirming {
        proposal: Proposal,
    },
    Preparing {
        attempt: Attempt,
        prepared: SeatSet,
        deadline: Instant,
    },
    Loading {
        attempt: Attempt,
        plays: SeatMap<CheckedPlay>,
        held: SeatSet,
        deadline: Instant,
    },
    Released {
        attempt: Attempt,
        /// Releases not sent yet.
        plan: BTreeMap<Seat, Instant>,
        facts: Facts,
        /// When the release was decided.
        at: Instant,
        deadline: Instant,
    },
    Playing {
        attempt: Attempt,
        facts: Facts,
        /// When the release was decided.
        at: Instant,
        deadline: Instant,
    },
    /// No `Attempt` is kept (only what the room shows).
    Aborting {
        attempt_id: AttemptId,
        chart: ChartInfo,
        reason: AbortReason,
        waiting: SeatSet,
        deadline: Instant,
        /// The players of the attempt and their entries as they were when its start procedure
        /// began (fixed during the attempt, also while it aborts).
        participants: Vec<Participant>,
    },
    Finished {
        attempt_id: AttemptId,
        chart: ChartInfo,
        /// The players still in the room (a seat that left or was taken over is removed).
        players: Vec<Seat>,
        /// The players of the attempt as they were at its start; never reduced.
        participants: Vec<Participant>,
        outcome: Outcome,
        results: Vec<(Seat, SeatResult)>,
        /// Connected players that left the select screen during the round and have not come back.
        away: SeatSet,
    },
}

/// Round state that is not part of any stage.
pub(crate) struct Agg {
    pub session_id: SessionId,
    pub settings: RoomSettings,
    pub rules: RoomRules,
    pub round: u32,
    pub picker: Seat,
    /// The seat whose proposal the attempt the room has now is: set when a proposal is accepted
    /// and not changed after that, also when that seat is left or taken by another device
    /// (`picker` goes to the host then; this does not). After a decided round the rotation goes on
    /// from this seat, once (Review 8). It is read only while the `Match` has an attempt, and every
    /// attempt begins with an accepted proposal, so it is never cleared.
    pub attempt_picker: Seat,
    pub scores: Vec<Score>,
    pub draws: u32,
    pub history: Vec<RoundRecord>,
    /// The latest attempt that settled, decided or void (`RoomState.last_settled`).
    pub last_settled: Option<SettledRecord>,
    pub notice: Option<AbortReason>,
    pub next_attempt: u64,
    pub pending_rules: Option<(RuleOptions, bool)>,
    pub host: Seat,
    /// Seats whose device left (or was replaced by another one) since the attempt began. The
    /// device that sits there now has no part in the attempt: the room shows no mark or result of
    /// it for the seat. Cleared when the attempt is over and the selection begins again.
    pub taken_over: SeatSet,
    /// Whose pick the room takes back when the host, having fixed the pick to itself, switches
    /// away from `Host` again before the next proposal: the picker of an idle room or of a void
    /// round at the time of `Host`, or, when `Host` was chosen on the result of a decided round,
    /// the one the alternation would have gone on to (noted as the room moves on). Cleared when
    /// an attempt settles or is proposed.
    ///
    /// It belongs to one player of one match: it is kept with the entry of the device, and goes
    /// when that device leaves the seat (`forget_seat`; a mere `Down` keeps it) or a new match
    /// begins (`restart_match`). A relay that sends no entries gives 0 for every device, so there
    /// only the `Left` notice (or the seat being gone on the host's return) tells them apart.
    pub retry_picker: Option<(Seat, MembershipId)>,
    /// The pick mode in force when the last round was decided. If it is another one than `Host`
    /// and `Host` is in force as the room moves on, `Host` was chosen on the result.
    pub decided_pick: Option<PickMode>,
}

impl Agg {
    /// Drops the notice that the device in `seat` lacks the chart, once that device left the
    /// seat: the next one there may have it. A `Down` keeps the notice.
    pub(crate) fn forget_missing_chart(&mut self, seat: Seat) {
        if self.notice.is_some_and(|notice| {
            notice.code == ErrorCode::ChartNotFound && notice.seat == Some(seat)
        }) {
            self.notice = None;
        }
    }
}

/// What a transition asks the session to do.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Act {
    Attempt { to: Recipient, id: AttemptId, body: AttemptBody },
    Ping { to: Seat, id: u32 },
    Query { id: AttemptId, chart: ChartInfo },
    Settle { id: AttemptId, record: RoundRecord },
}

pub(crate) struct Cx<'a> {
    pub now: Instant,
    pub t: &'a Timeouts,
    pub seats: &'a mut Seats,
    pub agg: &'a mut Agg,
    pub ids: &'a mut IdSource,
    pub acts: Vec<Act>,
}

pub(crate) enum Req {
    Propose {
        session_id: SessionId,
        round: u32,
        chart: ChartInfo,
        options: PlayOptions,
        ready: bool,
    },
    Cancel {
        attempt_id: AttemptId,
    },
    Ready {
        attempt_id: AttemptId,
        ready: bool,
        options: Option<PlayOptions>,
    },
    SetRules {
        options: RuleOptions,
        same_layout: bool,
    },
    SetSettings {
        settings: RoomSettings,
    },
    NextRound,
}

pub(crate) enum Ev {
    Have { from: Seat, available: bool, reason: Option<ErrorCode> },
    Prepared { from: Seat },
    StartFailed { from: Seat, error: ErrorCode },
    StartReady { from: Seat, play_id: PlayId },
    Started { from: Seat, play_id: PlayId },
    PlayStart { from: Seat, start: Box<PlayStart> },
    PlayEnd { from: Seat, play_id: PlayId, reason: PlayEndReason },
    Judges { from: Seat, play_id: PlayId, batch: u32, events: Vec<JudgeEvent> },
    Result { from: Seat, result: PlayResult },
    Aborted { from: Seat },
    Pong { from: Seat, id: u32 },
    Status { from: Seat },
    Down { seat: Seat },
    Up,
    Left { seat: Seat },
    LinkDown,
}

/// What the host's `Match` is told when its own link is back. All of it is added as facts first
/// and the decision is made once, after the last of them (design 4.1).
pub(crate) struct HostReturn {
    /// The host's own absence was `play_resume` or longer.
    pub lapsed: bool,
    /// No other player was connected when the host came back.
    pub alone: bool,
    /// Seats that left while the host was away, and seats whose device was replaced (the old
    /// seat). Ascending.
    pub left: Vec<Seat>,
    /// Seats that were away for `PLAY_RESUME_MS` or longer and were back before the host (known
    /// from the relay's `lapsed_conn`).
    pub outage_lapsed: SeatSet,
    /// The reports of the host's own `LocalPlay` for the current attempt, in the order
    /// `start_failed`, `LocalPlay::report()`, `aborted`.
    pub own: Vec<AttemptBody>,
}

fn reason(code: ErrorCode, seat: Option<Seat>, stage: Option<StartStage>) -> AbortReason {
    AbortReason { code, seat, stage }
}

impl Cx<'_> {
    fn send(&mut self, to: Recipient, id: AttemptId, body: AttemptBody) {
        self.acts.push(Act::Attempt { to, id, body });
    }

    fn entry_startable(&self, seat: Seat) -> bool {
        self.seats.get(&seat).is_some_and(|e| e.startable())
    }

    fn seat_error(&self, seat: Seat) -> ErrorCode {
        self.seats.get(&seat).map_or(ErrorCode::Busy, |e| e.status_error())
    }

    fn is_down(&self, seat: Seat) -> bool {
        self.seats.get(&seat).is_none_or(|e| !e.is_up())
    }

    fn go_idle(&mut self, notice: Option<AbortReason>) -> Match {
        if let Some(notice) = notice {
            self.agg.notice = Some(notice);
        }
        // The reason of an abort is noted here again, also when its seat has been left since.
        for seat in std::mem::take(&mut self.agg.taken_over) {
            self.agg.forget_missing_chart(seat);
        }
        if let Some((options, same)) = self.agg.pending_rules.take() {
            self.apply_rules(options, same);
        }
        Match::Idle
    }

    fn withdraw(&mut self, code: ErrorCode, seat: Option<Seat>) -> Match {
        self.go_idle(Some(reason(code, seat, None)))
    }

    /// Puts rules in force now. A reservation made earlier is dropped: the rules given last are
    /// the ones that stay.
    fn apply_rules(&mut self, options: RuleOptions, same: bool) {
        self.agg.pending_rules = None;
        self.agg.rules.options = options;
        self.agg.rules.require_same_layout = same;
        self.agg.rules.rules_revision = self.agg.rules.rules_revision.saturating_add(1);
    }

    /// Everyone is told to drop the attempt.
    fn abort(&mut self, attempt: &Attempt, why: AbortReason) -> Match {
        self.abort_of(
            attempt.id,
            attempt.chart.clone(),
            &attempt.players,
            &attempt.participants,
            why,
        )
    }

    fn abort_of(
        &mut self,
        attempt_id: AttemptId,
        chart: ChartInfo,
        players: &[Seat],
        participants: &[Participant],
        why: AbortReason,
    ) -> Match {
        self.agg.notice = Some(why);
        self.send(Recipient::All, attempt_id, AttemptBody::Abort { reason: why });
        Match::Aborting {
            attempt_id,
            chart,
            reason: why,
            waiting: players.iter().copied().collect(),
            deadline: plus(self.now, self.t.abort_confirm),
            participants: participants.to_vec(),
        }
    }

    fn send_pings(&mut self, attempt: &mut Attempt) {
        let targets: Vec<Seat> =
            attempt.players.iter().copied().filter(|s| *s != self.agg.host).collect();
        if let Some(id) =
            attempt.pings.due(self.now, &targets, self.t.ping_interval, self.t.ping_count)
        {
            for to in targets {
                self.acts.push(Act::Ping { to, id });
            }
        }
    }

    /// What decides whose turn it is, from the host's own state (`Turn`).
    fn turn(&self, m: &Match) -> Turn {
        let shown = match m {
            Match::Finished { outcome: Outcome::Decided { .. }, .. } => Shown::Decided,
            Match::Finished { outcome: Outcome::Void { .. }, .. } => Shown::Void,
            _ => Shown::Open,
        };
        Turn {
            shown,
            settings: self.agg.settings,
            round: self.agg.round,
            picker: self.agg.picker,
            attempt_picker: m.attempt_id().map(|_| self.agg.attempt_picker),
            host: self.agg.host,
            seats: rotation(self.seats.iter().map(|(seat, e)| (*seat, e.link()))),
        }
    }

    pub fn next_round_plan(&self, m: &Match) -> RoundPlan {
        self.turn(m).plan()
    }

    /// The rules as they are once the room is idle again: a reservation made while the round was
    /// played or shown is in force by then.
    fn rules_when_idle(&self) -> RoomRules {
        let mut rules = self.agg.rules.clone();
        if let Some((options, same)) = &self.agg.pending_rules {
            rules.options = options.clone();
            rules.require_same_layout = *same;
        }
        rules
    }

    /// The picker after the host set the pick mode while the room is `Idle` or `Finished`
    /// (Review 6, points 2, R1 and N2; Review 7).
    ///
    /// A void round keeps its number and its picker (the same player picks again). When the host
    /// fixes the pick to itself (`Host`) in `Idle` or after a void round, the host picks from the
    /// next proposal on, without a round being consumed; the picker the room had is kept, and
    /// given back when the host switches to another mode before the next proposal. Other modes do
    /// not move the picker. On the result of a decided round the mode alone decides who picks
    /// next; `advance` notes whose turn `Host` took. A change of `rounds` that the match has
    /// already reached ends it: in `Idle` a new match begins, after a void round the plan of the
    /// next proposal does (`next_round_plan`).
    fn set_picker_for(&mut self, m: &Match, pick: PickMode) {
        let idle = matches!(m, Match::Idle);
        let void_round = matches!(m, Match::Finished { outcome: Outcome::Void { .. }, .. });
        if idle || void_round {
            if pick == PickMode::Host {
                if self.agg.retry_picker.is_none() {
                    self.note_retry_picker(self.agg.picker);
                }
                self.agg.picker = self.agg.host;
            } else if let Some((seat, membership)) = self.agg.retry_picker.take() {
                let same = self.seats.get(&seat).is_some_and(|e| e.membership == membership);
                self.agg.picker = if same { seat } else { self.agg.host };
            }
        }
        if idle && rounds_reached(self.agg.settings.rounds, self.agg.round, false) {
            self.restart_match();
            self.agg.round = 1;
            self.agg.picker = self.agg.host;
        }
    }

    /// Keeps `seat`, with the entry of the device in it, as the one to give the pick back to.
    fn note_retry_picker(&mut self, seat: Seat) {
        if seat != self.agg.host {
            self.agg.retry_picker = self.seats.get(&seat).map(|e| (seat, e.membership));
        }
    }

    /// Without a round limit only the latest `MAX_HISTORY` rounds are kept (all of the excess
    /// goes at once: the history of a match that had a limit can be far longer).
    fn trim_history(&mut self) {
        if self.agg.settings.rounds == 0 {
            let excess = self.agg.history.len().saturating_sub(MAX_HISTORY);
            self.agg.history.drain(..excess);
        }
    }

    /// A new match: new `session_id`, no wins, draws or history, and nothing kept for a retry.
    fn restart_match(&mut self) {
        self.agg.session_id = SessionId::from_u64((self.ids)());
        for score in &mut self.agg.scores {
            score.wins = 0;
        }
        self.agg.draws = 0;
        self.agg.history.clear();
        self.agg.retry_picker = None;
        self.agg.decided_pick = None;
    }

    /// Goes on to the next selection.
    fn advance(&mut self, m: &Match) -> Match {
        let turn = self.turn(m);
        let plan = turn.plan();
        if plan.new_match {
            self.restart_match();
        }
        // `Host` was chosen on the result of a decided round: the pick it takes from the next
        // player is noted, to be given back if the host switches away before the next proposal.
        // The next player is the one the rotation goes on to from the seat that picked the round.
        let decided_pick = self.agg.decided_pick.take();
        if self.agg.settings.pick == PickMode::Host
            && decided_pick.is_some_and(|pick| pick != PickMode::Host)
        {
            self.note_retry_picker(turn.next_in_rotation());
        }
        self.agg.round = plan.round;
        self.agg.picker = plan.picker;
        if !self.seats.contains_key(&self.agg.picker) {
            self.agg.picker = self.agg.host;
        }
        for entry in self.seats.values_mut() {
            entry.left_select = false;
        }
        self.go_idle(None)
    }

    fn away_of(&self, players: &[Seat]) -> SeatSet {
        players
            .iter()
            .copied()
            .filter(|seat| {
                self.seats.get(seat).is_some_and(|e| {
                    e.is_up() && !(e.status.scene == Scene::Select && e.left_select)
                })
            })
            .collect()
    }

    /// Settles the attempt: scores, history, the notice, and the note to every seat.
    fn finish(
        &mut self,
        attempt: &Attempt,
        outcome: Outcome,
        results: Vec<(Seat, SeatResult)>,
        void_abort_to: Vec<Seat>,
    ) -> Match {
        self.agg.retry_picker = None;
        self.agg.decided_pick =
            matches!(outcome, Outcome::Decided { .. }).then_some(self.agg.settings.pick);
        if let Outcome::Void { reason } = &outcome {
            self.agg.notice = Some(*reason);
            for seat in void_abort_to {
                self.send(
                    Recipient::Seat(seat),
                    attempt.id,
                    AttemptBody::Abort { reason: *reason },
                );
            }
        }
        if let Outcome::Decided { winner, .. } = &outcome {
            match winner {
                // The win is the record's (the history keeps it), but the tally belongs to whoever
                // sits there: a seat that was left or taken over since the proposal is not
                // credited, whoever sits there now did not play the round (Review 4, point 2).
                Some(seat) => {
                    if !self.agg.taken_over.contains(seat)
                        && self.seats.contains_key(seat)
                        && let Some(score) = self.agg.scores.iter_mut().find(|s| s.seat == *seat)
                    {
                        score.wins = score.wins.saturating_add(1);
                    }
                }
                None => self.agg.draws = self.agg.draws.saturating_add(1),
            }
        }
        let standing = Standing { round: self.agg.round, scores: self.agg.scores.clone() };
        self.agg.last_settled = Some(SettledRecord {
            attempt_id: attempt.id,
            outcome: outcome.clone(),
            results: results.clone(),
            participants: attempt.participants.clone(),
            standing: Some(standing.clone()),
        });
        let record = RoundRecord {
            attempt_id: attempt.id,
            round: self.agg.round,
            chart: attempt.chart.clone(),
            outcome: outcome.clone(),
            results: results.clone(),
            participants: attempt.participants.clone(),
            scores: Some(standing.scores),
        };
        if matches!(outcome, Outcome::Decided { .. }) {
            self.agg.history.push(record.clone());
            self.trim_history();
        }
        self.acts.push(Act::Settle { id: attempt.id, record });
        // A seat another device took over is no longer a player of the round (its forfeit is in
        // the record).
        let players: Vec<Seat> = attempt
            .players
            .iter()
            .copied()
            .filter(|seat| !self.agg.taken_over.contains(seat))
            .collect();
        let away = self.away_of(&players);
        let m = Match::Finished {
            attempt_id: attempt.id,
            chart: attempt.chart.clone(),
            players,
            participants: attempt.participants.clone(),
            outcome,
            results,
            away,
        };
        self.maybe_auto_next(m)
    }

    fn maybe_auto_next(&mut self, m: Match) -> Match {
        match &m {
            Match::Finished { away, .. } if away.is_empty() => self.advance(&m),
            _ => m,
        }
    }
}

fn first_missing(players: &[Seat], have: &SeatSet) -> Option<Seat> {
    players.iter().copied().find(|s| !have.contains(s))
}

impl Match {
    pub fn attempt_id(&self) -> Option<AttemptId> {
        match self {
            Match::Idle => None,
            Match::Proposed { proposal, .. } | Match::Confirming { proposal } => {
                Some(proposal.attempt_id)
            }
            Match::Preparing { attempt, .. }
            | Match::Loading { attempt, .. }
            | Match::Released { attempt, .. }
            | Match::Playing { attempt, .. } => Some(attempt.id),
            Match::Aborting { attempt_id, .. } | Match::Finished { attempt_id, .. } => {
                Some(*attempt_id)
            }
        }
    }

    pub fn chart(&self) -> Option<&ChartInfo> {
        match self {
            Match::Idle => None,
            Match::Proposed { proposal, .. } | Match::Confirming { proposal } => {
                Some(&proposal.chart)
            }
            Match::Preparing { attempt, .. }
            | Match::Loading { attempt, .. }
            | Match::Released { attempt, .. }
            | Match::Playing { attempt, .. } => Some(&attempt.chart),
            Match::Aborting { chart, .. } | Match::Finished { chart, .. } => Some(chart),
        }
    }

    pub fn attempt(&self) -> Option<&Attempt> {
        match self {
            Match::Preparing { attempt, .. }
            | Match::Loading { attempt, .. }
            | Match::Released { attempt, .. }
            | Match::Playing { attempt, .. } => Some(attempt),
            _ => None,
        }
    }

    pub fn facts(&self) -> Option<&Facts> {
        match self {
            Match::Released { facts, .. } | Match::Playing { facts, .. } => Some(facts),
            _ => None,
        }
    }

    /// The release has been decided and the attempt is not settled yet.
    pub fn released_or_later(&self) -> bool {
        matches!(self, Match::Released { .. } | Match::Playing { .. })
    }

    /// Every deadline that is due without any input. Not evaluated while the host's own link is
    /// down.
    pub fn deadlines(&self, seats: &Seats, t: &Timeouts, host: Seat) -> Vec<Instant> {
        let mut all = Vec::new();
        match self {
            Match::Proposed { deadline, .. } | Match::Aborting { deadline, .. } => {
                all.push(*deadline);
            }
            Match::Preparing { attempt, deadline, .. }
            | Match::Loading { attempt, deadline, .. } => {
                all.push(*deadline);
                all.extend(attempt.pings.next_at);
            }
            Match::Released { plan, facts, deadline, .. } => {
                all.push(*deadline);
                all.extend(plan.values().copied());
                all.extend(lapse_times(seats, facts, t, host));
            }
            Match::Playing { facts, deadline, .. } => {
                all.push(*deadline);
                all.extend(lapse_times(seats, facts, t, host));
            }
            _ => {}
        }
        all
    }

    /// Moves the deadlines that are before `floor` to `floor`.
    pub fn defer(&mut self, floor: Instant) {
        let fix = |d: &mut Instant| {
            if *d < floor {
                *d = floor;
            }
        };
        match self {
            Match::Proposed { deadline, .. }
            | Match::Preparing { deadline, .. }
            | Match::Loading { deadline, .. }
            | Match::Released { deadline, .. }
            | Match::Playing { deadline, .. }
            | Match::Aborting { deadline, .. } => fix(deadline),
            _ => {}
        }
    }

    // -----------------------------------------------------------------------------------------
    // Time
    // -----------------------------------------------------------------------------------------

    pub fn on_time(self, cx: &mut Cx) -> Match {
        let now = cx.now;
        match self {
            Match::Proposed { have, deadline, .. } if now >= deadline => {
                let missing = have.iter().find(|(_, v)| v.is_none()).map(|(s, _)| *s);
                cx.withdraw(ErrorCode::ChartNotFound, missing)
            }
            Match::Preparing { mut attempt, prepared, deadline } => {
                if now >= deadline {
                    let seat = first_missing(&attempt.players, &prepared);
                    let r = reason(ErrorCode::Timeout, seat, Some(StartStage::Preparing));
                    return cx.abort(&attempt, r);
                }
                cx.send_pings(&mut attempt);
                Match::Preparing { attempt, prepared, deadline }
            }
            Match::Loading { mut attempt, plays, held, deadline } => {
                if now >= deadline {
                    let seat = first_missing(&attempt.players, &held);
                    let r = reason(ErrorCode::Timeout, seat, Some(StartStage::Loading));
                    return cx.abort(&attempt, r);
                }
                cx.send_pings(&mut attempt);
                Match::Loading { attempt, plays, held, deadline }
            }
            Match::Released { attempt, mut plan, mut facts, at, mut deadline } => {
                let due: Vec<Seat> =
                    plan.iter().filter(|(_, when)| now >= **when).map(|(s, _)| *s).collect();
                for seat in due {
                    plan.remove(&seat);
                    cx.send(
                        Recipient::Seat(seat),
                        attempt.id,
                        AttemptBody::Release { lead_ms: cx.t.lead_ms },
                    );
                }
                add_lapses(cx, &mut facts);
                if now >= deadline {
                    facts.start_timeout = true;
                    facts.down_at_timeout =
                        facts.seats.keys().copied().filter(|s| cx.is_down(*s)).collect();
                    deadline = plus(now, NEVER);
                }
                Match::Released { attempt, plan, facts, at, deadline }.settle(cx)
            }
            Match::Playing { attempt, mut facts, at, mut deadline } => {
                add_lapses(cx, &mut facts);
                if now >= deadline {
                    facts.result_timeout = true;
                    deadline = plus(now, NEVER);
                }
                Match::Playing { attempt, facts, at, deadline }.settle(cx)
            }
            Match::Aborting { attempt_id, reason: r, waiting, deadline, .. } if now >= deadline => {
                for seat in waiting {
                    if seat == cx.agg.host {
                        continue;
                    }
                    if let Some(entry) = cx.seats.get_mut(&seat) {
                        entry.owes = Some((attempt_id, r));
                    }
                }
                cx.go_idle(Some(r))
            }
            other => other,
        }
    }

    /// Runs `decide` on the facts of a released attempt and settles it when it can.
    fn settle(self, cx: &mut Cx) -> Match {
        match self {
            Match::Released { attempt, plan, facts, at, deadline } => {
                if let Verdict::Done { outcome, results } = decide(&attempt, &facts) {
                    let unstarted: Vec<Seat> =
                        facts.seats.iter().filter(|(_, f)| !f.started).map(|(s, _)| *s).collect();
                    return cx.finish(&attempt, outcome, results, unstarted);
                }
                if !facts.seats.is_empty() && facts.seats.values().all(|f| f.started) {
                    let lead = Duration::from_millis(u64::from(cx.t.lead_ms));
                    let longest = facts
                        .seats
                        .values()
                        .map(|f| u64::try_from(f.play.end_time_us.max(0)).unwrap_or(0))
                        .max()
                        .unwrap_or(0);
                    let deadline = plus(
                        plus(plus(at, lead), Duration::from_micros(longest)),
                        cx.t.result_grace,
                    );
                    return Match::Playing { attempt, facts, at, deadline }.settle(cx);
                }
                Match::Released { attempt, plan, facts, at, deadline }
            }
            Match::Playing { attempt, facts, at, deadline } => {
                if let Verdict::Done { outcome, results } = decide(&attempt, &facts) {
                    return cx.finish(&attempt, outcome, results, Vec::new());
                }
                Match::Playing { attempt, facts, at, deadline }
            }
            other => other,
        }
    }

    // -----------------------------------------------------------------------------------------
    // Requests of seats
    // -----------------------------------------------------------------------------------------

    pub fn request(self, cx: &mut Cx, from: Seat, req: Req) -> (Match, Result<(), ErrorCode>) {
        match req {
            Req::Propose { session_id, round, chart, options, ready } => {
                self.propose(cx, from, (session_id, round), (chart, options, ready))
            }
            Req::Cancel { attempt_id } => self.cancel(cx, from, attempt_id),
            Req::Ready { attempt_id, ready, options } => {
                self.ready(cx, from, attempt_id, ready, options)
            }
            Req::SetRules { options, same_layout } => match self {
                Match::Idle | Match::Finished { .. } => {
                    cx.apply_rules(options, same_layout);
                    (self, Ok(()))
                }
                Match::Proposed { .. } | Match::Confirming { .. } => {
                    cx.apply_rules(options, same_layout);
                    (cx.withdraw(ErrorCode::RulesChanged, None), Ok(()))
                }
                other => {
                    cx.agg.pending_rules = Some((options, same_layout));
                    (other, Ok(()))
                }
            },
            Req::SetSettings { settings } => match self {
                Match::Idle | Match::Finished { .. } => {
                    cx.agg.settings = settings;
                    cx.trim_history();
                    cx.set_picker_for(&self, settings.pick);
                    (self, Ok(()))
                }
                other => (other, Err(ErrorCode::WrongPhase)),
            },
            Req::NextRound => match self {
                Match::Finished { .. } => {
                    let m = cx.advance(&self);
                    (m, Ok(()))
                }
                other => (other, Err(ErrorCode::WrongPhase)),
            },
        }
    }

    fn propose(
        self,
        cx: &mut Cx,
        from: Seat,
        (session_id, round): (SessionId, u32),
        (chart, options, ready): (ChartInfo, PlayOptions, bool),
    ) -> (Match, Result<(), ErrorCode>) {
        if session_id != cx.agg.session_id {
            return (self, Err(ErrorCode::WrongSession));
        }
        // Everything is checked against the room as it will be after the move to the next
        // selection, and nothing is changed until the proposal is accepted: a refusal leaves the
        // finished round's tally as it was (Review 4, point 3).
        let m = self;
        if !matches!(m, Match::Idle | Match::Finished { .. }) {
            return (m, Err(ErrorCode::WrongPhase));
        }
        let finished = matches!(m, Match::Finished { .. });
        let plan = cx.next_round_plan(&m);
        if from != plan.picker {
            return (m, Err(ErrorCode::NotPicker));
        }
        if round != plan.round {
            return (m, Err(ErrorCode::StaleState));
        }
        let Some(entry) = cx.seats.get(&from) else {
            return (m, Err(ErrorCode::NotAllowed));
        };
        if !entry.startable() {
            return (m, Err(entry.status_error()));
        }
        if cx.seats.values().any(|e| e.link() == SeatLink::Unconfirmed) {
            return (m, Err(ErrorCode::PeerUnconfirmed));
        }
        let eligible = eligible_seats(cx.seats);
        if eligible.len() < 2 {
            return (m, Err(ErrorCode::NotEnoughPlayers));
        }
        for seat in &eligible {
            if *seat != from && !cx.entry_startable(*seat) {
                return (m, Err(ErrorCode::PeerBusy));
            }
        }
        let rules = if finished { cx.rules_when_idle() } else { cx.agg.rules.clone() };
        if rules.check(&options).is_err() {
            return (m, Err(ErrorCode::RulesViolation));
        }
        if finished {
            // The proposal is accepted: the room goes on to the next selection, which the new
            // `Proposed` replaces at once.
            let _ = cx.advance(&m);
        }
        cx.agg.retry_picker = None;
        // From here on the attempt is this seat's (after `advance`, which reads the picker of the
        // round that just finished).
        cx.agg.attempt_picker = from;
        cx.agg.next_attempt = cx.agg.next_attempt.max(1);
        let id = AttemptId(cx.agg.next_attempt);
        cx.agg.next_attempt += 1;
        for entry in cx.seats.values_mut() {
            entry.left_select = false;
        }
        let chart = clean_chart(chart);
        let mut proposal = Proposal {
            attempt_id: id,
            chart: chart.clone(),
            picker: from,
            rules_revision: cx.agg.rules.rules_revision,
            invited: SeatSet::new(),
            ready: SeatMap::new(),
        };
        if ready {
            proposal.ready.insert(from, options);
        }
        cx.agg.notice = None;
        cx.agg.taken_over.clear();
        cx.acts.push(Act::Query { id, chart });
        let have = eligible.into_iter().map(|s| (s, None)).collect();
        let deadline = plus(cx.now, cx.t.have);
        (Match::Proposed { proposal, have, deadline }, Ok(()))
    }

    fn cancel(
        self,
        cx: &mut Cx,
        from: Seat,
        attempt_id: AttemptId,
    ) -> (Match, Result<(), ErrorCode>) {
        if self.attempt_id() != Some(attempt_id) {
            return (self, Err(ErrorCode::WrongAttempt));
        }
        match self {
            Match::Proposed { ref proposal, .. } | Match::Confirming { ref proposal } => {
                if proposal.picker != from {
                    return (self, Err(ErrorCode::NotPicker));
                }
                (cx.withdraw(ErrorCode::Cancelled, Some(from)), Ok(()))
            }
            Match::Preparing { attempt, prepared, deadline } => {
                if cx.agg.picker != from {
                    let m = Match::Preparing { attempt, prepared, deadline };
                    return (m, Err(ErrorCode::NotPicker));
                }
                let r = reason(ErrorCode::Cancelled, Some(from), Some(StartStage::Preparing));
                (cx.abort(&attempt, r), Ok(()))
            }
            m @ (Match::Loading { .. } | Match::Released { .. }) => {
                (m, Err(ErrorCode::AlreadyLoading))
            }
            m => (m, Err(ErrorCode::WrongPhase)),
        }
    }

    fn ready(
        self,
        cx: &mut Cx,
        from: Seat,
        attempt_id: AttemptId,
        ready: bool,
        options: Option<PlayOptions>,
    ) -> (Match, Result<(), ErrorCode>) {
        if ready {
            let Match::Confirming { mut proposal } = self else {
                return (self, Err(ErrorCode::WrongPhase));
            };
            if proposal.attempt_id != attempt_id {
                return (Match::Confirming { proposal }, Err(ErrorCode::WrongAttempt));
            }
            let check = (|| {
                let entry = cx.seats.get(&from).ok_or(ErrorCode::NotAllowed)?;
                if !proposal.invited.contains(&from) {
                    return Err(ErrorCode::ChartNotFound);
                }
                if !entry.caps_ok {
                    return Err(ErrorCode::Unsupported);
                }
                if !entry.startable() {
                    return Err(entry.status_error());
                }
                let options = options.as_ref().ok_or(ErrorCode::NotAllowed)?;
                if cx.agg.rules.check(options).is_err() {
                    return Err(ErrorCode::RulesViolation);
                }
                Ok(())
            })();
            if let Err(error) = check {
                return (Match::Confirming { proposal }, Err(error));
            }
            if proposal.ready.contains_key(&from) {
                return (Match::Confirming { proposal }, Ok(()));
            }
            if let Some(options) = options {
                proposal.ready.insert(from, options);
            }
            return (Match::Confirming { proposal }.check_all_ready(cx), Ok(()));
        }
        if self.attempt_id() != Some(attempt_id) {
            return (self, Err(ErrorCode::WrongAttempt));
        }
        match self {
            Match::Confirming { mut proposal } => {
                if proposal.picker == from {
                    return (Match::Confirming { proposal }, Err(ErrorCode::NotAllowed));
                }
                proposal.ready.remove(&from);
                (Match::Confirming { proposal }, Ok(()))
            }
            Match::Preparing { attempt, prepared, deadline } => {
                // A seat that is not a player of the attempt has nothing to take back.
                if cx.agg.picker == from || !attempt.players.contains(&from) {
                    let m = Match::Preparing { attempt, prepared, deadline };
                    return (m, Err(ErrorCode::NotAllowed));
                }
                let r = reason(ErrorCode::Cancelled, Some(from), Some(StartStage::Preparing));
                (cx.abort(&attempt, r), Ok(()))
            }
            m @ (Match::Loading { .. } | Match::Released { .. }) => {
                (m, Err(ErrorCode::AlreadyLoading))
            }
            m => (m, Err(ErrorCode::WrongPhase)),
        }
    }

    /// Everyone eligible is ready: the start procedure begins.
    fn check_all_ready(self, cx: &mut Cx) -> Match {
        let Match::Confirming { proposal } = self else { return self };
        // A seat that came in after the proposal was made is not one of its players.
        let eligible: Vec<Seat> =
            eligible_seats(cx.seats).into_iter().filter(|s| proposal.invited.contains(s)).collect();
        if eligible.len() < 2 || !eligible.iter().all(|s| proposal.ready.contains_key(s)) {
            return Match::Confirming { proposal };
        }
        let seed = (cx.ids)() & ((1u64 << 48) - 1);
        let bms_random_seed = (cx.ids)();
        let participants = eligible
            .iter()
            .map(|seat| Participant {
                seat: *seat,
                membership_id: cx.seats.get(seat).map(|e| e.membership).unwrap_or_default(),
            })
            .collect();
        let mut attempt = Attempt {
            id: proposal.attempt_id,
            chart: proposal.chart,
            rules_revision: proposal.rules_revision,
            players: eligible,
            participants,
            planned: proposal.ready,
            seed,
            bms_random_seed,
            pings: Pings::default(),
        };
        attempt.pings.start(cx.now);
        cx.send(
            Recipient::All,
            attempt.id,
            AttemptBody::Prepare {
                sha256: attempt.chart.sha256.clone(),
                rules_revision: attempt.rules_revision,
                players: attempt.players.clone(),
                seed,
                bms_random_seed,
            },
        );
        cx.send_pings(&mut attempt);
        let deadline = plus(cx.now, cx.t.prepare);
        Match::Preparing { attempt, prepared: SeatSet::new(), deadline }
    }

    // -----------------------------------------------------------------------------------------
    // Events
    // -----------------------------------------------------------------------------------------

    pub fn on(self, cx: &mut Cx, ev: Ev) -> Match {
        match ev {
            Ev::Have { from, available, reason: why } => self.on_have(cx, from, available, why),
            Ev::Prepared { from } => self.on_prepared(cx, from),
            Ev::StartFailed { from, error } => self.on_start_failed(cx, from, error),
            Ev::StartReady { from, play_id } => self.on_start_ready(cx, from, play_id),
            Ev::PlayStart { from, start } => self.on_play_start(cx, from, *start),
            Ev::Aborted { from } => match self {
                Match::Aborting {
                    attempt_id,
                    chart,
                    reason: r,
                    mut waiting,
                    deadline,
                    participants,
                } => {
                    waiting.remove(&from);
                    if waiting.is_empty() {
                        cx.go_idle(Some(r))
                    } else {
                        Match::Aborting {
                            attempt_id,
                            chart,
                            reason: r,
                            waiting,
                            deadline,
                            participants,
                        }
                    }
                }
                other => other,
            },
            Ev::Pong { from, id } => {
                let now = cx.now;
                match self {
                    Match::Preparing { mut attempt, prepared, deadline } => {
                        attempt.pings.pong(now, from, id);
                        Match::Preparing { attempt, prepared, deadline }
                    }
                    Match::Loading { mut attempt, plays, held, deadline } => {
                        attempt.pings.pong(now, from, id);
                        Match::Loading { attempt, plays, held, deadline }
                    }
                    other => other,
                }
            }
            Ev::Status { from } => self.on_status(cx, from),
            Ev::Down { seat } => self.on_gone(cx, seat, false),
            Ev::Left { seat } => self.on_gone(cx, seat, true),
            Ev::Up => self.refresh_away(cx),
            Ev::LinkDown => self.on_link_down(cx),
            Ev::PlayEnd { .. } | Ev::Judges { .. } | Ev::Result { .. } | Ev::Started { .. } => {
                self.on_fact(cx, ev)
            }
        }
    }

    fn refresh_away(self, cx: &mut Cx) -> Match {
        match self {
            Match::Finished {
                attempt_id, chart, players, participants, outcome, results, ..
            } => {
                let away = cx.away_of(&players);
                let m = Match::Finished {
                    attempt_id,
                    chart,
                    players,
                    participants,
                    outcome,
                    results,
                    away,
                };
                cx.maybe_auto_next(m)
            }
            other => other,
        }
    }

    fn on_have(self, cx: &mut Cx, from: Seat, available: bool, why: Option<ErrorCode>) -> Match {
        let Match::Proposed { mut proposal, mut have, deadline } = self else { return self };
        if !have.contains_key(&from) {
            return Match::Proposed { proposal, have, deadline };
        }
        if !available {
            return cx.withdraw(why.unwrap_or(ErrorCode::ChartNotFound), Some(from));
        }
        have.insert(from, Some(true));
        if have.values().all(|v| *v == Some(true)) {
            proposal.invited = have.keys().copied().collect();
            return Match::Confirming { proposal }.check_all_ready(cx);
        }
        Match::Proposed { proposal, have, deadline }
    }

    fn on_prepared(self, cx: &mut Cx, from: Seat) -> Match {
        let Match::Preparing { attempt, mut prepared, deadline } = self else { return self };
        if !attempt.players.contains(&from) {
            return Match::Preparing { attempt, prepared, deadline };
        }
        prepared.insert(from);
        if prepared.len() == attempt.players.len() {
            cx.send(Recipient::All, attempt.id, AttemptBody::Load);
            return Match::Loading {
                attempt,
                plays: SeatMap::new(),
                held: SeatSet::new(),
                deadline: plus(cx.now, cx.t.load),
            };
        }
        Match::Preparing { attempt, prepared, deadline }
    }

    fn on_start_failed(self, cx: &mut Cx, from: Seat, error: ErrorCode) -> Match {
        match self {
            Match::Preparing { attempt, .. } => {
                let r = reason(error, Some(from), Some(StartStage::Preparing));
                cx.abort(&attempt, r)
            }
            Match::Loading { attempt, .. } => {
                let r = reason(error, Some(from), Some(StartStage::Loading));
                cx.abort(&attempt, r)
            }
            Match::Released { attempt, plan, mut facts, at, deadline } => {
                if let Some(f) = facts.seats.get_mut(&from)
                    && !f.started
                    && f.start_failed.is_none()
                {
                    f.start_failed = Some(error);
                }
                Match::Released { attempt, plan, facts, at, deadline }.settle(cx)
            }
            other => other,
        }
    }

    fn on_play_start(self, cx: &mut Cx, from: Seat, start: PlayStart) -> Match {
        let Match::Loading { attempt, mut plays, held, deadline } = self else { return self };
        if plays.contains_key(&from) || !attempt.players.contains(&from) {
            return Match::Loading { attempt, plays, held, deadline };
        }
        let start = clean_play_start(start);
        let fail = |code: ErrorCode| Some(reason(code, Some(from), Some(StartStage::Loading)));
        let applied = start.applied_options();
        let lane = start.lane_hash.clone();
        let failure = if !same_sha(&start.chart.sha256, &attempt.chart.sha256) {
            fail(ErrorCode::ChartMismatch)
        } else if !valid_hash(&start.branch_hash)
            // LR2 makes the branch choices its own way, so LR2 and the other rules cannot match
            // and only plays of the same side are compared (unless the layout must be the same).
            || plays.values().any(|p| {
                p.branch_hash != start.branch_hash
                    && (cx.agg.rules.require_same_layout
                        || is_lr2(&p.rule_mode) == is_lr2(&start.rule_mode))
            })
        {
            fail(ErrorCode::BranchMismatch)
        } else if cx.agg.rules.check(&applied).is_err() {
            // The rules come before the comparison with the plan: a play that breaks the rules
            // is named so, whether or not it also differs from what was accepted.
            fail(ErrorCode::RulesViolation)
        } else if !attempt.planned.get(&from).is_some_and(|p| same_options(p, &applied)) {
            fail(ErrorCode::OptionsMismatch)
        } else if cx.agg.rules.require_same_layout
            && (lane.is_none() || plays.values().any(|p| p.lane_hash != lane))
        {
            fail(ErrorCode::LayoutMismatch)
        } else {
            None
        };
        if let Some(r) = failure {
            return cx.abort(&attempt, r);
        }
        plays.insert(
            from,
            CheckedPlay {
                play_id: start.play_id,
                total_notes: start.total_notes,
                end_time_us: start.end_time_us,
                rule_mode: start.rule_mode.clone(),
                ln_policy: start.ln_policy.clone(),
                lane_hash: lane,
                branch_hash: start.branch_hash,
                extras: start.extras,
                played_ln: start.played_ln,
            },
        );
        Match::Loading { attempt, plays, held, deadline }
    }

    fn on_start_ready(self, cx: &mut Cx, from: Seat, play_id: PlayId) -> Match {
        let Match::Loading { mut attempt, plays, mut held, deadline } = self else { return self };
        if plays.get(&from).is_none_or(|p| p.play_id != play_id) {
            return Match::Loading { attempt, plays, held, deadline };
        }
        held.insert(from);
        if held.len() < attempt.players.len() {
            return Match::Loading { attempt, plays, held, deadline };
        }
        // Every player holds: the release is decided and its times planned.
        let others: Vec<Seat> =
            attempt.players.iter().copied().filter(|s| *s != cx.agg.host).collect();
        let one_way: Vec<(Seat, Duration)> =
            others.iter().map(|s| (*s, attempt.pings.one_way(*s))).collect();
        let times = release_plan(&one_way);
        attempt.pings.stop();
        let mut plan = BTreeMap::new();
        let lead_ms = cx.t.lead_ms;
        let mut now_seats = Vec::new();
        for (seat, wait) in times.to {
            if wait.is_zero() {
                now_seats.push(seat);
            } else {
                plan.insert(seat, plus(cx.now, wait));
            }
        }
        if attempt.players.contains(&cx.agg.host) {
            if times.own.is_zero() {
                now_seats.push(cx.agg.host);
            } else {
                plan.insert(cx.agg.host, plus(cx.now, times.own));
            }
        }
        for seat in now_seats {
            cx.send(Recipient::Seat(seat), attempt.id, AttemptBody::Release { lead_ms });
        }
        let facts = Facts {
            seats: plays.into_iter().map(|(s, p)| (s, SeatFacts::new(p))).collect(),
            ..Facts::default()
        };
        let deadline = plus(cx.now, cx.t.started);
        Match::Released { attempt, plan, facts, at: cx.now, deadline }
    }

    /// Facts of a released or playing attempt: starts, ends, results and judges.
    fn on_fact(self, cx: &mut Cx, ev: Ev) -> Match {
        match self {
            Match::Released { attempt, plan, mut facts, at, deadline } => {
                add_fact(&mut facts, ev, true);
                Match::Released { attempt, plan, facts, at, deadline }.settle(cx)
            }
            Match::Playing { attempt, mut facts, at, deadline } => {
                add_fact(&mut facts, ev, false);
                Match::Playing { attempt, facts, at, deadline }.settle(cx)
            }
            other => other,
        }
    }

    fn on_status(self, cx: &mut Cx, from: Seat) -> Match {
        let running = matches!(
            self,
            Match::Preparing { .. }
                | Match::Loading { .. }
                | Match::Released { .. }
                | Match::Playing { .. }
                | Match::Finished { .. }
        );
        if running
            && let Some(entry) = cx.seats.get_mut(&from)
            && entry.status.scene != Scene::Select
        {
            entry.left_select = true;
        }
        let startable = cx.entry_startable(from);
        match self {
            Match::Proposed { mut proposal, have, deadline } if !startable => {
                if proposal.picker == from {
                    cx.withdraw(cx.seat_error(from), Some(from))
                } else {
                    proposal.ready.remove(&from);
                    Match::Proposed { proposal, have, deadline }
                }
            }
            Match::Confirming { mut proposal } if !startable => {
                if proposal.picker == from {
                    cx.withdraw(cx.seat_error(from), Some(from))
                } else {
                    proposal.ready.remove(&from);
                    Match::Confirming { proposal }
                }
            }
            Match::Preparing { attempt, prepared, deadline } => {
                if !startable && attempt.players.contains(&from) {
                    let r = reason(cx.seat_error(from), Some(from), Some(StartStage::Preparing));
                    cx.abort(&attempt, r)
                } else {
                    Match::Preparing { attempt, prepared, deadline }
                }
            }
            m @ Match::Finished { .. } => m.refresh_away(cx),
            other => other,
        }
    }

    /// A seat dropped (`left` false) or left for good.
    fn on_gone(self, cx: &mut Cx, seat: Seat, left: bool) -> Match {
        match self {
            Match::Proposed { mut proposal, mut have, deadline } => {
                have.remove(&seat);
                let remaining =
                    eligible_seats(cx.seats).into_iter().filter(|s| have.contains_key(s)).count();
                if proposal.picker == seat || remaining < 2 || have.is_empty() {
                    return cx.withdraw(ErrorCode::Disconnected, Some(seat));
                }
                proposal.ready.remove(&seat);
                if have.values().all(|v| *v == Some(true)) {
                    proposal.invited = have.keys().copied().collect();
                    return Match::Confirming { proposal }.check_all_ready(cx);
                }
                Match::Proposed { proposal, have, deadline }
            }
            Match::Confirming { mut proposal } => {
                proposal.invited.remove(&seat);
                let remaining = eligible_seats(cx.seats)
                    .into_iter()
                    .filter(|s| proposal.invited.contains(s))
                    .count();
                if proposal.picker == seat || remaining < 2 {
                    cx.withdraw(ErrorCode::Disconnected, Some(seat))
                } else {
                    proposal.ready.remove(&seat);
                    // The seat that went may have been the only one not ready.
                    Match::Confirming { proposal }.check_all_ready(cx)
                }
            }
            Match::Preparing { attempt, prepared, deadline } => {
                if attempt.players.contains(&seat) {
                    let r =
                        reason(ErrorCode::Disconnected, Some(seat), Some(StartStage::Preparing));
                    cx.abort(&attempt, r)
                } else {
                    Match::Preparing { attempt, prepared, deadline }
                }
            }
            Match::Loading { attempt, plays, held, deadline } => {
                if attempt.players.contains(&seat) {
                    let r = reason(ErrorCode::Disconnected, Some(seat), Some(StartStage::Loading));
                    cx.abort(&attempt, r)
                } else {
                    Match::Loading { attempt, plays, held, deadline }
                }
            }
            Match::Released { attempt, mut plan, mut facts, at, deadline } => {
                if left {
                    plan.remove(&seat);
                    if let Some(f) = facts.seats.get_mut(&seat)
                        && f.end.is_none()
                    {
                        f.end = Some(End::Left);
                    }
                }
                Match::Released { attempt, plan, facts, at, deadline }.settle(cx)
            }
            Match::Playing { attempt, mut facts, at, deadline } => {
                if left
                    && let Some(f) = facts.seats.get_mut(&seat)
                    && f.end.is_none()
                {
                    f.end = Some(End::Left);
                }
                Match::Playing { attempt, facts, at, deadline }.settle(cx)
            }
            Match::Aborting {
                attempt_id,
                chart,
                reason: r,
                mut waiting,
                deadline,
                participants,
            } => {
                if left {
                    waiting.remove(&seat);
                }
                if waiting.is_empty() {
                    cx.go_idle(Some(r))
                } else {
                    Match::Aborting {
                        attempt_id,
                        chart,
                        reason: r,
                        waiting,
                        deadline,
                        participants,
                    }
                }
            }
            Match::Finished {
                attempt_id,
                chart,
                mut players,
                participants,
                outcome,
                results,
                away,
            } => {
                if left {
                    players.retain(|p| *p != seat);
                }
                Match::Finished { attempt_id, chart, players, participants, outcome, results, away }
                    .refresh_away(cx)
            }
            other => other,
        }
    }

    fn on_link_down(self, cx: &mut Cx) -> Match {
        let me = cx.agg.host;
        match self {
            Match::Proposed { .. } | Match::Confirming { .. } => {
                cx.withdraw(ErrorCode::Disconnected, Some(me))
            }
            Match::Preparing { attempt, .. } => {
                let r = reason(ErrorCode::Disconnected, Some(me), Some(StartStage::Preparing));
                cx.abort(&attempt, r)
            }
            Match::Loading { attempt, .. } => {
                let r = reason(ErrorCode::Disconnected, Some(me), Some(StartStage::Loading));
                cx.abort(&attempt, r)
            }
            other => other,
        }
    }

    /// The host's own link is back. The facts are added in the order of design 4.1 and `settle`
    /// (the one place that decides) runs once, after the last of them.
    pub fn on_host_back(self, cx: &mut Cx, back: HostReturn) -> Match {
        let me = cx.agg.host;
        let floor = plus(cx.now, cx.t.resync);
        let HostReturn { lapsed, alone, left, outage_lapsed, own } = back;
        let mut m = match self {
            Match::Released { attempt, mut plan, mut facts, at, deadline } => {
                // A release that fell due while the host was away cannot start on time: the seat
                // it was for (the host's own included) did not start.
                let due: Vec<Seat> =
                    plan.iter().filter(|(_, when)| **when <= cx.now).map(|(s, _)| *s).collect();
                for seat in due {
                    plan.remove(&seat);
                    if let Some(f) = facts.seats.get_mut(&seat)
                        && !f.started
                        && f.start_failed.is_none()
                    {
                        f.start_failed = Some(ErrorCode::Disconnected);
                    }
                }
                for seat in &left {
                    plan.remove(seat);
                }
                host_back_facts(cx, &mut facts, lapsed, alone, &left, &outage_lapsed, own, true);
                Match::Released { attempt, plan, facts, at, deadline }.settle(cx)
            }
            Match::Playing { attempt, mut facts, at, deadline } => {
                host_back_facts(cx, &mut facts, lapsed, alone, &left, &outage_lapsed, own, false);
                Match::Playing { attempt, facts, at, deadline }.settle(cx)
            }
            Match::Aborting {
                attempt_id,
                chart,
                reason: r,
                mut waiting,
                deadline,
                participants,
            } => {
                for seat in &left {
                    waiting.remove(seat);
                }
                if own.iter().any(|body| matches!(body, AttemptBody::Aborted)) {
                    waiting.remove(&me);
                }
                if waiting.is_empty() {
                    cx.go_idle(Some(r))
                } else {
                    Match::Aborting {
                        attempt_id,
                        chart,
                        reason: r,
                        waiting,
                        deadline,
                        participants,
                    }
                }
            }
            m @ Match::Finished { .. } => {
                left.iter().fold(m, |m, seat| m.on_gone(cx, *seat, true)).refresh_away(cx)
            }
            Match::Idle => Match::Idle,
            // `LinkDown` took these stages out, so they do not come here; if one does, the seats
            // that left are handled as usual.
            other => left.iter().fold(other, |m, seat| m.on_gone(cx, *seat, true)),
        };
        m.defer(floor);
        m
    }
}

/// The facts of a host's return, in the order of design 4.1 (steps 1 to 3).
#[allow(clippy::too_many_arguments)]
fn host_back_facts(
    cx: &Cx,
    facts: &mut Facts,
    lapsed: bool,
    alone: bool,
    left: &[Seat],
    outage_lapsed: &SeatSet,
    own: Vec<AttemptBody>,
    releasing: bool,
) {
    let me = cx.agg.host;
    // 1. The host's own absence.
    if lapsed
        && let Some(f) = facts.seats.get_mut(&me)
        && f.end.is_none()
    {
        f.end = Some(End::Lapsed);
        if alone {
            facts.host_alone = Some(me);
        }
    }
    // 2a. Seats that left.
    for seat in left {
        if let Some(f) = facts.seats.get_mut(seat)
            && f.end.is_none()
        {
            f.end = Some(End::Left);
        }
    }
    // 2b. Seats that are still away for `play_resume` or longer.
    add_lapses(cx, facts);
    // 2c. Seats that were away for that long and are back.
    for seat in outage_lapsed {
        if *seat != me
            && let Some(f) = facts.seats.get_mut(seat)
            && f.end.is_none()
        {
            f.end = Some(End::Lapsed);
        }
    }
    // 3. What the host's own player reported.
    for body in own {
        let ev = match body {
            AttemptBody::Started { play_id } => Ev::Started { from: me, play_id },
            AttemptBody::PlayEnd { play_id, reason } => Ev::PlayEnd { from: me, play_id, reason },
            AttemptBody::Result(result) => Ev::Result { from: me, result },
            AttemptBody::StartFailed { error, .. } => {
                if let Some(f) = facts.seats.get_mut(&me)
                    && !f.started
                    && f.start_failed.is_none()
                {
                    f.start_failed = Some(error);
                }
                continue;
            }
            _ => continue,
        };
        add_fact(facts, ev, releasing);
    }
}

fn add_fact(facts: &mut Facts, ev: Ev, releasing: bool) {
    match ev {
        Ev::Started { from, play_id } => {
            if releasing
                && let Some(f) = facts.seats.get_mut(&from)
                && f.play.play_id == play_id
            {
                f.started = true;
            }
        }
        Ev::PlayEnd { from, play_id, reason } => {
            if let Some(f) = facts.seats.get_mut(&from)
                && f.play.play_id == play_id
                && f.end.is_none()
                && reason == PlayEndReason::Aborted
            {
                f.end = Some(End::Quit);
            }
        }
        Ev::Result { from, result } => {
            if let Some(f) = facts.seats.get_mut(&from)
                && f.end.is_none()
                && let Some(checked) = CheckedResult::check(result, &f.play)
            {
                f.end = Some(End::Result(checked));
            }
        }
        Ev::Judges { from, play_id, batch, events } => {
            if let Some(f) = facts.seats.get_mut(&from)
                && f.play.play_id == play_id
                && batch >= f.next_batch
                && batch - f.next_batch <= MAX_BATCH_JUMP
            {
                if batch > f.next_batch {
                    f.gap = true;
                }
                f.next_batch = batch.saturating_add(1);
                for event in events.iter().take(JUDGES_PER_MESSAGE) {
                    f.track.apply(event);
                }
            }
        }
        _ => {}
    }
}

/// Players whose connection has been down for `play_resume`.
fn add_lapses(cx: &Cx, facts: &mut Facts) {
    let me = cx.agg.host;
    for (seat, f) in &mut facts.seats {
        if *seat == me || f.end.is_some() {
            continue;
        }
        if let Some(entry) = cx.seats.get(seat)
            && let Presence::Down { since, .. } = entry.presence
            && cx.now >= plus(since, cx.t.play_resume)
        {
            f.end = Some(End::Lapsed);
        }
    }
}

fn lapse_times(seats: &Seats, facts: &Facts, t: &Timeouts, host: Seat) -> Vec<Instant> {
    facts
        .seats
        .iter()
        .filter(|(seat, f)| **seat != host && f.end.is_none())
        .filter_map(|(seat, _)| match seats.get(seat)?.presence {
            Presence::Down { since, .. } => Some(plus(since, t.play_resume)),
            Presence::Up { .. } => None,
        })
        .collect()
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn same_text(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// A side setting as applied: the planned one, or none when `side_gone` (LR2 plays a chart listed
/// as DP with one side). Empty and `off` are both none.
fn side_setting(planned: &str, applied: &str, side_gone: bool) -> bool {
    let none = |value: &str| value.trim().is_empty() || same_text(value, "off");
    same_text(planned, applied) || (none(applied) && (none(planned) || side_gone))
}

fn is_lr2(rule_mode: &str) -> bool {
    same_text(rule_mode, "lr2")
}

/// The options a play applied against what its player planned: the same, except that an `auto`
/// LN mode is resolved by the chart. The S-RANDOM algorithm is not compared: a player can fall
/// back to another one while it loads the chart, and a room that fixes it checks the applied
/// value against its rules. Of the assists only those in effect on the chart are applied, so
/// they are a subset of the planned ones. A planned key mode conversion may end up OFF: LR2 can
/// read other keys from a chart than the library lists, and then the conversion does not fit.
/// One that was not planned, or another one, is refused. For the same reason LR2 can find one
/// side only in a chart listed as DP: then (and only then) the DOUBLE option and the 2P ARRANGE
/// may be dropped. A play planned with one side has no DOUBLE option to lose, but it can lose the
/// 2P ARRANGE: that is planned for the S-RANDOM of OpenLR2, and a chart may not be placed by it.
/// `sides` itself is not compared: a different reading of the keys changes it in an ordinary load.
fn same_options(planned: &PlayOptions, applied: &PlayOptions) -> bool {
    let one_side = is_lr2(&applied.rule_mode) && applied.sides == 1;
    // A planned `sides` that was not sent counts as two.
    let side_gone = one_side && planned.sides != 1;
    let conversion = applied.extras.key_mode_conversion;
    same_text(&planned.arrange, &applied.arrange)
        && side_setting(&planned.arrange_2p, &applied.arrange_2p, one_side)
        && side_setting(&planned.double_option, &applied.double_option, side_gone)
        && same_text(&planned.rule_mode, &applied.rule_mode)
        && (same_text(&planned.ln_mode, "auto") || same_text(&planned.ln_mode, &applied.ln_mode))
        && planned.constant == applied.constant
        && planned.extras.freq == applied.extras.freq
        && applied.extras.assists & !planned.extras.assists == 0
        && (conversion == KeyConversion::Off || conversion == planned.extras.key_mode_conversion)
}

/// The results shown while the seats of a released attempt end.
pub(crate) fn live_results(m: &Match) -> Vec<(Seat, SeatResult)> {
    match (m.attempt(), m.facts()) {
        (Some(attempt), Some(facts)) => seat_results(attempt, facts),
        _ => Vec::new(),
    }
}
