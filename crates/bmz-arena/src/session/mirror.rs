//! A member's side: the requests waiting for the host's answer, the adoption of the host's
//! `State`, and the resynchronisation after a lost message or a dropped connection.

use std::time::Instant;

use bmz_arena_proto::{
    AttemptBody, AttemptId, ErrorCode, PeerMessage, Phase, Recipient, RoomRules, RoomSettings,
    RoomState, Seat, SeatStart, SessionId,
};

use super::seats::{Link, Presence, Seats};
use super::{Session, plus};
use crate::api::{ArenaEvent, Output};

/// What a waiting request asked for.
pub(crate) enum PKind {
    Propose,
    Ready { attempt: AttemptId },
    Cancel,
    Unready,
}

/// What a queued operation sends once the request it takes back was accepted.
pub(crate) enum ThenKind {
    /// Cancels the attempt that the waiting proposal (or the picker's `Ready(true)`) made.
    Cancel,
    /// Takes back the acceptance of the named attempt: the one the waiting `Ready(true)` is
    /// about. The attempt is the one the player named, not one worked out from what waits.
    Unready { attempt: AttemptId },
}

/// A cancel pressed while the request it takes back still waits for its answer.
pub(crate) struct Then {
    pub bmz_req: u64,
    pub kind: ThenKind,
}

/// The one request sent to the host that has no answer yet.
pub(crate) struct Pending {
    /// The request id of the local player application.
    pub bmz_req: u64,
    /// The request id this session sent to the host.
    pub req: u64,
    pub kind: PKind,
    pub message: PeerMessage,
    /// When to ask for the state; none once asked.
    pub deadline: Option<Instant>,
    pub then: Option<Then>,
    /// A cancel sent behind a refused `Ready(true)`: when the host no longer has the attempt
    /// (`WrongAttempt`), there is nothing left to take back and the cancel succeeded.
    pub gone_is_ok: bool,
}

/// How a waiting request ended.
pub(crate) enum Fate {
    /// The host's `ActionResult`.
    Answered { ok: bool, error: Option<ErrorCode>, attempt_id: Option<AttemptId> },
    /// The host gave no answer (this device's link dropped, or the `Sync` ran out).
    Unknown(ErrorCode),
}

/// A `Sync` that waits for its `SyncDone`.
#[derive(Clone, Copy)]
pub(crate) struct SyncWait {
    pub id: u64,
    /// The request the `Sync` names.
    pub named: Option<u64>,
    pub deadline: Instant,
    /// How many times the `Sync` was sent again because its `State` did not come.
    pub retries: u8,
}

/// Most times a `Sync` is sent again because the `State` of its answer is missing. After that the
/// wait runs to its deadline, which ends in a reconnection (a relay that loses a `State` after
/// the `Sync` before it answers on the same connection is outside what it promises).
const SYNC_RETRIES: u8 = 2;

pub(crate) struct Mirror {
    /// The last `State` taken.
    pub room: RoomState,
    next_req: u64,
    pub pending: Option<Pending>,
    /// The latest `Sync` sent, until its `SyncDone` comes.
    pub sync: Option<SyncWait>,
    next_sync: u64,
    queried: Option<AttemptId>,
    /// Attempts this device saw in progress (a `State` with the attempt and no outcome yet), the
    /// latest few. A device that only sees an attempt already decided did not take part in it.
    seen_live: Vec<AttemptId>,
}

impl Mirror {
    pub fn new(request_base: u64, seats: &Seats, host: Seat) -> Self {
        let room = RoomState {
            session_id: SessionId::default(),
            host_seq: 0,
            host,
            settings: RoomSettings::default(),
            rules: RoomRules::default(),
            round: 1,
            picker: host,
            phase: Phase::Idle,
            attempt: None,
            seats: Vec::new(),
            scores: Vec::new(),
            draws: 0,
            history: Vec::new(),
            last_settled: None,
            notice: None,
        };
        let _ = seats;
        Self {
            room,
            next_req: request_base,
            pending: None,
            sync: None,
            next_sync: 0,
            queried: None,
            seen_live: Vec::new(),
        }
    }

    pub fn take_request_id(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    /// A request waits for its answer: the decision it makes or takes back stays in force until
    /// the host answers.
    pub fn pending_decision(&self) -> bool {
        self.pending.is_some()
    }

    /// A cancel (or an acceptance taken back) is on its way or queued.
    pub fn pending_cancel(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| matches!(p.kind, PKind::Cancel | PKind::Unready) || p.then.is_some())
    }
}

impl Session {
    fn host_up(&self) -> bool {
        self.link_is_up()
            && self
                .seats
                .get(&self.host_seat)
                .is_some_and(|e| matches!(e.presence, Presence::Up { .. }))
    }

    pub(crate) fn link_is_up(&self) -> bool {
        matches!(self.link, Link::Up { .. })
    }

    pub(crate) fn mirror_deadlines(&self) -> Vec<Instant> {
        let mut all = Vec::new();
        if self.is_host() || !self.host_up() {
            return all;
        }
        all.extend(self.mirror.pending.as_ref().and_then(|p| p.deadline));
        all.extend(self.mirror.sync.map(|wait| wait.deadline));
        all
    }

    pub(crate) fn mirror_time(&mut self) {
        if self.is_host() || !self.host_up() {
            return;
        }
        let now = self.now;
        if self.mirror.pending.as_ref().is_some_and(|p| p.deadline.is_some_and(|d| now >= d)) {
            self.request_sync();
        }
        if self.mirror.sync.is_some_and(|wait| now >= wait.deadline) {
            self.mirror.sync = None;
            if let Some(pending) = self.mirror.pending.take() {
                self.resolve_pending(pending, Fate::Unknown(ErrorCode::Timeout));
            }
            self.out.push(Output::Disconnect { reason: ErrorCode::Timeout });
        }
    }

    /// Asks the host for its state, what it still owes this seat and the outcome of the request
    /// that waits for an answer.
    pub(crate) fn request_sync(&mut self) {
        let deadline = plus(self.now, self.cfg.timeouts.resync);
        self.send_sync(deadline, 0);
    }

    fn send_sync(&mut self, deadline: Instant, retries: u8) {
        if self.is_host() || !self.link_is_up() {
            return;
        }
        self.mirror.next_sync += 1;
        let id = self.mirror.next_sync;
        let named = self.mirror.pending.as_ref().map(|p| p.req);
        self.relay(Recipient::Seat(self.host_seat), PeerMessage::Sync { id, request_id: named });
        self.mirror.sync = Some(SyncWait { id, named, deadline, retries });
        if let Some(pending) = self.mirror.pending.as_mut() {
            pending.deadline = None;
        }
    }

    pub(crate) fn mirror_link_down(&mut self) {
        self.mirror.sync = None;
        if let Some(pending) = self.mirror.pending.take() {
            self.resolve_pending(pending, Fate::Unknown(ErrorCode::Disconnected));
        }
    }

    /// The connection (ours or the host's) is back: what was lost on the way is sent again, from
    /// the state.
    pub(crate) fn resend_after_reconnect(&mut self) {
        if self.is_host() || !self.link_is_up() {
            return;
        }
        let host = Recipient::Seat(self.host_seat);
        let status = self.my_status;
        // The host learns what this device can do from its `Hello`, which was lost if the device
        // entered while the host (or itself) was cut.
        let hello = self.hello_message();
        self.relay(host, hello);
        // The status is always sent again: what was sent while the host's link was cut (or
        // while this one was) did not arrive, whatever `status_sent` says.
        if self.status_given {
            self.status_sent = Some(status);
            self.relay(
                host,
                PeerMessage::Status {
                    scene: status.scene,
                    can_start: status.can_start,
                    reason: status.reason,
                    extras: status.extras,
                },
            );
        }
        let now = self.now;
        let action = self.cfg.timeouts.action;
        if let Some(pending) = self.mirror.pending.as_mut() {
            let message = pending.message.clone();
            pending.deadline = Some(plus(now, action));
            self.relay(host, message);
        }
        for (id, body, to_all) in self.local.report() {
            let message = PeerMessage::Attempt { attempt_id: id, body };
            self.relay(if to_all { Recipient::All } else { host }, message);
        }
        self.request_sync();
    }

    /// A `State`, `ActionResult` or `Beat` of the host.
    pub(crate) fn mirror_on_message(&mut self, message: PeerMessage) {
        if self.is_host() {
            return;
        }
        match message {
            PeerMessage::State(state) => self.mirror_on_state(state),
            PeerMessage::ActionResult { request_id, ok, error, host_seq, attempt_id } => {
                self.mirror_on_action_result(request_id, ok, error, host_seq, attempt_id);
            }
            PeerMessage::SyncDone { id, host_seq } => self.mirror_on_sync_done(id, host_seq),
            PeerMessage::Beat { host_seq } => {
                if host_seq > self.mirror.room.host_seq {
                    if self.mirror.sync.is_none() {
                        self.request_sync();
                    }
                } else {
                    self.recheck_after_beat();
                }
            }
            _ => {}
        }
    }

    /// The host's view of this seat is not what this device is: send the difference again.
    fn recheck_after_beat(&mut self) {
        if !self.link_is_up() {
            return;
        }
        let host = Recipient::Seat(self.host_seat);
        let status = self.my_status;
        let view = self.mirror.room.seats.iter().find(|v| v.seat == self.my_seat).cloned();
        let Some(view) = view else { return };
        if self.status_given
            && (view.scene != status.scene
                || view.can_start != status.can_start
                || view.busy != status.reason
                || view.extras != status.extras)
        {
            self.relay(
                host,
                PeerMessage::Status {
                    scene: status.scene,
                    can_start: status.can_start,
                    reason: status.reason,
                    extras: status.extras,
                },
            );
            return;
        }
        if !view.caps_ok {
            let hello = self.hello_message();
            self.relay(host, hello);
            return;
        }
        // The room still waits for a start this device gave up (its `StartFailed` was lost).
        if let Some(attempt) = self.mirror.room.attempt.as_ref()
            && self.mirror.room.phase == Phase::Starting
            && attempt.attempt_id <= self.floor
            && self.local.attempt_id() != Some(attempt.attempt_id)
            && self.failed_at.is_none_or(|(id, at)| {
                id != attempt.attempt_id
                    || self.now.saturating_duration_since(at) >= std::time::Duration::from_secs(1)
            })
            && matches!(
                view.start,
                Some(
                    SeatStart::PrepareWait
                        | SeatStart::Prepared
                        | SeatStart::Loading
                        | SeatStart::Held
                )
            )
            && let Some(stage) = attempt.stage
        {
            let body = AttemptBody::StartFailed { stage, error: ErrorCode::Failed };
            self.relay(host, PeerMessage::Attempt { attempt_id: attempt.attempt_id, body });
            return;
        }
        let behind = match &self.local {
            super::local::LocalPlay::Reserved { .. } => view.start == Some(SeatStart::PrepareWait),
            super::local::LocalPlay::Held { .. } => view.start == Some(SeatStart::Loading),
            super::local::LocalPlay::Playing { .. } => {
                // A result the host can never take is not asked for again (it was sent once).
                // Before the play ends there is no result to ask about: only a lost `Started` is
                // sent again.
                view.start != Some(SeatStart::Started)
                    || (view.result.is_none()
                        && self.local.has_ended()
                        && self.local.result_is_takeable())
            }
            _ => false,
        };
        if behind {
            for (id, body, to_all) in self.local.report() {
                let message = PeerMessage::Attempt { attempt_id: id, body };
                self.relay(if to_all { Recipient::All } else { host }, message);
            }
        }
    }

    /// A `State` is taken when it is newer. It never answers a waiting request: only the host's
    /// `ActionResult` does.
    fn mirror_on_state(&mut self, state: RoomState) {
        let first = self.mirror.room.host_seq == 0 && state.host_seq > 0;
        if first || state.host_seq > self.mirror.room.host_seq {
            self.adopt_state(state);
            self.recheck_status();
        }
    }

    /// The last message of the answer to a `Sync`.
    fn mirror_on_sync_done(&mut self, id: u64, host_seq: u64) {
        let Some(wait) = self.mirror.sync else { return };
        if wait.id != id {
            // The answer to an earlier `Sync`.
            return;
        }
        if host_seq > self.mirror.room.host_seq {
            // The `State` of the answer did not arrive: ask again, within the first deadline.
            if wait.retries < SYNC_RETRIES {
                self.send_sync(wait.deadline, wait.retries + 1);
            }
            return;
        }
        self.mirror.sync = None;
        // The host answers the request a `Sync` names; an unanswered one is a broken promise.
        if self.mirror.pending.as_ref().is_some_and(|p| Some(p.req) == wait.named)
            && let Some(pending) = self.mirror.pending.take()
        {
            self.resolve_pending(pending, Fate::Unknown(ErrorCode::Timeout));
        }
    }

    /// The host's view of this seat's screen is not what this device sent (a `Status` was lost).
    fn recheck_status(&mut self) {
        let Some(sent) = self.status_sent else { return };
        let Some(view) = self.mirror.room.seats.iter().find(|v| v.seat == self.my_seat) else {
            return;
        };
        if view.scene != sent.scene
            || view.can_start != sent.can_start
            || view.busy != sent.reason
            || view.extras != sent.extras
        {
            self.relay(
                Recipient::Seat(self.host_seat),
                PeerMessage::Status {
                    scene: sent.scene,
                    can_start: sent.can_start,
                    reason: sent.reason,
                    extras: sent.extras,
                },
            );
        }
    }

    /// Whether this device saw the attempt in progress (see `seen_live`).
    pub(crate) fn saw_live(&self, id: AttemptId) -> bool {
        self.mirror.seen_live.contains(&id)
    }

    fn adopt_state(&mut self, state: RoomState) {
        // What the state says about attempts that are over.
        let local = self.local.attempt_id();
        let raise = match &state.attempt {
            None => local,
            Some(a) => {
                let over = matches!(state.phase, Phase::Aborting | Phase::Finished | Phase::Idle)
                    || a.outcome.is_some();
                if over {
                    Some(a.attempt_id)
                } else {
                    Some(AttemptId(a.attempt_id.0.saturating_sub(1)))
                }
            }
        };
        let eligible = state.seats.iter().any(|v| {
            v.seat == self.my_seat && v.link == bmz_arena_proto::SeatLink::Connected && v.caps_ok
        });
        let query = state
            .attempt
            .as_ref()
            .filter(|a| state.phase == Phase::Proposed && self.mirror.queried != Some(a.attempt_id))
            .filter(|_| eligible)
            .map(|a| (a.attempt_id, a.chart.clone()));
        if let Some(a) = state.attempt.as_ref().filter(|a| a.outcome.is_none())
            && !self.mirror.seen_live.contains(&a.attempt_id)
        {
            self.mirror.seen_live.push(a.attempt_id);
            if self.mirror.seen_live.len() > 16 {
                self.mirror.seen_live.remove(0);
            }
        }
        // An attempt this device took part in and that the host shows as released is kept until
        // its round is given, also when this device is cut before the `Release` and the room
        // moves on before the `Settled` comes: a room that closes then gives it (Review 5,
        // point 3).
        if let Some(a) = state.attempt.as_ref()
            && a.outcome.is_none()
            && (a.stage == Some(bmz_arena_proto::StartStage::Released)
                || state.phase == Phase::Playing)
            && !self.settled.contains(a.attempt_id)
            && self.took_part(a)
        {
            self.note_released(a.attempt_id, a.participants.clone());
        }
        self.mirror.room = state;
        if let Some((attempt_id, chart)) = query {
            self.mirror.queried = Some(attempt_id);
            self.event(ArenaEvent::QueryChart { attempt_id, chart });
        }
        if let Some(raise) = raise {
            self.raise_floor(raise);
        }
    }

    fn mirror_on_action_result(
        &mut self,
        request_id: u64,
        ok: bool,
        error: Option<ErrorCode>,
        host_seq: u64,
        attempt_id: Option<AttemptId>,
    ) {
        if self.mirror.pending.as_ref().is_none_or(|p| p.req != request_id) {
            return;
        }
        let ahead = host_seq > self.mirror.room.host_seq;
        if let Some(pending) = self.mirror.pending.take() {
            self.resolve_pending(pending, Fate::Answered { ok, error, attempt_id });
        }
        if ahead {
            // The answer is about a state this device has not seen: ask for it.
            self.request_sync();
        }
    }

    /// Gives the player application the answer of a waiting request and sends the cancel queued
    /// behind it when there may be something to take back:
    ///
    /// - a proposal that was accepted (a refused one made nothing, so the cancel succeeded);
    /// - a `Ready(true)`, accepted or refused: the refusal does not touch the proposal, nor an
    ///   acceptance given before, and the start may go on. The host's answer to the cancel is
    ///   the result.
    ///
    /// The success of a request is only what the host answered. When no answer is known the
    /// request fails, and so does a cancel queued behind it: the decision it would take back may
    /// still be taken.
    pub(crate) fn resolve_pending(&mut self, mut pending: Pending, fate: Fate) {
        let (ok, error, answered) = match &fate {
            Fate::Answered { ok, error, attempt_id } => (*ok, *error, *attempt_id),
            Fate::Unknown(code) => (false, Some(*code), None),
        };
        // The attempt a queued cancel is about.
        let target = match &pending.kind {
            PKind::Propose => answered.filter(|_| ok),
            PKind::Ready { attempt } => Some(*attempt),
            _ => None,
        };
        let then = pending.then.take();
        let (ok, error) = match error {
            Some(ErrorCode::WrongAttempt) if pending.gone_is_ok => (true, None),
            _ => (ok, error),
        };
        self.emit_result(pending.bmz_req, ok, error);
        let Some(then) = then else { return };
        if let Fate::Unknown(code) = fate {
            self.emit_result(then.bmz_req, false, Some(code));
            return;
        }
        let Some(target) = target else {
            // The host refused the proposal: the decision it would take back was never made. (An
            // accepted one without its attempt cannot be named: it may still start.)
            self.emit_result(then.bmz_req, !ok, ok.then_some(ErrorCode::WrongAttempt));
            return;
        };
        let req = self.mirror.take_request_id();
        let (attempt, body, kind) = match then.kind {
            ThenKind::Unready { attempt } => (
                attempt,
                AttemptBody::Ready { request_id: req, ready: false, options: None },
                PKind::Unready,
            ),
            ThenKind::Cancel => (target, AttemptBody::Cancel { request_id: req }, PKind::Cancel),
        };
        let message = PeerMessage::Attempt { attempt_id: attempt, body };
        self.relay(Recipient::Seat(self.host_seat), message.clone());
        self.mirror.pending = Some(Pending {
            bmz_req: then.bmz_req,
            req,
            kind,
            message,
            deadline: Some(plus(self.now, self.cfg.timeouts.action)),
            then: None,
            gone_is_ok: !ok,
        });
    }
}
