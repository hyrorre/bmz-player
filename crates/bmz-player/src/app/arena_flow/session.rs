//! What happens to the one entry into a room: the events and the end of the network task, the
//! commands sent to it and giving the seat back. Nothing here needs the window or the screen;
//! what has to be shown is returned as [`ArenaEffect`]s.

use std::time::{Duration, Instant};

use bmz_arena::{Action, ArenaCommand, ArenaEvent, PlayerStatus};
use bmz_arena_client::{ClientEvent, CommandError, EndReason, LinkStatus};
use bmz_arena_proto::ErrorCode;

use super::state::{
    ArenaPhase, ArenaRuntime, ArenaState, LeaveRequest, close_reason_key, entry_error_key,
    escape_guard_holds, leave_block, status_due,
};

/// How long a task may take to give its seat back while the application goes on. Not short: an
/// entry that was cancelled gives the seat back only after the answer to it arrived.
const RELEASE_LIMIT: Duration = Duration::from_secs(60);

/// What the application has to do about what happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ArenaEffect {
    /// Say this (an i18n key).
    Toast(&'static str),
    /// The entry is confirmed.
    Joined,
}

/// The press that closes the application from the root of the song select.
pub(in crate::app) struct ExitPress<'a> {
    pub escape_held: bool,
    pub requested: &'a mut bool,
    pub started_at: &'a mut Option<Instant>,
}

impl ExitPress<'_> {
    fn clear(&mut self) {
        *self.requested = false;
        *self.started_at = None;
    }
}

/// What a frame knows about the application.
pub(in crate::app) struct PollInput {
    pub now: Instant,
    /// Whether an entry may still be confirmed.
    pub can_enter: bool,
    pub status: PlayerStatus,
}

impl ArenaState {
    pub fn poll(&mut self, input: PollInput, mut exit: ExitPress<'_>) -> Vec<ArenaEffect> {
        escape_guard_holds(&mut self.escape_guard, exit.escape_held);
        let mut effects = Vec::new();
        let Some(session) = self.session.as_mut() else { return effects };
        // Asked before the events are taken: a task that ended has queued all of them.
        let stopped = session.stopped(input.now);
        let status = session.port.status();
        let mut events = Vec::new();
        while let Some(event) = session.port.try_event() {
            if event.link_generation == session.link_generation {
                events.push(event);
            }
        }
        session.port.discard_display_events();
        session.take_snapshot();
        session.observe_link(status.link, input.now);

        for ClientEvent { event, .. } in events {
            self.apply_event(event, &mut exit, &mut effects);
            if self.session.is_none() {
                return effects;
            }
        }
        if let LinkStatus::Ended(EndReason::Entry(error)) = status.link {
            self.end(entry_error_key(error), &mut exit, &mut effects);
        } else if stopped {
            self.end("arena-end-stopped", &mut exit, &mut effects);
        } else {
            self.confirm_entry(status.link, input.can_enter, &mut exit, &mut effects);
            self.send_status(input.status, input.now, &mut exit, &mut effects);
        }
        effects
    }

    /// The entry counts only when the application is still on the song select.
    fn confirm_entry(
        &mut self,
        link: LinkStatus,
        can_enter: bool,
        exit: &mut ExitPress<'_>,
        effects: &mut Vec<ArenaEffect>,
    ) {
        let Some(session) = self.session.as_mut() else { return };
        if session.phase != ArenaPhase::Entering
            || session.snapshot.is_none()
            || !matches!(link, LinkStatus::Connected | LinkStatus::Reconnecting)
        {
            return;
        }
        if !can_enter {
            // Ending gives the seat back.
            return self.end("arena-end-not-in-select", exit, effects);
        }
        session.phase = ArenaPhase::Joined;
        effects.push(ArenaEffect::Joined);
    }

    fn send_status(
        &mut self,
        status: PlayerStatus,
        now: Instant,
        exit: &mut ExitPress<'_>,
        effects: &mut Vec<ArenaEffect>,
    ) {
        let Some(session) = self.session.as_mut() else { return };
        if session.phase != ArenaPhase::Joined
            || !status_due(session.sent_status.as_ref(), status, now)
        {
            return;
        }
        session.sent_status = Some((status, now));
        self.send(ArenaCommand::Status(status), exit, effects);
    }

    fn send(
        &mut self,
        command: ArenaCommand,
        exit: &mut ExitPress<'_>,
        effects: &mut Vec<ArenaEffect>,
    ) {
        let Some(session) = self.session.as_ref() else { return };
        match session.port.command(command) {
            Ok(()) => {}
            // The task is ending, and `Closed` or the failure of the entry says why: the room is
            // left when that is read. A task that ended without it is seen as stopped.
            Err(CommandError::Stopped) => {}
            Err(error @ CommandError::Full) => {
                tracing::warn!(%error, "an arena command was not taken");
                self.end("arena-end-stopped", exit, effects);
            }
        }
    }

    fn apply_event(
        &mut self,
        event: ArenaEvent,
        exit: &mut ExitPress<'_>,
        effects: &mut Vec<ArenaEffect>,
    ) {
        let unsupported = Some(ErrorCode::Unsupported);
        // The room asks to start a battle, which this version cannot: it is refused, so that
        // the others are not left waiting.
        let (refusal, say) = match event {
            ArenaEvent::Closed { reason } => {
                return self.end(close_reason_key(reason), exit, effects);
            }
            ArenaEvent::ActionResult { request_id, ok, error, .. } => {
                return self.on_leave_result(request_id, ok, error, exit, effects);
            }
            ArenaEvent::QueryChart { attempt_id, .. } => (
                ArenaCommand::ChartStatus { attempt_id, available: false, reason: unsupported },
                true,
            ),
            ArenaEvent::PrepareStart { attempt_id, .. } => {
                (ArenaCommand::PrepareResult { attempt_id, ok: false, error: unsupported }, true)
            }
            ArenaEvent::StartChart { attempt_id, start_id, .. } => (
                ArenaCommand::StartResult { attempt_id, start_id, ok: false, error: unsupported },
                true,
            ),
            ArenaEvent::ReleaseStart { attempt_id, .. } => {
                (ArenaCommand::StartFailed { attempt_id, error: ErrorCode::Unsupported }, false)
            }
            ArenaEvent::AbortStart { attempt_id, .. } => {
                (ArenaCommand::StartCancelled { attempt_id }, false)
            }
            // No battle is started, so there is nothing of one to show.
            ArenaEvent::StateChanged
            | ArenaEvent::RoundFinished { .. }
            | ArenaEvent::OpponentBegin { .. }
            | ArenaEvent::OpponentJudges { .. }
            | ArenaEvent::OpponentEvents { .. }
            | ArenaEvent::OpponentGauge { .. }
            | ArenaEvent::OpponentResult { .. }
            | ArenaEvent::OpponentEnd { .. } => return,
        };
        self.send(refusal, exit, effects);
        if say && self.session.is_some() {
            effects.push(ArenaEffect::Toast("toast-arena-battle-unavailable"));
        }
    }

    /// The room is gone for this device, whatever the reason. A play that runs goes on.
    fn end(
        &mut self,
        notice: &'static str,
        exit: &mut ExitPress<'_>,
        effects: &mut Vec<ArenaEffect>,
    ) {
        let Some(session) = self.session.take() else { return };
        self.release(session);
        self.guard_exit(exit);
        tracing::info!(notice, "left the arena room");
        self.notice = Some(notice);
        effects.push(ArenaEffect::Toast(notice));
    }

    /// A press that began in the room must not close the application after the room is gone.
    fn guard_exit(&mut self, exit: &mut ExitPress<'_>) {
        if exit.escape_held || *exit.requested {
            self.escape_guard = true;
            exit.clear();
        }
    }

    /// Whether the press is still the one of a room that was left: it is then dropped.
    pub fn swallows_exit(&mut self, mut exit: ExitPress<'_>) -> bool {
        let held = escape_guard_holds(&mut self.escape_guard, exit.escape_held);
        if held {
            exit.clear();
        }
        held
    }

    /// Leaves the room, or gives up entering it.
    pub fn request_leave(&mut self, mut exit: ExitPress<'_>) -> Vec<ArenaEffect> {
        let mut effects = Vec::new();
        let Some(session) = self.session.as_mut() else { return effects };
        if session.phase == ArenaPhase::Entering {
            // No event follows: ending the task also gives back a seat given later.
            if let Some(session) = self.session.take() {
                self.release(session);
                self.guard_exit(&mut exit);
            }
            return effects;
        }
        let snapshot = session.port.snapshot();
        let reconnecting = session.is_reconnecting();
        if let Some(reason) =
            leave_block(snapshot.as_deref(), reconnecting, session.leaving.is_some())
        {
            effects.push(ArenaEffect::Toast(reason));
            return effects;
        }
        let Some(snapshot) = snapshot else { return effects };
        self.send_leave(snapshot.revision, false, &mut exit, &mut effects);
        effects
    }

    fn send_leave(
        &mut self,
        expected_revision: u64,
        retried: bool,
        exit: &mut ExitPress<'_>,
        effects: &mut Vec<ArenaEffect>,
    ) {
        let Some(session) = self.session.as_mut() else { return };
        let request_id = session.next_request_id;
        session.next_request_id += 1;
        session.leaving = Some(LeaveRequest { request_id, retried });
        self.send(
            ArenaCommand::Action { request_id, expected_revision, action: Action::Leave },
            exit,
            effects,
        );
    }

    fn on_leave_result(
        &mut self,
        request_id: u64,
        ok: bool,
        error: Option<ErrorCode>,
        exit: &mut ExitPress<'_>,
        effects: &mut Vec<ArenaEffect>,
    ) {
        let Some(session) = self.session.as_mut() else { return };
        let Some(leave) = session.leaving.filter(|leave| leave.request_id == request_id) else {
            return;
        };
        // `Closed` ends the room.
        if ok {
            return;
        }
        // A stale revision is asked once more with the latest one.
        if error == Some(ErrorCode::StaleState)
            && !leave.retried
            && let Some(snapshot) = session.port.snapshot()
        {
            return self.send_leave(snapshot.revision, true, exit, effects);
        }
        session.leaving = None;
        effects.push(ArenaEffect::Toast("arena-leave-refused"));
    }

    /// Lets the task give the seat back without waiting for it here.
    fn release(&mut self, session: ArenaRuntime) {
        self.closing.retain(|task| !task.is_finished());
        let closing = session.port.shutdown(RELEASE_LIMIT);
        // Without a runtime, dropping the future drops the handle: the seat is given back all
        // the same, only nothing can wait for it.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            self.closing.push(runtime.spawn(closing));
        }
    }

    /// For the end of the application: waits up to `limit` for every seat to be given back,
    /// also the ones of rooms left just before.
    pub async fn shutdown(&mut self, limit: Duration) {
        if let Some(session) = self.session.take() {
            self.release(session);
        }
        let closing = std::mem::take(&mut self.closing);
        let _ = tokio::time::timeout(limit, async {
            for task in closing {
                let _ = task.await;
            }
        })
        .await;
    }
}
