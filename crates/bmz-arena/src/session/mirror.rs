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
    Propose { sha: String },
    Ready { attempt: AttemptId },
    Cancel { attempt: AttemptId },
    Unready { attempt: AttemptId },
}

/// A cancel pressed while the request it takes back still waits for its answer.
pub(crate) struct Then {
    pub bmz_req: u64,
    /// `Ready(false)` rather than `Cancel`.
    pub unready: bool,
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
    /// A `Sync` was sent: the next `State` settles the request.
    pub synced: bool,
    pub then: Option<Then>,
}

pub(crate) struct Mirror {
    /// The last `State` taken.
    pub room: RoomState,
    next_req: u64,
    pub pending: Option<Pending>,
    /// A `Sync` was sent and the state is awaited until this time.
    pub sync: Option<Instant>,
    queried: Option<AttemptId>,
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
            notice: None,
        };
        let _ = seats;
        Self { room, next_req: request_base, pending: None, sync: None, queried: None }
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
        self.pending.as_ref().is_some_and(|p| {
            matches!(p.kind, PKind::Cancel { .. } | PKind::Unready { .. }) || p.then.is_some()
        })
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
        all.extend(self.mirror.sync);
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
        if self.mirror.sync.is_some_and(|d| now >= d) {
            self.mirror.sync = None;
            if let Some(pending) = self.mirror.pending.take() {
                self.resolve_pending(pending, false, Some(ErrorCode::Timeout));
            }
            self.out.push(Output::Disconnect { reason: ErrorCode::Timeout });
        }
    }

    /// Asks the host for its state and what it still owes this seat.
    pub(crate) fn request_sync(&mut self) {
        if self.is_host() || !self.link_is_up() {
            return;
        }
        self.relay(Recipient::Seat(self.host_seat), PeerMessage::Sync);
        self.mirror.sync = Some(plus(self.now, self.cfg.timeouts.resync));
        if let Some(pending) = self.mirror.pending.as_mut() {
            pending.synced = true;
            pending.deadline = None;
        }
    }

    pub(crate) fn mirror_link_down(&mut self) {
        self.mirror.sync = None;
        if let Some(pending) = self.mirror.pending.take() {
            self.resolve_pending(pending, false, Some(ErrorCode::Disconnected));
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
        if self.status_sent != Some(status) && self.status_given {
            self.status_sent = Some(status);
            self.relay(
                host,
                PeerMessage::Status {
                    scene: status.scene,
                    can_start: status.can_start,
                    reason: status.reason,
                },
            );
        }
        let now = self.now;
        let action = self.cfg.timeouts.action;
        if let Some(pending) = self.mirror.pending.as_mut() {
            let message = pending.message.clone();
            pending.synced = false;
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
            PeerMessage::ActionResult { request_id, ok, error, host_seq } => {
                self.mirror_on_action_result(request_id, ok, error, host_seq);
            }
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
                || view.busy != status.reason)
        {
            self.relay(
                host,
                PeerMessage::Status {
                    scene: status.scene,
                    can_start: status.can_start,
                    reason: status.reason,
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
                view.start != Some(SeatStart::Started) || view.result.is_none()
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

    fn mirror_on_state(&mut self, state: RoomState) {
        let asked = self.mirror.sync.is_some();
        let first = self.mirror.room.host_seq == 0 && state.host_seq > 0;
        let newer = first || state.host_seq > self.mirror.room.host_seq;
        let same = state.host_seq == self.mirror.room.host_seq;
        if !newer && !(asked && same) {
            return;
        }
        if newer {
            self.adopt_state(state);
            self.recheck_status();
        }
        self.mirror.sync = None;
        if self.mirror.pending.as_ref().is_some_and(|p| p.synced) {
            self.settle_synced();
        }
    }

    /// The host's view of this seat's screen is not what this device sent (a `Status` was lost).
    fn recheck_status(&mut self) {
        let Some(sent) = self.status_sent else { return };
        let Some(view) = self.mirror.room.seats.iter().find(|v| v.seat == self.my_seat) else {
            return;
        };
        if view.scene != sent.scene || view.can_start != sent.can_start || view.busy != sent.reason
        {
            self.relay(
                Recipient::Seat(self.host_seat),
                PeerMessage::Status {
                    scene: sent.scene,
                    can_start: sent.can_start,
                    reason: sent.reason,
                },
            );
        }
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
    ) {
        if self.mirror.pending.as_ref().is_none_or(|p| p.req != request_id) {
            return;
        }
        let ahead = host_seq > self.mirror.room.host_seq;
        if let Some(pending) = self.mirror.pending.take() {
            self.resolve_pending(pending, ok, error);
        }
        if ahead {
            // The answer is about a state this device has not seen: ask for it.
            self.request_sync();
        }
    }

    /// Gives the player application the answer of a waiting request and sends the queued cancel
    /// when the request it takes back was accepted.
    pub(crate) fn resolve_pending(
        &mut self,
        mut pending: Pending,
        ok: bool,
        error: Option<ErrorCode>,
    ) {
        let decision = matches!(pending.kind, PKind::Propose { .. } | PKind::Ready { .. });
        let accepted_attempt = match &pending.kind {
            PKind::Propose { sha } => self
                .mirror
                .room
                .attempt
                .as_ref()
                .filter(|a| {
                    a.chart.sha256 == *sha
                        && self.mirror.room.picker == self.my_seat
                        && a.outcome.is_none()
                })
                .map(|a| a.attempt_id),
            PKind::Ready { attempt } => Some(*attempt),
            _ => None,
        };
        let then = pending.then.take();
        self.emit_result(pending.bmz_req, ok, error);
        let Some(then) = then else { return };
        match accepted_attempt {
            Some(attempt) if decision && ok => {
                let req = self.mirror.take_request_id();
                let body = if then.unready {
                    AttemptBody::Ready { request_id: req, ready: false, options: None }
                } else {
                    AttemptBody::Cancel { request_id: req }
                };
                let message = PeerMessage::Attempt { attempt_id: attempt, body };
                self.relay(Recipient::Seat(self.host_seat), message.clone());
                let kind = if then.unready {
                    PKind::Unready { attempt }
                } else {
                    PKind::Cancel { attempt }
                };
                self.mirror.pending = Some(Pending {
                    bmz_req: then.bmz_req,
                    req,
                    kind,
                    message,
                    deadline: Some(plus(self.now, self.cfg.timeouts.action)),
                    synced: false,
                    then: None,
                });
            }
            _ => {
                // The decision it would take back was never made: nothing to cancel.
                self.emit_result(then.bmz_req, true, None);
            }
        }
    }

    /// A `State` came after a `Sync`: settles the waiting request by what the state shows.
    fn settle_synced(&mut self) {
        let Some(pending) = self.mirror.pending.take() else { return };
        let room = &self.mirror.room;
        let attempt = room.attempt.as_ref();
        let my_ready = room.seats.iter().any(|v| v.seat == self.my_seat && v.ready);
        let visible = match &pending.kind {
            PKind::Propose { sha } => attempt.is_some_and(|a| {
                a.chart.sha256 == *sha && room.picker == self.my_seat && a.outcome.is_none()
            }),
            PKind::Ready { attempt: id } => attempt.is_some_and(|a| {
                a.attempt_id == *id
                    && (my_ready
                        || matches!(
                            room.phase,
                            Phase::Starting | Phase::Aborting | Phase::Playing | Phase::Finished
                        ))
            }),
            PKind::Cancel { attempt: id } => attempt.is_none_or(|a| a.attempt_id != *id),
            PKind::Unready { attempt: id } => {
                attempt.is_none_or(|a| a.attempt_id != *id) || !my_ready
            }
        };
        if visible {
            self.resolve_pending(pending, true, None);
        } else {
            self.resolve_pending(pending, false, Some(ErrorCode::Timeout));
        }
    }
}
