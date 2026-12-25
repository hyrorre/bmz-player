//! `LocalPlay`: this device's start procedure and play with its own player application. The host
//! and the members run the same code; everything it needs (the job, a deadline) lives in the
//! stage it is in.

use std::time::Instant;

use bmz_arena_proto::{
    AbortReason, AttemptBody, AttemptId, ErrorCode, JudgeEvent, PlayEndReason, PlayId, PlayResult,
    PlayStart, RoomRules, Seat, Sha256Hex, StartStage, Tick,
};

use super::decide::result_fits;
use super::plus;
use crate::api::{ArenaEvent, Timeouts};
use crate::clean::{
    JUDGES_PER_MESSAGE, MAX_PEER_PLAY_START_BYTES, clean_play_start, clean_result, clean_tick,
};

pub(crate) struct Job {
    pub attempt_id: AttemptId,
    pub sha256: Sha256Hex,
    pub md5: Option<String>,
    pub seed: u64,
    pub bms_random_seed: u64,
}

pub(crate) enum LocalEnd {
    Quit,
    Finished { reason: PlayEndReason, result: Option<PlayResult> },
}

pub(crate) enum LocalPlay {
    Idle,
    /// `PrepareStart` was given to the player application.
    Reserving {
        job: Job,
        deadline: Instant,
    },
    /// `Prepared` was sent; `Load` is awaited.
    Reserved {
        job: Job,
        deadline: Instant,
    },
    /// `StartChart` was given.
    Loading {
        job: Job,
        start_id: u64,
        play: Option<PlayId>,
        start: Option<Box<PlayStart>>,
        deadline: Instant,
    },
    /// `StartReady` was sent; `Release` is awaited.
    Held {
        job: Job,
        start_id: u64,
        play: PlayId,
        start: Box<PlayStart>,
        deadline: Instant,
    },
    /// `ReleaseStart` was given.
    Releasing {
        job: Job,
        play: PlayId,
        /// The notes of the play (the bound a `Result` is checked against).
        total_notes: u32,
        deadline: Instant,
    },
    Playing {
        job: Job,
        play: PlayId,
        batch: u32,
        ended: Option<LocalEnd>,
        total_notes: u32,
    },
    /// `AbortStart` was given.
    Dropping {
        attempt_id: AttemptId,
        deadline: Instant,
    },
}

/// What a transition produced.
pub(crate) enum LOut {
    Event(ArenaEvent),
    /// To the host.
    Report(AttemptId, AttemptBody),
    /// To every seat.
    Broadcast(AttemptId, AttemptBody),
    /// This device let go of the attempt: nothing of it or before it is obeyed any more.
    Floor(AttemptId),
}

pub(crate) struct Lcx<'a> {
    pub now: Instant,
    pub t: &'a Timeouts,
    pub me: Seat,
    pub next_start_id: &'a mut u64,
    pub rules: &'a RoomRules,
    pub out: Vec<LOut>,
}

impl Lcx<'_> {
    fn event(&mut self, event: ArenaEvent) {
        self.out.push(LOut::Event(event));
    }

    fn abort_start(&mut self, attempt_id: AttemptId, reason: AbortReason) {
        self.event(ArenaEvent::AbortStart { attempt_id, reason });
    }
}

impl LocalPlay {
    pub fn attempt_id(&self) -> Option<AttemptId> {
        match self {
            LocalPlay::Idle => None,
            LocalPlay::Reserving { job, .. }
            | LocalPlay::Reserved { job, .. }
            | LocalPlay::Loading { job, .. }
            | LocalPlay::Held { job, .. }
            | LocalPlay::Releasing { job, .. }
            | LocalPlay::Playing { job, .. } => Some(job.attempt_id),
            LocalPlay::Dropping { attempt_id, .. } => Some(*attempt_id),
        }
    }

    pub fn is_idle(&self) -> bool {
        matches!(self, LocalPlay::Idle)
    }

    pub fn deadline(&self) -> Option<Instant> {
        match self {
            LocalPlay::Reserving { deadline, .. }
            | LocalPlay::Reserved { deadline, .. }
            | LocalPlay::Loading { deadline, .. }
            | LocalPlay::Held { deadline, .. }
            | LocalPlay::Releasing { deadline, .. }
            | LocalPlay::Dropping { deadline, .. } => Some(*deadline),
            LocalPlay::Idle | LocalPlay::Playing { .. } => None,
        }
    }

    /// The stage a failure is reported with.
    fn stage(&self) -> StartStage {
        match self {
            LocalPlay::Reserving { .. } | LocalPlay::Reserved { .. } => StartStage::Preparing,
            LocalPlay::Loading { .. } | LocalPlay::Held { .. } => StartStage::Loading,
            _ => StartStage::Released,
        }
    }

    /// The start procedure is going on (it can be aborted).
    fn in_procedure(&self) -> bool {
        matches!(
            self,
            LocalPlay::Reserving { .. }
                | LocalPlay::Reserved { .. }
                | LocalPlay::Loading { .. }
                | LocalPlay::Held { .. }
                | LocalPlay::Releasing { .. }
        )
    }

    /// Gives the reservation up: the player application is told to drop it and answers with
    /// `StartCancelled`.
    fn dropping(self, cx: &mut Lcx, reason: AbortReason) -> LocalPlay {
        let Some(attempt_id) = self.attempt_id() else { return self };
        cx.abort_start(attempt_id, reason);
        cx.out.push(LOut::Floor(attempt_id));
        LocalPlay::Dropping { attempt_id, deadline: plus(cx.now, cx.t.abort_confirm) }
    }

    /// A failure on this side: told to the host, the attempt let go.
    fn fail(self, cx: &mut Lcx, error: ErrorCode) -> LocalPlay {
        let (Some(attempt_id), stage) = (self.attempt_id(), self.stage()) else { return self };
        cx.out.push(LOut::Report(attempt_id, AttemptBody::StartFailed { stage, error }));
        let reason = AbortReason { code: error, seat: Some(cx.me), stage: Some(stage) };
        self.dropping(cx, reason)
    }

    pub fn on_time(self, cx: &mut Lcx) -> LocalPlay {
        if !self.deadline().is_some_and(|d| cx.now >= d) {
            return self;
        }
        match self {
            LocalPlay::Reserving { job, .. } => {
                cx.out.push(LOut::Report(
                    job.attempt_id,
                    AttemptBody::StartFailed {
                        stage: StartStage::Preparing,
                        error: ErrorCode::Timeout,
                    },
                ));
                cx.out.push(LOut::Floor(job.attempt_id));
                LocalPlay::Idle
            }
            LocalPlay::Dropping { .. } => LocalPlay::Idle,
            other if other.in_procedure() => other.fail(cx, ErrorCode::Timeout),
            other => other,
        }
    }

    pub fn prepare(self, cx: &mut Lcx, job: Job) -> LocalPlay {
        if !self.is_idle() {
            return self;
        }
        cx.event(ArenaEvent::PrepareStart {
            attempt_id: job.attempt_id,
            sha256: job.sha256.clone(),
            rules: cx.rules.clone(),
        });
        LocalPlay::Reserving { job, deadline: plus(cx.now, cx.t.prepare) }
    }

    pub fn prepare_result(
        self,
        cx: &mut Lcx,
        attempt: AttemptId,
        ok: bool,
        error: Option<ErrorCode>,
    ) -> LocalPlay {
        let LocalPlay::Reserving { job, deadline } = self else { return self };
        if job.attempt_id != attempt {
            // The late answer about an earlier attempt: this one keeps its deadline.
            return LocalPlay::Reserving { job, deadline };
        }
        if ok {
            cx.out.push(LOut::Report(attempt, AttemptBody::Prepared));
            let deadline = plus(cx.now, cx.t.prepare.saturating_add(cx.t.member_margin));
            return LocalPlay::Reserved { job, deadline };
        }
        cx.out.push(LOut::Report(
            attempt,
            AttemptBody::StartFailed {
                stage: StartStage::Preparing,
                error: error.unwrap_or(ErrorCode::Failed),
            },
        ));
        cx.out.push(LOut::Floor(attempt));
        LocalPlay::Idle
    }

    pub fn load(self, cx: &mut Lcx, attempt: AttemptId) -> LocalPlay {
        let LocalPlay::Reserved { job, deadline } = self else { return self };
        if job.attempt_id != attempt {
            return LocalPlay::Reserved { job, deadline };
        }
        *cx.next_start_id += 1;
        let start_id = *cx.next_start_id;
        cx.event(ArenaEvent::StartChart {
            attempt_id: attempt,
            start_id,
            sha256: job.sha256.clone(),
            md5: job.md5.clone(),
            hold: true,
            seed: job.seed,
            bms_random_seed: job.bms_random_seed,
        });
        let deadline = plus(cx.now, cx.t.load.saturating_add(cx.t.member_margin));
        LocalPlay::Loading { job, start_id, play: None, start: None, deadline }
    }

    pub fn start_result(
        self,
        cx: &mut Lcx,
        attempt: AttemptId,
        start_id: u64,
        ok: bool,
        error: Option<ErrorCode>,
    ) -> LocalPlay {
        match &self {
            LocalPlay::Loading { job, start_id: id, .. }
                if job.attempt_id == attempt && *id == start_id && !ok =>
            {
                self.fail(cx, error.unwrap_or(ErrorCode::LoadFailed))
            }
            _ => self,
        }
    }

    /// `StartFailed` of the player application.
    pub fn start_failed(self, cx: &mut Lcx, attempt: AttemptId, error: ErrorCode) -> LocalPlay {
        if self.attempt_id() != Some(attempt) {
            return self;
        }
        match self {
            LocalPlay::Reserving { .. } => {
                cx.out.push(LOut::Report(
                    attempt,
                    AttemptBody::StartFailed { stage: StartStage::Preparing, error },
                ));
                cx.out.push(LOut::Floor(attempt));
                LocalPlay::Idle
            }
            other if other.in_procedure() => other.fail(cx, error),
            other => other,
        }
    }

    pub fn play_start(self, cx: &mut Lcx, attempt: AttemptId, start: PlayStart) -> LocalPlay {
        let LocalPlay::Loading { job, start_id, play: None, deadline, .. } = self else {
            return self;
        };
        if job.attempt_id != attempt {
            return LocalPlay::Loading { job, start_id, play: None, start: None, deadline };
        }
        let mut start = clean_play_start(start);
        let play = start.play_id;
        if estimated_json_bytes(&start) > MAX_PEER_PLAY_START_BYTES {
            start.notes.clear();
        }
        cx.out.push(LOut::Broadcast(attempt, AttemptBody::PlayStart(start.clone())));
        LocalPlay::Loading {
            job,
            start_id,
            play: Some(play),
            start: Some(Box::new(start)),
            deadline,
        }
    }

    pub fn start_ready(self, cx: &mut Lcx, attempt: AttemptId, play_id: PlayId) -> LocalPlay {
        match self {
            LocalPlay::Loading {
                job,
                start_id,
                play: Some(play),
                start: Some(start),
                deadline,
            } if job.attempt_id == attempt && play == play_id => {
                cx.out.push(LOut::Report(attempt, AttemptBody::StartReady { play_id }));
                LocalPlay::Held { job, start_id, play, start, deadline }
            }
            other => other,
        }
    }

    pub fn release(self, cx: &mut Lcx, attempt: AttemptId, lead_ms: u32) -> LocalPlay {
        match self {
            LocalPlay::Held { job, start_id, play, deadline, start }
                if job.attempt_id == attempt =>
            {
                let _ = deadline;
                cx.event(ArenaEvent::ReleaseStart { attempt_id: attempt, start_id, lead_ms });
                LocalPlay::Releasing {
                    job,
                    play,
                    total_notes: start.total_notes,
                    deadline: plus(cx.now, cx.t.started),
                }
            }
            other => other,
        }
    }

    pub fn play_started(self, cx: &mut Lcx, attempt: AttemptId, play_id: PlayId) -> LocalPlay {
        match self {
            LocalPlay::Releasing { job, play, total_notes, .. }
                if job.attempt_id == attempt && play == play_id =>
            {
                cx.out.push(LOut::Report(attempt, AttemptBody::Started { play_id }));
                LocalPlay::Playing { job, play, batch: 0, ended: None, total_notes }
            }
            other => other,
        }
    }

    /// The host's `Abort` of the attempt this device is on.
    pub fn abort(self, cx: &mut Lcx, attempt: AttemptId, reason: AbortReason) -> LocalPlay {
        if self.attempt_id() != Some(attempt) || !self.in_procedure() {
            return self;
        }
        self.dropping(cx, reason)
    }

    pub fn start_cancelled(self, cx: &mut Lcx, attempt: AttemptId) -> LocalPlay {
        match self {
            LocalPlay::Dropping { attempt_id, .. } if attempt_id == attempt => {
                cx.out.push(LOut::Report(attempt, AttemptBody::Aborted));
                LocalPlay::Idle
            }
            other => other,
        }
    }

    /// The player application quit before the start was complete or during the play.
    pub fn play_end(self, cx: &mut Lcx, play_id: PlayId, reason: PlayEndReason) -> LocalPlay {
        match self {
            // As in the room, the first end that holds is kept (a resend says what this holds).
            // After quitting, no later end is sent or takes its place (it would make the forfeit
            // a finished play); after a result the room took, quitting is not either.
            LocalPlay::Playing { job, play, batch, ended, total_notes }
                if play == play_id
                    && !matches!(ended, Some(LocalEnd::Quit))
                    && !(reason == PlayEndReason::Aborted
                        && holds_result(&ended, play, total_notes)) =>
            {
                let attempt = job.attempt_id;
                cx.out.push(LOut::Broadcast(attempt, AttemptBody::PlayEnd { play_id, reason }));
                let ended = match (reason, ended) {
                    (PlayEndReason::Aborted, _) => Some(LocalEnd::Quit),
                    (_, Some(LocalEnd::Finished { result, .. })) => {
                        Some(LocalEnd::Finished { reason, result })
                    }
                    _ => Some(LocalEnd::Finished { reason, result: None }),
                };
                LocalPlay::Playing { job, play, batch, ended, total_notes }
            }
            LocalPlay::Loading { play: Some(play), .. }
            | LocalPlay::Held { play, .. }
            | LocalPlay::Releasing { play, .. }
                if play == play_id && reason == PlayEndReason::Aborted =>
            {
                let Some(attempt) = self.attempt_id() else { return self };
                cx.out.push(LOut::Broadcast(attempt, AttemptBody::PlayEnd { play_id, reason }));
                self.fail(cx, ErrorCode::Interrupted)
            }
            other => other,
        }
    }

    pub fn result(self, cx: &mut Lcx, result: PlayResult) -> LocalPlay {
        match self {
            // The first end that holds is kept, as in the room: a second result, or one after
            // quitting, is neither sent nor put in the place of the first (what is resent after a
            // reconnection must be what the room took). A result out of range holds nothing, so
            // a correct one that follows is taken.
            LocalPlay::Playing { job, play, batch, ended, total_notes }
                if play == result.play_id
                    && !matches!(ended, Some(LocalEnd::Quit))
                    && !holds_result(&ended, play, total_notes) =>
            {
                let result = clean_result(result);
                cx.out.push(LOut::Broadcast(job.attempt_id, AttemptBody::Result(result.clone())));
                let ended = match ended {
                    Some(LocalEnd::Finished { reason, .. }) => {
                        Some(LocalEnd::Finished { reason, result: Some(result) })
                    }
                    _ => Some(LocalEnd::Finished {
                        reason: PlayEndReason::Finished,
                        result: Some(result),
                    }),
                };
                LocalPlay::Playing { job, play, batch, ended, total_notes }
            }
            other => other,
        }
    }

    pub fn judges(self, cx: &mut Lcx, play_id: PlayId, events: Vec<JudgeEvent>) -> LocalPlay {
        match self {
            LocalPlay::Playing { job, play, mut batch, ended, total_notes } if play == play_id => {
                for chunk in events.chunks(JUDGES_PER_MESSAGE) {
                    cx.out.push(LOut::Broadcast(
                        job.attempt_id,
                        AttemptBody::Judges { play_id, batch, events: chunk.to_vec() },
                    ));
                    batch += 1;
                }
                LocalPlay::Playing { job, play, batch, ended, total_notes }
            }
            other => other,
        }
    }

    pub fn tick(self, cx: &mut Lcx, tick: Tick) -> LocalPlay {
        if let LocalPlay::Playing { job, play, .. } = &self
            && *play == tick.play_id
        {
            cx.out.push(LOut::Broadcast(job.attempt_id, AttemptBody::Tick(clean_tick(tick))));
        }
        self
    }

    /// The attempt (and everything before it) is over: the procedure is dropped, a play is left
    /// to run on without being sent any more.
    pub fn floor(self, cx: &mut Lcx, floor: AttemptId) -> LocalPlay {
        let Some(attempt) = self.attempt_id() else { return self };
        if attempt > floor {
            return self;
        }
        match self {
            LocalPlay::Playing { .. } => LocalPlay::Idle,
            other if other.in_procedure() => {
                let reason = AbortReason {
                    code: ErrorCode::Cancelled,
                    seat: None,
                    stage: Some(other.stage()),
                };
                other.dropping(cx, reason)
            }
            other => other,
        }
    }

    /// The play this device started has ended.
    pub fn has_ended(&self) -> bool {
        matches!(self, LocalPlay::Playing { ended: Some(_), .. })
    }

    /// The result this device made, and whether the host can take it (the values are within what
    /// the play allows). One the host can never take is sent once and not resent.
    pub fn result_is_takeable(&self) -> bool {
        match self {
            LocalPlay::Playing {
                play,
                total_notes,
                ended: Some(LocalEnd::Finished { result: Some(result), .. }),
                ..
            } => result_fits(result, *play, *total_notes),
            _ => true,
        }
    }

    /// What this device has to tell the host about where it stands (after a reconnection).
    pub fn report(&self) -> Vec<(AttemptId, AttemptBody, bool)> {
        // `(attempt, body, to_everyone)`
        let mut all = Vec::new();
        match self {
            LocalPlay::Reserved { job, .. } => {
                all.push((job.attempt_id, AttemptBody::Prepared, false));
            }
            LocalPlay::Held { job, play, start, .. } => {
                all.push((job.attempt_id, AttemptBody::PlayStart((**start).clone()), true));
                all.push((job.attempt_id, AttemptBody::StartReady { play_id: *play }, false));
            }
            LocalPlay::Playing { job, play, ended, .. } => {
                all.push((job.attempt_id, AttemptBody::Started { play_id: *play }, false));
                match ended {
                    Some(LocalEnd::Quit) => all.push((
                        job.attempt_id,
                        AttemptBody::PlayEnd { play_id: *play, reason: PlayEndReason::Aborted },
                        true,
                    )),
                    Some(LocalEnd::Finished { reason, result }) => {
                        all.push((
                            job.attempt_id,
                            AttemptBody::PlayEnd { play_id: *play, reason: *reason },
                            true,
                        ));
                        if let Some(result) = result {
                            all.push((job.attempt_id, AttemptBody::Result(result.clone()), true));
                        }
                    }
                    None => {}
                }
            }
            _ => {}
        }
        all
    }
}

/// The play ended with a result the room can take.
fn holds_result(ended: &Option<LocalEnd>, play: PlayId, total_notes: u32) -> bool {
    matches!(
        ended,
        Some(LocalEnd::Finished { result: Some(result), .. })
            if result_fits(result, play, total_notes)
    )
}

/// The size the `PlayStart` JSON has, without producing it: the notes dominate.
fn estimated_json_bytes(start: &PlayStart) -> usize {
    let notes: usize = start
        .notes
        .iter()
        .map(|n| format!("[{},{},{},{},{}],", n.id, n.time_us, n.lane, n.kind, n.end_time_us).len())
        .sum();
    notes + 1024 + start.chart.title.len() + start.chart.subtitle.len() + start.chart.artist.len()
}
