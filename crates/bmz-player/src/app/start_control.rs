//! Window-owned single-chart start reservation. No transport, room or score policy.
//! The caller can release only its own load, never a local play or a running session.
use std::time::{Duration, Instant};

use bmz_arena_proto::AttemptId;
use tokio::sync::oneshot;
use winit::event_loop::EventLoopProxy;

use super::chart_query::{QueryError, VerifiedChart};
use super::{AppUserEvent, WinitApp, playback};
use crate::select_options::SessionMode;

#[cfg(test)]
mod tests;

const LOAD_LIMIT: Duration = Duration::from_secs(60);
const HOLD_LIMIT: Duration = Duration::from_secs(30);
pub(super) const MAX_DELAY_MS: u32 = 10_000;

// Animated READY presentations temporarily force the native clock to 100%.
// Otherwise a positive FREQ also speeds up the skin's negative countdown.
fn countdown(wait_us: i64, animated: bool, rate_percent: u16) -> Duration {
    let rate = if animated { 100 } else { u64::from(rate_percent.max(1)) };
    Duration::from_micros((wait_us.max(0) as u64).saturating_mul(100) / rate)
}

pub(super) enum Action {
    CanStart,
    Select([u8; 32]),
    Play(AttemptId, [u8; 32]),
    Release(AttemptId, u32),
    Cancel(AttemptId),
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
    hash: [u8; 32],
    stage: Stage,
}

enum Stage {
    Verifying {
        attempt: Option<AttemptId>,
        selection: u64,
        result: oneshot::Receiver<Result<VerifiedChart, QueryError>>,
    },
    Navigating,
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
    Released(Instant),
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
        let target = now + Duration::from_millis(delay_ms.into());
        self.phase = Phase::Released(target);
        self.deadline = target + HOLD_LIMIT;
        Outcome::Released
    }

    fn may_enter_ready(&self, now: Instant, lead: Duration) -> bool {
        now < self.deadline
            && matches!(self.phase, Phase::Released(at) if at.saturating_duration_since(now) <= lead)
    }
}

impl Control {
    pub(super) fn reserved(&self) -> bool {
        self.gate.is_some()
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
            Action::Release(id, delay) => {
                app.notice_control_ready();
                app.control
                    .gate
                    .as_mut()
                    .map_or(Outcome::Stale, |gate| gate.release(id, delay, Instant::now()))
            }
            Action::Cancel(id) => {
                if app.control.gate.as_ref().is_some_and(|gate| gate.id == id) {
                    app.control.gate = None;
                    if let Some(events) = &mut app.integrations.playback {
                        events.cancel();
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
                        hash,
                        reply: self.reply,
                        stage: Stage::Verifying {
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
        self.control.pending.is_none()
            && !self.control.reserved()
            && self.select_scene_ready()
            && !self.search_text_active()
            && self.select.session_mode == SessionMode::Normal
            && self.boot.profile_config.play.freq_semitones >= 0
            && !self.boot.profile_config.cli_auto_scratch()
            && self.jobs.dropped_replay.is_none()
    }

    pub(super) fn poll_play_control(&mut self) {
        if let Some(mut pending) = self.control.pending.take() {
            if pending.reply.is_closed() || !self.control_connected() {
                if matches!(pending.stage, Stage::Navigating) {
                    self.select.list_loader.cancel_chart_jump(pending.hash);
                }
            } else if let Some(outcome) = self.advance_request(&mut pending) {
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
            || self.play.pending_decide.as_ref().is_some_and(|decide| decide.cancel)
            || self.play.play_ending.is_some()
            || (self.play.pending_decide.is_none() && self.play.pending_play_start.is_none())
        {
            // The player already left this launch. Do not abort a replacement.
            self.forget_controlled_launch();
        } else if !self.control_connected()
            || Instant::now() >= gate.deadline
            || (gate.phase != Phase::Loading
                && self.integrations.playback.as_ref().and_then(|p| p.ready_for(gate.id)).is_none())
        {
            self.abort_pending_play_start();
        }
    }

    pub(super) fn revoke_pending_selection(&mut self) {
        if let Some(pending) = self.control.pending.take() {
            if matches!(pending.stage, Stage::Navigating) {
                self.select.list_loader.cancel_chart_jump(pending.hash);
            }
            let _ = pending.reply.send(Outcome::Busy);
        }
    }

    fn advance_request(&mut self, pending: &mut Pending) -> Option<Outcome> {
        if let Stage::Verifying { attempt, selection, result } = &mut pending.stage {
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
                    hash: pending.hash,
                    generation: self.play.play_preload_generation,
                    deadline: Instant::now() + LOAD_LIMIT,
                    phase: Phase::Loading,
                });
                return Some(Outcome::Loading);
            }
            if !self.select_registered_chart(&chart.folder, pending.hash) {
                return Some(Outcome::Missing);
            }
            pending.stage = Stage::Navigating;
        }
        if self.select_navigation_pending() {
            return None;
        }
        Some(if !self.can_start_registered_chart() {
            Outcome::Busy
        } else if self
            .selected_chart_row()
            .and_then(|row| row.chart.as_ref())
            .is_some_and(|chart| chart.sha256 == pending.hash)
        {
            Outcome::Selected
        } else {
            Outcome::Missing
        })
    }

    pub(super) fn forget_controlled_launch(&mut self) {
        if let Some(gate) = self.control.gate.take()
            && let Some(events) = &mut self.integrations.playback
        {
            events.cancel();
            events.cancel_start(gate.id);
        }
    }

    fn notice_control_ready(&mut self) {
        if let Some(gate) = &mut self.control.gate
            && gate.phase == Phase::Checking
            && self.integrations.playback.as_ref().and_then(|events| events.ready_for(gate.id))
                == Some(true)
        {
            gate.phase = Phase::Holding;
            gate.deadline = Instant::now() + HOLD_LIMIT;
        }
    }

    // Past this point the native audio clock owns the countdown. A late
    // cancel, timeout or disconnected peer cannot stop a running play.
    pub(super) fn commit_controlled_launch(&mut self) -> bool {
        let Some(gate) = &self.control.gate else { return true };
        if !self.control_connected()
            || Instant::now() >= gate.deadline
            || !matches!(gate.phase, Phase::Released(_))
            || self.integrations.playback.as_ref().and_then(|events| events.ready_for(gate.id))
                != Some(true)
        {
            self.abort_pending_play_start();
            return false;
        }
        self.control.gate = None;
        true
    }

    /// Wait before the skin countdown or audio starts. Reuse the observation
    /// permission check so a private or replaced chart can never be released.
    pub(super) fn permit_ready(&mut self, wait_us: i64, animated: bool) -> bool {
        let Some(gate) = &self.control.gate else { return true };
        let now = Instant::now();
        let Some(active) = &self.play.active_play else { return false };
        let lead = countdown(wait_us, animated, active.running.playback_rate_percent);
        if !self.control_connected()
            || now >= gate.deadline
            || !active.running.gameplay.prepared_session().is_some_and(|s| {
                s.chart.identity.file_sha256 == gate.hash && s.opponent.independent.is_none()
            })
        {
            self.abort_pending_play_start();
            return false;
        }
        if gate.phase == Phase::Loading {
            let id = gate.id;
            self.prepare_playback_events(Some((id, lead.as_millis() as u64)));
            self.control.gate.as_mut().unwrap().phase = Phase::Checking;
        }
        self.notice_control_ready();
        let gate = self.control.gate.as_ref().unwrap();
        match self.integrations.playback.as_ref().and_then(|events| events.ready_for(gate.id)) {
            Some(false) => false,
            Some(true) => gate.may_enter_ready(now, lead),
            None => {
                self.abort_pending_play_start();
                false
            }
        }
    }
}
