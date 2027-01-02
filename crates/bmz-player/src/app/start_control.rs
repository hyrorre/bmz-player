//! Window-owned single-chart start reservation. No transport, room or score policy.
//! The caller can release only its own load, never a local play or a running session.
use std::time::{Duration, Instant};

use bmz_arena_proto::AttemptId;
use tokio::sync::oneshot;
use winit::event_loop::EventLoopProxy;

use super::chart_query::{QueryError, VerifiedChart};
use super::{AppUserEvent, ChartJumpTarget, WinitApp, playback};
use crate::select_options::SessionMode;

pub(super) mod timing;
use timing::ScheduledStart;

#[cfg(test)]
mod tests;

const LOAD_LIMIT: Duration = Duration::from_secs(60);
const HOLD_LIMIT: Duration = Duration::from_secs(30);
pub(super) const MAX_DELAY_MS: u32 = 10_000;

pub(super) enum Action {
    CanStart,
    Select([u8; 32]),
    Play(AttemptId, [u8; 32]),
    Release(AttemptId, u32),
    Cancel(AttemptId),
}

/// Public categories only. A failed sharing check must not identify a private copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CancelReason {
    Requested,
    User,
    Settings,
    Unavailable,
    LoadFailed,
    Timeout,
    Busy,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Available(bool),
    Selected,
    Loading,
    Released,
    Cancelled,
    Busy,
    Missing,
    Stale,
}

pub(super) struct Request {
    action: Action,
    reply: oneshot::Sender<Outcome>,
}

impl Action {
    pub(super) async fn execute(self, proxy: &EventLoopProxy<AppUserEvent>) -> Outcome {
        let (reply, response) = oneshot::channel();
        if proxy.send_event(AppUserEvent::PlayControl(Request { action: self, reply })).is_err() {
            return Outcome::Busy;
        }
        response.await.unwrap_or(Outcome::Busy)
    }
}

#[derive(Default)]
pub(super) struct Control {
    last: AttemptId,
    pending: Option<Pending>,
    gate: Option<Gate>,
}

struct Pending {
    reply: oneshot::Sender<Outcome>,
    stage: Stage,
}

enum Stage {
    Verifying {
        hash: [u8; 32],
        attempt: Option<AttemptId>,
        selection: u64,
        result: oneshot::Receiver<Result<VerifiedChart, QueryError>>,
    },
    Navigating(ChartJumpTarget),
}

struct Gate {
    id: AttemptId,
    hash: [u8; 32],
    generation: u64,
    deadline: Instant,
    phase: Phase,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Loading,
    Checking,
    Holding,
    Released(ScheduledStart),
}

impl Gate {
    fn release(&mut self, id: AttemptId, delay_ms: u32, now: Instant) -> Outcome {
        if id != self.id
            || self.phase != Phase::Holding
            || now >= self.deadline
            || delay_ms > MAX_DELAY_MS
        {
            return Outcome::Stale;
        }
        let target = ScheduledStart::new(now, delay_ms);
        self.phase = Phase::Released(target);
        self.deadline = target.chart_zero + HOLD_LIMIT;
        Outcome::Released
    }

    fn may_enter_ready(&self, now: Instant, lead: Duration) -> bool {
        now < self.deadline
            && matches!(self.phase, Phase::Released(start) if start.ready_may_begin(now, lead))
    }
}

impl Control {
    pub(super) fn reserved(&self) -> bool {
        self.gate.is_some()
    }

    pub(super) fn ready_sent(&self) -> bool {
        self.gate
            .as_ref()
            .is_some_and(|gate| matches!(gate.phase, Phase::Holding | Phase::Released(_)))
    }

    /// Lane-cover adjustments can resume during the asynchronous check. Drop
    /// its permission and check again after key-up, within the original limit.
    pub(super) fn defer_ready_check(&mut self) -> Option<AttemptId> {
        let gate = self.gate.as_mut()?;
        if gate.phase != Phase::Checking {
            return None;
        }
        gate.phase = Phase::Loading;
        Some(gate.id)
    }

    pub(super) fn chart_zero_deadline(&self) -> Option<Instant> {
        match self.gate.as_ref()?.phase {
            Phase::Released(start) => Some(start.chart_zero),
            _ => None,
        }
    }

    pub(super) fn play_started(&mut self) {
        self.gate = None;
    }

    fn claim(&mut self, id: AttemptId) -> bool {
        if id <= self.last {
            return false;
        }
        self.last = id;
        true
    }
}

impl Request {
    pub(super) fn dispatch(self, app: &mut WinitApp) {
        if self.reply.is_closed() || !app.control_connected() {
            return;
        }
        // User input can cancel a Decide or replace a preload between redraws.
        app.check_start_owner();
        let result = match self.action {
            Action::CanStart => Outcome::Available(app.can_start_registered_chart()),
            Action::Release(id, delay) => app
                .control
                .gate
                .as_mut()
                .map_or(Outcome::Stale, |gate| gate.release(id, delay, Instant::now())),
            Action::Cancel(id) => {
                if app.control.gate.as_ref().is_some_and(|gate| gate.id == id) {
                    app.control.gate = None;
                    if let Some(events) = &mut app.integrations.playback {
                        events.withdraw_start(id);
                    }
                    app.abort_pending_play_start();
                    Outcome::Cancelled
                } else {
                    Outcome::Stale
                }
            }
            Action::Select(hash) | Action::Play(_, hash) => {
                let attempt = match self.action {
                    Action::Play(id, _) => Some(id),
                    _ => None,
                };
                if !app.can_start_registered_chart() {
                    Outcome::Busy
                } else if attempt.is_some_and(|id| !app.control.claim(id)) {
                    Outcome::Stale
                } else if let Ok(result) = app.verify_registered_chart(hash) {
                    app.control.pending = Some(Pending {
                        reply: self.reply,
                        stage: Stage::Verifying {
                            hash,
                            attempt,
                            selection: app.select.selection_generation,
                            result,
                        },
                    });
                    return;
                } else {
                    Outcome::Busy
                }
            }
        };
        let _ = self.reply.send(result);
    }
}

impl WinitApp {
    fn control_connected(&self) -> bool {
        !self.integrations.exit_prepared
            && self.integrations.playback.as_ref().is_some_and(playback::Publisher::connected)
    }

    fn can_start_registered_chart(&self) -> bool {
        self.control.pending.is_none() && self.control_select_available()
    }

    fn control_select_available(&self) -> bool {
        !self.control.reserved()
            && !self.arena_blocks_ordinary_play()
            && self.arena.cursor.is_none()
            && !self.play_launch_busy()
            && self.select_scene_ready()
            && !self.search_text_active()
            && self.select.session_mode == SessionMode::Normal
            && self.boot.profile_config.play.freq_semitones >= 0
            && !self.boot.profile_config.cli_auto_scratch()
            && self.jobs.dropped_replay.is_none()
    }

    pub(super) fn poll_play_control(&mut self) {
        if self
            .control
            .pending
            .as_ref()
            .is_some_and(|p| p.reply.is_closed() || !self.control_connected())
        {
            self.revoke_pending_selection();
        } else if let Some(mut pending) = self.control.pending.take() {
            if let Some(outcome) = self.advance_request(&mut pending) {
                let _ = pending.reply.send(outcome);
            } else {
                self.control.pending = Some(pending);
            }
        }
        self.check_start_owner();
    }

    fn check_start_owner(&mut self) {
        let Some(gate) = &self.control.gate else { return };
        if gate.generation != self.play.play_preload_generation
            || (self.play.pending_decide.is_none() && self.play.pending_play_start.is_none())
        {
            // The player already left this launch. Do not abort a replacement.
            self.forget_controlled_launch(CancelReason::Busy);
        } else if self.play.pending_decide.as_ref().is_some_and(|decide| decide.cancel)
            || self.play.play_ending.is_some()
        {
            self.forget_controlled_launch(CancelReason::User);
        } else if let Err(reason) = self.controlled_ready(gate, Instant::now()) {
            self.abort_controlled_launch(reason);
        }
    }

    fn controlled_ready(&self, gate: &Gate, now: Instant) -> Result<bool, CancelReason> {
        if now >= gate.deadline {
            return Err(CancelReason::Timeout);
        }
        if !self.control_connected() {
            return Err(CancelReason::Unavailable);
        }
        if gate.phase == Phase::Loading {
            return Ok(false);
        }
        self.integrations
            .playback
            .as_ref()
            .and_then(|events| events.ready_for(gate.id))
            .ok_or(CancelReason::Unavailable)
    }

    pub(super) fn accept_controlled_navigation(&mut self, target: ChartJumpTarget) -> bool {
        let Some(pending) = self.control.pending.as_ref() else { return false };
        if !matches!(pending.stage, Stage::Navigating(expected) if expected == target) {
            return false;
        }
        if pending.reply.is_closed()
            || !self.control_connected()
            || !self.control_select_available()
        {
            self.revoke_pending_selection();
            return false;
        }
        true
    }

    /// Return whether a cursor move was cancelled. A ShowChart request may
    /// also belong to the arena, so leave unrelated navigation alone.
    pub(super) fn revoke_pending_selection(&mut self) -> bool {
        let Some(pending) = self.control.pending.take() else { return false };
        let cancelled = match pending.stage {
            Stage::Navigating(target) => self.select.list_loader.cancel_chart_jump(target),
            Stage::Verifying { .. } => false,
        };
        let _ = pending.reply.send(Outcome::Busy);
        cancelled
    }

    fn advance_request(&mut self, pending: &mut Pending) -> Option<Outcome> {
        if let Stage::Verifying { hash, attempt, selection, result } = &mut pending.stage {
            // A check can take seconds on removable storage. Local actions win.
            if !self.can_start_registered_chart() || *selection != self.select.selection_generation
            {
                return Some(Outcome::Busy);
            }
            let chart = match result.try_recv() {
                Ok(Ok(chart)) => chart,
                Ok(Err(QueryError::Missing)) => return Some(Outcome::Missing),
                Err(oneshot::error::TryRecvError::Empty) => return None,
                _ => return Some(Outcome::Busy),
            };
            if let Some(id) = *attempt {
                let mut options = self.play_start_options();
                if !self.prepare_session_mode_or_show_error(chart.chart_id, &mut options) {
                    return Some(Outcome::Busy);
                }
                self.begin_decide_for_resolved_chart_with_bytes(
                    chart.chart_id,
                    options,
                    Some(chart.bytes),
                );
                self.control.gate = Some(Gate {
                    id,
                    hash: *hash,
                    generation: self.play.play_preload_generation,
                    deadline: Instant::now() + LOAD_LIMIT,
                    phase: Phase::Loading,
                });
                return Some(Outcome::Loading);
            }
            let target = ChartJumpTarget::Verified { chart_id: chart.chart_id, sha256: *hash };
            if !self.select_registered_chart(&chart.folder, target) {
                return Some(Outcome::Missing);
            }
            pending.stage = Stage::Navigating(target);
        }
        if self.select_navigation_pending() {
            return None;
        }
        Some(if !self.can_start_registered_chart() {
            Outcome::Busy
        } else if let Stage::Navigating(target) = pending.stage
            && self.chart_jump_complete(target)
        {
            Outcome::Selected
        } else {
            Outcome::Missing
        })
    }

    pub(super) fn forget_controlled_launch(&mut self, reason: CancelReason) {
        if let Some(gate) = self.control.gate.take()
            && let Some(events) = &mut self.integrations.playback
        {
            events.cancel_start(gate.id, reason);
        }
    }

    pub(super) fn reject_controlled_start(&mut self, id: AttemptId, reason: CancelReason) {
        if self.control.gate.as_ref().is_some_and(|gate| gate.id == id) {
            self.abort_controlled_launch(reason);
        }
    }

    fn abort_controlled_launch(&mut self, reason: CancelReason) {
        self.forget_controlled_launch(reason);
        self.abort_pending_play_start();
    }

    /// Start the hold timeout in the frame that actually sends `ready`.
    /// A slow redraw or a delayed release must never extend the hold.
    pub(super) fn notice_control_ready(&mut self) {
        if let Some(gate) = &mut self.control.gate
            && gate.phase == Phase::Checking
            && Instant::now() < gate.deadline
            && self.integrations.playback.as_ref().and_then(|events| events.ready_for(gate.id))
                == Some(true)
        {
            gate.phase = Phase::Holding;
            gate.deadline = Instant::now() + HOLD_LIMIT;
        }
    }

    // Keep the reservation through audio and runtime startup. A failure there
    // must still report cancellation. Once running, the player owns the play.
    pub(super) fn controlled_launch_allowed(&mut self) -> bool {
        let Some(gate) = &self.control.gate else { return true };
        let reason = match self.controlled_ready(gate, Instant::now()) {
            Ok(true) if matches!(gate.phase, Phase::Released(_)) => return true,
            Ok(_) => CancelReason::Busy,
            Err(reason) => reason,
        };
        self.abort_controlled_launch(reason);
        false
    }

    /// Wait before the skin countdown or audio starts. Reuse the observation
    /// permission check so a private or replaced chart can never be released.
    pub(super) fn permit_ready(&mut self, lead: Duration) -> bool {
        match self.check_ready_permission(lead) {
            Ok(ready) => ready,
            Err(reason) => {
                self.abort_controlled_launch(reason);
                false
            }
        }
    }

    fn check_ready_permission(&mut self, lead: Duration) -> Result<bool, CancelReason> {
        let Some(gate) = &self.control.gate else { return Ok(true) };
        let now = Instant::now();
        let ready = self.controlled_ready(gate, now)?;
        let Some(active) = &self.play.active_play else { return Ok(false) };
        let session = active.running.gameplay.prepared_session().ok_or(CancelReason::LoadFailed)?;
        if session.chart.identity.file_sha256 != gate.hash {
            return Err(CancelReason::Unavailable);
        }
        if session.opponent.independent.is_some() {
            return Err(CancelReason::Settings);
        }
        if gate.phase == Phase::Loading {
            let start = (gate.id, lead.as_micros().div_ceil(1000) as u64);
            self.prepare_playback_events(Some(start))?;
            if let Some(gate) = &mut self.control.gate {
                gate.phase = Phase::Checking;
            }
            return Ok(false);
        }
        Ok(ready && gate.may_enter_ready(now, lead))
    }
}
