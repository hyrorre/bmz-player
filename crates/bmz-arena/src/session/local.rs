//! The start procedure of this device with its own player application: reserve, load, hold,
//! release, start, and the abort at any point. The host and the members run the same code; the
//! host's reports reach its own host logic through the loopback queue.

use std::collections::VecDeque;
use std::time::Instant;

use bmz_arena_proto::{
    AbortReason, AttemptId, ErrorCode, PeerMessage, PlayId, PlayResult, PlayStart, Seat, SeatStart,
    StartStage,
};

use super::{Session, plus};
use crate::api::{ArenaEvent, Output, Recipient};
use crate::clean::MAX_PEER_PLAY_START_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    PrepareWait,
    Prepared,
    Loading,
    Held,
    Released,
    Started,
    /// The failure was reported; the host's abort is awaited. `reserved`: the player
    /// application holds a reservation.
    Failed {
        reserved: bool,
    },
    /// The player application is asked to drop its reservation.
    Cancelling,
}

pub(crate) struct Flow {
    pub attempt: AttemptId,
    pub step: Step,
    /// The stage a failure is reported with.
    pub stage: StartStage,
    pub start_id: Option<u64>,
    pub accepted: bool,
    pub play_id: Option<PlayId>,
    pub deadline: Option<Instant>,
    pub sha256: String,
    pub seed: u64,
    pub bms_seed: u64,
    pub end_time_us: i64,
    pub released_at: Option<Instant>,
}

/// A result that is sent again until the host's state shows it.
pub(crate) struct ResultResend {
    pub attempt: AttemptId,
    pub result: PlayResult,
    pub next: Instant,
    pub until: Instant,
}

#[derive(Default)]
pub(crate) struct LocalSide {
    pub flow: Option<Flow>,
    next_start_id: u64,
    /// Attempts this device has dropped; late messages of them are answered, not obeyed.
    pub finished: VecDeque<AttemptId>,
    /// The attempt this device gave up on by itself: no proposal or acceptance until the host's
    /// state shows that it is over.
    pub block_until_end: Option<AttemptId>,
    /// An abort was not confirmed by the player application in time: no proposal or acceptance
    /// until it confirms.
    pub late_cancel: Option<AttemptId>,
    pub resend: Option<ResultResend>,
    /// A failure to report to the host once the connection is back.
    pub pending_failed: Option<(AttemptId, StartStage)>,
    /// A `Prepare` that came before the state that shows this seat ready (two sends need not
    /// arrive in order): it is looked at again when the next state arrives.
    pub early_prepare: Option<EarlyPrepare>,
    /// The last attempt this device confirmed as dropped; confirmed again after a resumption.
    pub last_aborted: Option<AttemptId>,
    /// A manual quit that is sent again until the state shows it.
    pub end_resend: Option<EndResend>,
    /// The last failure this device reported; sent again when the host's state still shows the
    /// start going on.
    pub last_failure: Option<(AttemptId, StartStage, ErrorCode, Instant)>,
}

pub(crate) struct EarlyPrepare {
    pub attempt: AttemptId,
    pub sha256: String,
    pub players: Vec<Seat>,
    pub seed: u64,
    pub bms_seed: u64,
}

pub(crate) struct EndResend {
    pub attempt: AttemptId,
    pub play_id: PlayId,
    pub next: Instant,
    pub until: Instant,
}

impl Session {
    fn finished(&mut self, attempt: AttemptId) {
        if !self.local.finished.contains(&attempt) {
            self.local.finished.push_back(attempt);
            while self.local.finished.len() > 16 {
                self.local.finished.pop_front();
            }
        }
    }

    fn report_aborted(&mut self, attempt: AttemptId) {
        self.local.last_aborted = Some(attempt);
        self.report(PeerMessage::Aborted { attempt_id: attempt });
    }

    /// A member keeps its own limits; the host's limits already cover the host's own flow.
    fn local_limit(&self, d: std::time::Duration) -> Option<Instant> {
        (!self.is_host()).then(|| plus(self.now, d))
    }

    fn flow_is(&self, attempt: AttemptId, step: Step) -> bool {
        self.local.flow.as_ref().is_some_and(|f| f.attempt == attempt && f.step == step)
    }

    fn flow_mut(&mut self) -> Option<&mut Flow> {
        self.local.flow.as_mut()
    }

    fn failed(&mut self, attempt: AttemptId, stage: StartStage, error: ErrorCode) {
        self.local.last_failure = Some((attempt, stage, error, self.now));
        self.report(PeerMessage::StartFailed { attempt_id: attempt, stage, error });
    }

    fn abort_start(&mut self, attempt: AttemptId, reason: AbortReason) {
        let confirm = self.cfg.timeouts.abort_confirm;
        let deadline = self.local_limit(confirm).or(Some(plus(self.now, confirm)));
        if let Some(flow) = self.flow_mut() {
            flow.step = Step::Cancelling;
            flow.deadline = deadline;
        }
        self.event(ArenaEvent::AbortStart { attempt_id: attempt, reason });
    }

    // ---------------------------------------------------------------------------------------
    // Messages of the host
    // ---------------------------------------------------------------------------------------

    pub(crate) fn local_on_prepare(
        &mut self,
        attempt: AttemptId,
        sha256: String,
        players: &[Seat],
        seed: u64,
        bms_seed: u64,
    ) {
        let prepare = EarlyPrepare { attempt, sha256, players: players.to_vec(), seed, bms_seed };
        self.prepare_with(prepare, false);
    }

    /// Looks again at a `Prepare` that was kept until the state caught up.
    pub(crate) fn retry_early_prepare(&mut self) {
        if let Some(prepare) = self.local.early_prepare.take() {
            self.prepare_with(prepare, true);
        }
    }

    fn prepare_with(&mut self, prepare: EarlyPrepare, retried: bool) {
        if !retried
            && self.local.early_prepare.as_ref().is_some_and(|p| p.attempt == prepare.attempt)
        {
            return;
        }
        let EarlyPrepare { attempt, sha256, players, seed, bms_seed } = prepare;
        if self.local.flow.as_ref().is_some_and(|f| f.attempt == attempt) {
            return;
        }
        let behind = self.current_attempt() != Some(attempt) || !self.my_ready();
        let ok = self.current_attempt() == Some(attempt)
            && players.contains(&self.my_seat)
            && self.my_ready()
            && self.local.flow.is_none()
            && !self.reconnecting
            && !self.mem.awaiting_sync;
        if !ok {
            if !retried
                && behind
                && !self.is_host()
                && self.local.flow.is_none()
                && self.local.early_prepare.is_none()
                && players.contains(&self.my_seat)
                && !self.reconnecting
                && !self.mem.awaiting_sync
            {
                // The state that shows this seat ready is probably on its way.
                self.local.early_prepare =
                    Some(EarlyPrepare { attempt, sha256, players, seed, bms_seed });
                return;
            }
            self.failed(attempt, StartStage::Preparing, ErrorCode::WrongAttempt);
            return;
        }
        let deadline = self.local_limit(self.cfg.timeouts.prepare);
        self.local.flow = Some(Flow {
            attempt,
            step: Step::PrepareWait,
            stage: StartStage::Preparing,
            start_id: None,
            accepted: false,
            play_id: None,
            deadline,
            sha256: sha256.clone(),
            seed,
            bms_seed,
            end_time_us: 0,
            released_at: None,
        });
        let rules = self.room.rules.clone();
        self.event(ArenaEvent::PrepareStart { attempt_id: attempt, sha256, rules });
    }

    pub(crate) fn local_on_load(&mut self, attempt: AttemptId) {
        if !self.flow_is(attempt, Step::Prepared) {
            return;
        }
        self.local.next_start_id += 1;
        let start_id = self.local.next_start_id;
        let deadline = self.local_limit(self.cfg.timeouts.load + self.cfg.timeouts.member_margin);
        let md5 =
            self.room.attempt.as_ref().map(|a| a.chart.md5.clone()).filter(|md5| !md5.is_empty());
        let Some(flow) = self.flow_mut() else { return };
        flow.step = Step::Loading;
        flow.stage = StartStage::Loading;
        flow.start_id = Some(start_id);
        flow.deadline = deadline;
        let (sha256, seed, bms_random_seed) = (flow.sha256.clone(), flow.seed, flow.bms_seed);
        self.event(ArenaEvent::StartChart {
            attempt_id: attempt,
            start_id,
            sha256,
            md5,
            hold: true,
            seed,
            bms_random_seed,
        });
    }

    pub(crate) fn local_on_release(&mut self, attempt: AttemptId, lead_ms: u32) {
        if !self.flow_is(attempt, Step::Held) {
            return;
        }
        let deadline = self.local_limit(self.cfg.timeouts.started);
        let now = self.now;
        let Some(flow) = self.flow_mut() else { return };
        flow.step = Step::Released;
        flow.stage = StartStage::Released;
        flow.deadline = deadline;
        flow.released_at = Some(now);
        let Some(start_id) = flow.start_id else { return };
        self.event(ArenaEvent::ReleaseStart { attempt_id: attempt, start_id, lead_ms });
    }

    pub(crate) fn local_on_abort(&mut self, attempt: AttemptId, reason: AbortReason) {
        if self.local.early_prepare.as_ref().is_some_and(|p| p.attempt == attempt) {
            self.local.early_prepare = None;
        }
        let step = self.local.flow.as_ref().filter(|f| f.attempt == attempt).map(|f| f.step);
        match step {
            Some(
                Step::PrepareWait
                | Step::Prepared
                | Step::Loading
                | Step::Held
                | Step::Released
                | Step::Failed { reserved: true },
            ) => self.abort_start(attempt, reason),
            Some(Step::Failed { reserved: false }) => {
                self.local.flow = None;
                self.finished(attempt);
                self.report_aborted(attempt);
            }
            // Started plays are not rewound; a cancelling flow answers when the player does.
            Some(Step::Started | Step::Cancelling) => {}
            None => {
                self.finished(attempt);
                // The player has not confirmed an earlier abort of this attempt yet: the host
                // must not hear that it did.
                if self.local.late_cancel != Some(attempt) {
                    self.report_aborted(attempt);
                }
            }
        }
    }

    /// The host's state was adopted: a failure the host seems not to have heard is sent again.
    pub(crate) fn local_on_state(&mut self) {
        if let Some((attempt, stage, error, sent)) = self.local.last_failure
            && self.current_attempt() == Some(attempt)
            && self.room.phase == bmz_arena_proto::Phase::Starting
            && self.now >= plus(sent, self.cfg.timeouts.resend)
        {
            self.local.last_failure = Some((attempt, stage, error, self.now));
            self.report(PeerMessage::StartFailed { attempt_id: attempt, stage, error });
        }
    }

    // ---------------------------------------------------------------------------------------
    // Commands of the player application
    // ---------------------------------------------------------------------------------------

    pub(crate) fn cmd_chart_status(
        &mut self,
        attempt: AttemptId,
        available: bool,
        reason: Option<ErrorCode>,
    ) {
        if self.current_attempt() == Some(attempt)
            && self.room.phase == bmz_arena_proto::Phase::Proposed
        {
            self.report(PeerMessage::Have { attempt_id: attempt, available, reason });
        }
    }

    pub(crate) fn cmd_prepare_result(
        &mut self,
        attempt: AttemptId,
        ok: bool,
        error: Option<ErrorCode>,
    ) {
        if !self.flow_is(attempt, Step::PrepareWait) {
            return;
        }
        if ok {
            let deadline =
                self.local_limit(self.cfg.timeouts.prepare + self.cfg.timeouts.member_margin);
            if let Some(flow) = self.flow_mut() {
                flow.step = Step::Prepared;
                flow.deadline = deadline;
            }
            self.report(PeerMessage::Prepared { attempt_id: attempt });
        } else {
            self.set_failed(false);
            self.failed(attempt, StartStage::Preparing, error.unwrap_or(ErrorCode::Failed));
        }
    }

    pub(crate) fn cmd_start_result(
        &mut self,
        attempt: AttemptId,
        start_id: u64,
        ok: bool,
        error: Option<ErrorCode>,
    ) {
        let matches = self.local.flow.as_ref().is_some_and(|f| {
            f.attempt == attempt && f.step == Step::Loading && f.start_id == Some(start_id)
        });
        if !matches {
            return;
        }
        if ok {
            if let Some(flow) = self.flow_mut() {
                flow.accepted = true;
            }
        } else {
            self.local_fail(attempt, error.unwrap_or(ErrorCode::LoadFailed));
        }
    }

    pub(crate) fn cmd_start_failed(&mut self, attempt: AttemptId, error: ErrorCode) {
        self.local_fail(attempt, error);
    }

    /// The player application could not go on.
    fn local_fail(&mut self, attempt: AttemptId, error: ErrorCode) {
        let Some(flow) = self.local.flow.as_ref().filter(|f| f.attempt == attempt) else { return };
        let stage = flow.stage;
        match flow.step {
            Step::PrepareWait => {
                self.failed(attempt, stage, error);
                self.set_failed(false);
            }
            Step::Prepared | Step::Loading | Step::Held => {
                self.failed(attempt, stage, error);
                self.set_failed(true);
            }
            Step::Released => {
                self.failed(attempt, stage, error);
                let reason =
                    AbortReason { code: error, seat: Some(self.my_seat), stage: Some(stage) };
                self.abort_start(attempt, reason);
            }
            Step::Started | Step::Failed { .. } | Step::Cancelling => {}
        }
    }

    /// The failure is reported; a member waits only a limited time for the host's `Abort`.
    pub(crate) fn set_failed(&mut self, reserved: bool) {
        let deadline = self.local_limit(self.cfg.timeouts.abort_confirm);
        if let Some(flow) = self.flow_mut() {
            flow.step = Step::Failed { reserved };
            flow.deadline = deadline;
        }
    }

    fn set_step(&mut self, step: Step) {
        if let Some(flow) = self.flow_mut() {
            flow.step = step;
            flow.deadline = None;
        }
    }

    pub(crate) fn cmd_play_start(&mut self, attempt: AttemptId, start: PlayStart) {
        let ok = self.local.flow.as_ref().is_some_and(|f| {
            f.attempt == attempt && f.step == Step::Loading && f.accepted && f.play_id.is_none()
        });
        if !ok {
            return;
        }
        let mut start = crate::clean::clean_play_start(start);
        let play_id = start.play_id;
        if let Some(flow) = self.flow_mut() {
            flow.play_id = Some(play_id);
            flow.end_time_us = start.end_time_us;
        }
        self.plays.my_play = Some(play_id);
        self.plays.my_batch = 0;
        if estimated_json_bytes(&start) > MAX_PEER_PLAY_START_BYTES {
            start.notes.clear();
        }
        self.broadcast(PeerMessage::PlayStart { attempt_id: attempt, start });
    }

    pub(crate) fn cmd_start_ready(&mut self, attempt: AttemptId, play_id: PlayId) {
        let ok = self.local.flow.as_ref().is_some_and(|f| {
            f.attempt == attempt && f.step == Step::Loading && f.play_id == Some(play_id)
        });
        if !ok {
            return;
        }
        self.set_step_keep_deadline(Step::Held);
        self.report(PeerMessage::StartReady { attempt_id: attempt, play_id });
    }

    fn set_step_keep_deadline(&mut self, step: Step) {
        if let Some(flow) = self.flow_mut() {
            flow.step = step;
        }
    }

    pub(crate) fn cmd_play_started(&mut self, attempt: AttemptId, play_id: PlayId) {
        let ok = self.local.flow.as_ref().is_some_and(|f| {
            f.attempt == attempt && f.step == Step::Released && f.play_id == Some(play_id)
        });
        if !ok {
            return;
        }
        self.set_step(Step::Started);
        self.report(PeerMessage::Started { attempt_id: attempt, play_id });
    }

    pub(crate) fn cmd_start_cancelled(&mut self, attempt: AttemptId) {
        if self.flow_is(attempt, Step::Cancelling) {
            self.local.flow = None;
            self.finished(attempt);
            self.report_aborted(attempt);
            if self.locked_attempt == Some(attempt) || self.locked_attempt.is_none() {
                self.locked = false;
                self.locked_attempt = None;
            }
        } else if self.local.late_cancel == Some(attempt) {
            self.local.late_cancel = None;
            self.report_aborted(attempt);
        }
    }

    // ---------------------------------------------------------------------------------------
    // Keeping the flow in line with the room
    // ---------------------------------------------------------------------------------------

    pub(crate) fn reconcile_local(&mut self) {
        let current = self.room.attempt.as_ref().map(|a| (a.attempt_id, a.outcome.is_some()));
        if let Some(blocked) = self.local.block_until_end
            && current.is_none_or(|(id, over)| id != blocked || over)
        {
            self.local.block_until_end = None;
        }
        let Some(flow) = self.local.flow.as_ref() else { return };
        let (attempt, step, stage) = (flow.attempt, flow.step, flow.stage);
        let over = current.is_none_or(|(id, _)| id != attempt);
        let finished = current.is_some_and(|(id, done)| id == attempt && done);
        match step {
            Step::Started if over || finished => {
                self.local.flow = None;
                self.finished(attempt);
            }
            Step::Failed { reserved: false } if over => {
                self.local.flow = None;
                self.finished(attempt);
            }
            Step::PrepareWait
            | Step::Prepared
            | Step::Loading
            | Step::Held
            | Step::Released
            | Step::Failed { reserved: true }
                if over =>
            {
                // The host's `Abort` did not reach this device: drop the reservation anyway.
                let reason =
                    AbortReason { code: ErrorCode::Cancelled, seat: None, stage: Some(stage) };
                self.abort_start(attempt, reason);
            }
            _ => {}
        }
    }

    pub(crate) fn local_close(&mut self) {
        let Some(flow) = self.local.flow.take() else { return };
        if matches!(
            flow.step,
            Step::PrepareWait
                | Step::Prepared
                | Step::Loading
                | Step::Held
                | Step::Released
                | Step::Failed { reserved: true }
        ) {
            let reason =
                AbortReason { code: ErrorCode::Disconnected, seat: None, stage: Some(flow.stage) };
            self.event(ArenaEvent::AbortStart { attempt_id: flow.attempt, reason });
        }
    }

    pub(crate) fn local_connection_lost(&mut self) {
        let Some(flow) = self.local.flow.as_ref() else { return };
        let (attempt, step, stage) = (flow.attempt, flow.step, flow.stage);
        if matches!(step, Step::PrepareWait | Step::Prepared | Step::Loading | Step::Held) {
            let reason = AbortReason {
                code: ErrorCode::Disconnected,
                seat: Some(self.my_seat),
                stage: Some(stage),
            };
            self.abort_start(attempt, reason);
            self.local.pending_failed = Some((attempt, stage));
        }
    }

    /// The host's state is adopted again after a resumption: report what was lost.
    pub(crate) fn local_after_resume(&mut self) {
        if let Some((attempt, stage)) = self.local.pending_failed.take() {
            self.failed(attempt, stage, ErrorCode::Disconnected);
        }
        // A start that is not shown in the state is reported again.
        if let Some(flow) = self.local.flow.as_ref()
            && flow.step == Step::Started
            && let Some(play_id) = flow.play_id
        {
            let attempt = flow.attempt;
            let shown = self.seat(self.my_seat).and_then(|v| v.start) == Some(SeatStart::Started);
            if self.current_attempt() == Some(attempt) && !shown {
                self.report(PeerMessage::Started { attempt_id: attempt, play_id });
            }
        }
        // An abort that was confirmed while the link was down may not have arrived.
        if let Some(attempt) = self.local.last_aborted
            && self.current_attempt() == Some(attempt)
            && self.local.flow.is_none()
        {
            self.report(PeerMessage::Aborted { attempt_id: attempt });
        }
        self.resend_result_now();
    }

    // ---------------------------------------------------------------------------------------
    // Deadlines
    // ---------------------------------------------------------------------------------------

    pub(crate) fn local_deadlines(&self) -> Vec<Instant> {
        self.local.flow.as_ref().and_then(|f| f.deadline).into_iter().collect()
    }

    pub(crate) fn local_timers(&mut self) {
        let now = self.now;
        let Some(flow) = self.local.flow.as_ref() else { return };
        if !flow.deadline.is_some_and(|dl| now >= dl) {
            return;
        }
        let (attempt, step, stage) = (flow.attempt, flow.step, flow.stage);
        match step {
            Step::PrepareWait | Step::Prepared | Step::Loading | Step::Held | Step::Released => {
                let reason = AbortReason {
                    code: ErrorCode::Timeout,
                    seat: Some(self.my_seat),
                    stage: Some(stage),
                };
                self.abort_start(attempt, reason);
                self.failed(attempt, stage, ErrorCode::Timeout);
                if !self.is_host() {
                    self.out.push(Output::Send {
                        to: Recipient::Seat(self.host_seat),
                        message: Box::new(PeerMessage::Sync),
                    });
                }
                self.local.block_until_end = Some(attempt);
            }
            Step::Cancelling => {
                // The player application did not confirm: stop waiting, answer when it does.
                self.local.flow = None;
                self.finished(attempt);
                self.local.late_cancel = Some(attempt);
            }
            Step::Failed { reserved } => {
                // The host's `Abort` did not come: let go of the reservation by ourselves and ask for
                // the state (design section 9).
                if reserved {
                    let reason =
                        AbortReason { code: ErrorCode::Cancelled, seat: None, stage: Some(stage) };
                    self.abort_start(attempt, reason);
                } else {
                    self.local.flow = None;
                    self.finished(attempt);
                }
                self.local.block_until_end = Some(attempt);
                if !self.is_host() {
                    self.out.push(Output::Send {
                        to: Recipient::Seat(self.host_seat),
                        message: Box::new(PeerMessage::Sync),
                    });
                }
            }
            Step::Started => {
                if let Some(flow) = self.flow_mut() {
                    flow.deadline = None;
                }
            }
        }
    }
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
