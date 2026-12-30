//! One battle in the entered room, from the decision to the result: what this player is waiting
//! for and the decisions about it that need neither the window nor the screen.

use std::time::{Duration, Instant};

use bmz_arena::{Action, ArenaSnapshot};
use bmz_arena_proto::{
    AttemptId, AttemptView, ErrorCode, JudgeEvent, MembershipId, Outcome, Participant, Phase,
    PlayEndReason, PlayId, PlayOptions, Scene, Score, Seat, SeatLink, SeatResult,
};

use crate::screens::play_start::PlayStartOptions;

/// `Judges` are sent together at most this often, and no more than this many in one message.
pub(in crate::app) const JUDGE_BATCH_INTERVAL: Duration = Duration::from_micros(33_333);
pub(in crate::app) const JUDGE_BATCH_MAX: usize = 2_000;
/// The least time between two `Tick`s.
pub(in crate::app) const TICK_INTERVAL: Duration = Duration::from_millis(100);

/// How long a play of `chart_time_us` of the chart takes at `rate_percent` of its speed, rounded
/// up. The host's deadline for the results counts real time.
pub(in crate::app) fn real_duration_us(chart_time_us: i64, rate_percent: u16) -> i64 {
    let rate = if rate_percent == 0 { 100 } else { i64::from(rate_percent) };
    (chart_time_us.max(0).saturating_mul(100).saturating_add(rate - 1)) / rate
}

/// An action sent and not answered yet.
#[derive(Debug, Clone)]
pub(in crate::app) struct Pending {
    pub request_id: u64,
    pub action: Action,
    /// Already sent again after `stale_state`: it is not sent a third time.
    pub retried: bool,
}

/// What was decided: the chart and the options fixed at that moment. The start of the battle
/// uses these, whatever the settings are by then.
#[derive(Debug, Clone)]
pub(in crate::app) struct Reservation {
    pub chart_id: i64,
    pub sha256: String,
    pub options: Box<PlayStartOptions>,
    pub planned: PlayOptions,
    /// The attempt the room asked to prepare. `None` until `PrepareStart`.
    pub attempt_id: Option<AttemptId>,
}

/// The start procedure from `StartChart` to `PlayStarted`.
#[derive(Debug, Clone)]
pub(in crate::app) struct StartRun {
    pub attempt_id: AttemptId,
    pub start_id: u64,
    pub chart_id: i64,
    /// Set once the play is installed and `PlayStart` was sent.
    pub play_id: Option<PlayId>,
    /// When `ReleaseStart` arrived, and its lead.
    pub release: Option<(Instant, u32)>,
    pub ready_sent: bool,
    /// The chart or the audio could not be loaded.
    pub load_failed: bool,
}

impl StartRun {
    pub fn new(attempt_id: AttemptId, start_id: u64, chart_id: i64) -> Self {
        Self {
            attempt_id,
            start_id,
            chart_id,
            play_id: None,
            release: None,
            ready_sent: false,
            load_failed: false,
        }
    }

    /// Records the release. A repeated one does not move the time.
    pub fn release(&mut self, received: Instant, lead_ms: u32) {
        self.release.get_or_insert((received, lead_ms));
    }

    /// The instant of the chart's time 0 the sides agreed on: `lead_ms` after the release.
    pub fn deadline(&self) -> Option<Instant> {
        self.release.map(|(received, lead_ms)| received + Duration::from_millis(u64::from(lead_ms)))
    }

    /// Whether READY may begin now, `ready_length` (real time) before the deadline, and at once
    /// when that has passed.
    pub fn ready_may_begin(&self, now: Instant, ready_length: Duration) -> bool {
        self.deadline().is_some_and(|deadline| now + ready_length >= deadline)
    }
}

/// Why a settled play ended, by what the gameplay settled. A stop by hand is accepted only before
/// every note was handled, so a stop that came too late leaves the natural reason.
pub(in crate::app) fn play_end_reason(manually_stopped: bool, failed: bool) -> PlayEndReason {
    if manually_stopped {
        PlayEndReason::Aborted
    } else if failed {
        PlayEndReason::Failed
    } else {
        PlayEndReason::Finished
    }
}

/// The play of a released attempt while its judgements are sent.
#[derive(Debug, Clone)]
pub(in crate::app) struct LivePlay {
    pub play_id: PlayId,
    last_sequence: Option<u64>,
    batch: Vec<JudgeEvent>,
    batched_at: Option<Instant>,
    ticked_at: Option<Instant>,
}

impl LivePlay {
    pub fn new(play_id: PlayId) -> Self {
        Self { play_id, last_sequence: None, batch: Vec::new(), batched_at: None, ticked_at: None }
    }

    /// Takes the judgements not seen yet (the published events repeat until the screen
    /// acknowledged them) and returns the batches that are due.
    pub fn judges(
        &mut self,
        events: impl IntoIterator<Item = JudgeEvent>,
        now: Instant,
    ) -> Vec<Vec<JudgeEvent>> {
        for event in events {
            if self.last_sequence.is_none_or(|last| event.seq > last) {
                self.last_sequence = Some(event.seq);
                self.batched_at.get_or_insert(now);
                self.batch.push(event);
            }
        }
        let due =
            self.batched_at.is_some_and(|since| now.duration_since(since) >= JUDGE_BATCH_INTERVAL);
        if due || self.batch.len() >= JUDGE_BATCH_MAX { self.flush() } else { Vec::new() }
    }

    /// Everything that waits, for the end of the play.
    pub fn flush(&mut self) -> Vec<Vec<JudgeEvent>> {
        self.batched_at = None;
        std::mem::take(&mut self.batch).chunks(JUDGE_BATCH_MAX).map(<[_]>::to_vec).collect()
    }

    pub fn tick_due(&mut self, now: Instant) -> bool {
        let due = self.ticked_at.is_none_or(|at| now.duration_since(at) >= TICK_INTERVAL);
        if due {
            self.ticked_at = Some(now);
        }
        due
    }
}

/// What the room showed of an attempt while it went on: a seat can be left or taken, and the
/// tally reset, before the result arrives or while it is still shown.
#[derive(Debug, Clone)]
pub(in crate::app) struct SeenAttempt {
    attempt_id: AttemptId,
    /// The names of the players, by seat and entry, as first shown.
    names: Vec<(Participant, String)>,
    /// The rounds won, as of the decision of this attempt.
    scores: Option<Vec<Score>>,
}

/// A result can arrive after the next attempt began.
const SEEN_ATTEMPTS: usize = 4;

/// The last round the room told about.
#[derive(Debug, Clone)]
pub(in crate::app) struct LastRound {
    pub round: u32,
    pub outcome: Outcome,
    pub results: Vec<(Seat, SeatResult)>,
    pub participants: Vec<Participant>,
    /// The names of the players of the round, where they were seen.
    pub names: Vec<(Seat, String)>,
    /// The rounds won, as of the decision of this round.
    pub scores: Vec<Score>,
}

impl LastRound {
    pub fn new(
        snapshot: Option<&ArenaSnapshot>,
        seen: Option<&SeenAttempt>,
        attempt_id: AttemptId,
        outcome: Outcome,
        results: Vec<(Seat, SeatResult)>,
        participants: Vec<Participant>,
    ) -> Self {
        let room = snapshot.map(|snapshot| &snapshot.room);
        let round = room.map_or(0, |room| {
            room.history
                .iter()
                .find(|record| record.attempt_id == attempt_id)
                .map_or(room.round, |record| record.round)
        });
        let names = participants
            .iter()
            .filter_map(|participant| {
                let (_, name) = seen?.names.iter().find(|(named, _)| named == participant)?;
                Some((participant.seat, name.clone()))
            })
            .collect();
        let scores = seen
            .and_then(|seen| seen.scores.clone())
            .or_else(|| room.map(|room| room.scores.clone()))
            .unwrap_or_default();
        Self { round, outcome, results, participants, names, scores }
    }

    /// Whether this entry played the round: the seat number alone may be another device's.
    pub fn took_part(&self, seat: Seat, membership: MembershipId) -> bool {
        self.participants.iter().any(|p| p.seat == seat && p.membership_id == membership)
    }
}

/// What the room entry keeps about its battle.
#[derive(Debug, Default)]
pub(in crate::app) struct Battle {
    pub pending: Option<Pending>,
    pub reservation: Option<Reservation>,
    pub start: Option<StartRun>,
    /// The attempt whose failed load is told on screen, so that the room's notice about it
    /// does not cover that.
    pub load_failure_shown: Option<AttemptId>,
    pub play: Option<LivePlay>,
    /// The proposal last seen, so that the decide key is armed once per proposal.
    seen_proposal: Option<AttemptId>,
    decide_armed: bool,
    pub last_round: Option<LastRound>,
    seen: Vec<SeenAttempt>,
}

impl Battle {
    /// Run with every state of the room.
    pub fn observe_attempt(&mut self, snapshot: &ArenaSnapshot) {
        let Some(attempt) = snapshot.room.attempt.as_ref() else { return };
        let index =
            self.seen.iter().position(|seen| seen.attempt_id == attempt.attempt_id).unwrap_or_else(
                || {
                    if self.seen.len() >= SEEN_ATTEMPTS {
                        self.seen.remove(0);
                    }
                    let attempt_id = attempt.attempt_id;
                    self.seen.push(SeenAttempt { attempt_id, names: Vec::new(), scores: None });
                    self.seen.len() - 1
                },
            );
        let seen = &mut self.seen[index];
        for participant in &attempt.participants {
            // A seat that was left or taken is no player any more: its name is another's.
            if !attempt.players.contains(&participant.seat)
                || seen.names.iter().any(|(named, _)| named == participant)
            {
                continue;
            }
            if let Some(view) =
                snapshot.room.seats.iter().find(|view| view.seat == participant.seat)
            {
                seen.names.push((*participant, view.name.clone()));
            }
        }
        if matches!(attempt.outcome, Some(Outcome::Decided { .. })) && seen.scores.is_none() {
            seen.scores = Some(snapshot.room.scores.clone());
        }
    }

    /// Takes the result of an attempt.
    pub fn finish_round(
        &mut self,
        snapshot: Option<&ArenaSnapshot>,
        attempt_id: AttemptId,
        outcome: Outcome,
        results: Vec<(Seat, SeatResult)>,
        participants: Vec<Participant>,
    ) {
        let seen = self.seen.iter().find(|seen| seen.attempt_id == attempt_id);
        self.last_round =
            Some(LastRound::new(snapshot, seen, attempt_id, outcome, results, participants));
    }

    /// Run every frame with whether a decide key or button is held. After a proposal arrived the
    /// acceptance waits until they were all released once.
    pub fn observe_decide_key(&mut self, proposal: Option<AttemptId>, decide_held: bool) {
        if self.seen_proposal != proposal {
            self.seen_proposal = proposal;
            self.decide_armed = false;
        }
        self.decide_armed |= proposal.is_some() && !decide_held;
    }

    pub fn decide_armed(&self, attempt: AttemptId) -> bool {
        self.seen_proposal == Some(attempt) && self.decide_armed
    }
}

/// The attempt the room works on: a finished or withdrawn one is not.
pub(in crate::app) fn open_attempt(snapshot: &ArenaSnapshot) -> Option<&AttemptView> {
    match snapshot.room.phase {
        Phase::Idle | Phase::Finished => None,
        _ => snapshot.room.attempt.as_ref().filter(|attempt| attempt.outcome.is_none()),
    }
}

pub(in crate::app) fn picker_of(snapshot: &ArenaSnapshot) -> Seat {
    open_attempt(snapshot).and_then(|attempt| attempt.picker).unwrap_or(snapshot.room.picker)
}

/// Whether the song select is locked: something was decided and not answered, or the room holds
/// this player to what it decided.
pub(in crate::app) fn select_locked(snapshot: Option<&ArenaSnapshot>, battle: &Battle) -> bool {
    battle.pending.is_some()
        || snapshot.is_some_and(|snapshot| snapshot.locked || snapshot.cancelling)
}

/// What the room waits for before the next proposal, as an i18n key.
pub(in crate::app) fn waiting_key(snapshot: &ArenaSnapshot) -> Option<&'static str> {
    let room = &snapshot.room;
    match room.phase {
        Phase::Playing => Some("arena-line-waiting-finish"),
        Phase::Finished => room
            .seats
            .iter()
            .any(|view| {
                view.seat != snapshot.my_seat
                    && view.link == SeatLink::Connected
                    && view.scene != Scene::Select
            })
            .then_some("arena-line-waiting-return"),
        _ => None,
    }
}

/// What deciding on an owned chart means in the room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Decision {
    Propose,
    Accept(AttemptId),
    /// Nothing starts; why, as an i18n key.
    Refuse(&'static str),
    /// Nothing happens: the key was not released since the proposal arrived.
    Ignore,
}

pub(in crate::app) fn decide(
    snapshot: Option<&ArenaSnapshot>,
    battle: &Battle,
    sha256: &str,
) -> Decision {
    let Some(snapshot) = snapshot else { return Decision::Refuse("arena-line-waiting-state") };
    if select_locked(Some(snapshot), battle) {
        return Decision::Ignore;
    }
    if let Some(key) = waiting_key(snapshot) {
        return Decision::Refuse(key);
    }
    if snapshot.allowed.propose.is_ok() {
        return Decision::Propose;
    }
    let Some(attempt) = open_attempt(snapshot) else {
        return Decision::Refuse(refusal_key(snapshot.allowed.propose.err()));
    };
    if !attempt.chart.sha256.eq_ignore_ascii_case(sha256) {
        return Decision::Refuse("arena-decide-other-chart");
    }
    match snapshot.allowed.ready {
        Ok(()) if battle.decide_armed(attempt.attempt_id) => Decision::Accept(attempt.attempt_id),
        Ok(()) => Decision::Ignore,
        Err(code) => Decision::Refuse(refusal_key(Some(code))),
    }
}

/// What "back" means while something may be decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Back {
    /// Nothing is decided: back leaves the folder or the room as usual.
    Passthrough,
    /// The press is used and nothing is sent: a cancel is already on its way.
    Ignore,
    Say(&'static str),
    /// Withdraw the proposal; `None` one that has no number yet.
    Cancel(Option<AttemptId>),
    /// Take back the acceptance.
    Unready(AttemptId),
}

pub(in crate::app) fn back(snapshot: Option<&ArenaSnapshot>, battle: &Battle) -> Back {
    if !select_locked(snapshot, battle) {
        return Back::Passthrough;
    }
    let pending = battle.pending.as_ref().map(|pending| &pending.action);
    if snapshot.is_some_and(|snapshot| snapshot.cancelling)
        || matches!(pending, Some(Action::Cancel { .. } | Action::Ready { ready: false, .. }))
    {
        return Back::Ignore;
    }
    let attempt = snapshot.and_then(open_attempt);
    let mine = snapshot.is_some_and(|snapshot| picker_of(snapshot) == snapshot.my_seat);
    match pending {
        // Without a number even when the room already shows the proposal: only so can a cancel
        // follow a proposal that is not answered yet.
        Some(Action::Propose { .. }) => return Back::Cancel(None),
        Some(Action::Ready { attempt_id, .. }) => return Back::Unready(*attempt_id),
        _ => {}
    }
    let (Some(snapshot), Some(attempt)) = (snapshot, attempt) else { return Back::Ignore };
    let allowed = if mine { snapshot.allowed.cancel } else { snapshot.allowed.unready };
    match allowed {
        Err(ErrorCode::AlreadyLoading) => Back::Say("arena-starting"),
        Err(code) => Back::Say(refusal_key(Some(code))),
        Ok(()) if mine => Back::Cancel(Some(attempt.attempt_id)),
        Ok(()) => Back::Unready(attempt.attempt_id),
    }
}

/// The arrange seeds of the two sides out of the room's seed: 24 bits each.
pub(in crate::app) fn arrange_seeds(seed: u64) -> (i64, i64) {
    ((seed & 0xff_ffff) as i64, ((seed >> 24) & 0xff_ffff) as i64)
}

/// The seeds that were applied, in the one number of `PlayStart`.
pub(in crate::app) fn start_seed(p1: Option<i64>, p2: Option<i64>) -> u64 {
    let bits = |seed: Option<i64>| seed.unwrap_or(0) as u64 & 0xff_ffff;
    bits(p1) | bits(p2) << 24
}

/// The message for a reason of the room.
pub(in crate::app) fn refusal_key(code: Option<ErrorCode>) -> &'static str {
    match code {
        Some(ErrorCode::NotPicker) => "arena-error-not-picker",
        Some(ErrorCode::NotInSelect) => "arena-error-not-in-select",
        Some(ErrorCode::Busy) => "arena-error-busy",
        Some(ErrorCode::PeerBusy) => "arena-error-peer-busy",
        Some(ErrorCode::PeerUnconfirmed) => "arena-error-peer-unconfirmed",
        Some(ErrorCode::NotEnoughPlayers) => "arena-error-not-enough-players",
        Some(ErrorCode::ChartNotFound) => "arena-error-chart-not-found",
        Some(ErrorCode::RulesViolation) => "arena-error-rules-violation",
        Some(ErrorCode::RulesChanged) => "arena-error-rules-changed",
        Some(ErrorCode::Unsupported) => "arena-error-unsupported",
        Some(ErrorCode::Decided) => "arena-error-decided",
        Some(ErrorCode::AlreadyLoading) => "arena-starting",
        Some(ErrorCode::Cancelled) => "arena-error-cancelled",
        Some(ErrorCode::Interrupted) => "arena-error-interrupted",
        Some(ErrorCode::LoadFailed) => "arena-error-load-failed",
        Some(ErrorCode::ChartMismatch) => "arena-error-chart-mismatch",
        Some(ErrorCode::BranchMismatch) => "arena-error-branch-mismatch",
        Some(ErrorCode::OptionsMismatch) => "arena-error-options-mismatch",
        Some(ErrorCode::LayoutMismatch) => "arena-error-layout-mismatch",
        Some(ErrorCode::Timeout) => "arena-error-timeout",
        Some(ErrorCode::Disconnected | ErrorCode::HostLost) => "arena-error-disconnected",
        Some(ErrorCode::ResultMissing) => "arena-error-result-missing",
        _ => "arena-error-refused",
    }
}

#[cfg(test)]
#[path = "battle_tests.rs"]
mod tests;
