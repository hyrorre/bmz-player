//! A member's side: the requests waiting for the host's answer, the adoption of the host's
//! `State`, and the resynchronisation after a lost message or a dropped connection.

use std::time::Instant;

use bmz_arena_proto::{AttemptId, ErrorCode, PeerMessage, Phase, RoomState};

use super::{Session, plus};
use crate::api::{ArenaEvent, CloseReason, Output, Recipient};

/// What a waiting request asked for.
pub(crate) enum PKind {
    Propose { sha: String },
    Ready { attempt: AttemptId },
    Cancel { attempt: AttemptId },
    Unready { attempt: AttemptId },
}

/// The one request sent to the host that has no answer yet.
pub(crate) struct Pending {
    /// The request id of the local player application.
    pub bmz_req: u64,
    /// The request id this session sent to the host.
    pub req: u64,
    pub kind: PKind,
    pub deadline: Instant,
    /// A `Sync` was sent: the next `State` settles the request.
    pub synced: bool,
}

/// A cancel pressed while the request it takes back still waits for its answer.
pub(crate) struct Queued {
    pub bmz_req: u64,
    /// `Ready(false)` rather than `Cancel`.
    pub unready: bool,
}

#[derive(Default)]
pub(crate) struct MemberSide {
    next_req: u64,
    pub pending: Option<Pending>,
    pub queued: Option<Queued>,
    /// Resumed, `Sync` sent, no `State` yet.
    pub awaiting_sync: bool,
    pub host_resume_dl: Option<Instant>,
    pub queried: Option<AttemptId>,
    /// An answer whose `host_seq` is ahead of the state this device has: it waits for the state.
    pub early: Option<EarlyResult>,
    /// The `(epoch, session_id)` the host's last `Beat` announced when this device was behind: a
    /// `State` of another start of the host is taken only when it is this one.
    pub expected: Option<(u64, bmz_arena_proto::SessionId)>,
    /// The `epoch`s of hosts this device took a state from before; a state of one of them is
    /// never taken again.
    pub seen_epochs: Vec<u64>,
    /// Since when the host is away (told by the relay, or since this device lost its own link).
    pub host_away_since: Option<Instant>,
    /// The relay told this device that the host's link dropped.
    pub host_notified: bool,
    /// This device's own link dropped while the host was away.
    pub own_dropped: bool,
    /// Since when this device's own link is down.
    pub own_down_since: Option<Instant>,
    /// Set by a `Beat` of an `epoch` this device left: it counts as the live host only when a
    /// later `Beat` of it comes (a dead host sends no more).
    pub revive: Option<(u64, Instant)>,
    /// After a resumption: a state of an unannounced start that came once. It is taken when the
    /// host sends it again after a `resync` (a dead host's late state does not repeat).
    pub candidate: Option<(u64, Instant)>,
    /// `Sync`s sent after a resumption that were not answered.
    pub next_sync: Option<Instant>,
}

pub(crate) struct EarlyResult {
    pub request_id: u64,
    pub ok: bool,
    pub error: Option<ErrorCode>,
    pub host_seq: u64,
}

impl MemberSide {
    /// A member's request ids start at a value of its own start, so that the host's log of an
    /// earlier application of the seat (ids from 1) never holds an equal id (design section 7:
    /// ids are per connection; an answer from before a reconnection is not taken).
    pub(crate) fn starting(start_epoch: u64) -> Self {
        MemberSide { next_req: start_epoch & 0x0000_FFFF_FFFF_0000, ..Default::default() }
    }

    pub fn take_request_id(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }
}

impl Session {
    /// A message of the host (or of this device's own host logic).
    pub(crate) fn member_on_host_message(&mut self, message: PeerMessage) {
        match message {
            PeerMessage::State(state) => {
                if !self.is_host() {
                    self.member_on_state(state);
                }
            }
            PeerMessage::ActionResult { request_id, ok, error, host_seq } => {
                if !self.is_host() {
                    self.member_on_action_result(request_id, ok, error, host_seq);
                }
            }
            PeerMessage::Beat { host_seq, session_id, epoch } => {
                let behind = host_seq > self.room.host_seq
                    || session_id != self.room.session_id
                    || epoch != self.room.epoch;
                if behind
                    && !self.is_host()
                    && epoch != self.room.epoch
                    && self.beat_of_left_start(epoch)
                {
                    return;
                }
                if !self.is_host() && !behind && !self.reconnecting && !self.mem.awaiting_sync {
                    // A `Status` that was lost shows as a difference between the host's view of
                    // this seat and what this device sent.
                    self.recheck_status();
                    // So does a lost `Hello`: the host still takes this seat for one without caps.
                    if self.seat(self.my_seat).is_some_and(|v| !v.caps_ok) {
                        let hello = self.hello_message();
                        self.out.push(Output::Send {
                            to: Recipient::Seat(self.host_seat),
                            message: Box::new(hello),
                        });
                    }
                }
                if !self.is_host() && behind {
                    self.mem.expected = Some((epoch, session_id));
                }
                let link_up = !self.reconnecting || self.mem.awaiting_sync;
                if !self.is_host() && behind && link_up {
                    self.out.push(Output::Send {
                        to: Recipient::Seat(self.host_seat),
                        message: Box::new(PeerMessage::Sync),
                    });
                }
            }
            PeerMessage::Prepare { attempt_id, sha256, players, seed, bms_random_seed, .. } => {
                self.local_on_prepare(attempt_id, sha256, &players, seed, bms_random_seed);
            }
            PeerMessage::Load { attempt_id } => self.local_on_load(attempt_id),
            PeerMessage::Release { attempt_id, lead_ms } => {
                self.local_on_release(attempt_id, lead_ms);
            }
            PeerMessage::Abort { attempt_id, reason } => self.local_on_abort(attempt_id, reason),
            PeerMessage::Ping { id } if !self.is_host() => self.report(PeerMessage::Pong { id }),
            _ => {}
        }
    }

    /// A `Beat` of a start this device has left: true when it is ignored. It is taken for the live
    /// host only when a second one comes after at least a heartbeat (a dead host sends none).
    fn beat_of_left_start(&mut self, epoch: u64) -> bool {
        if !self.mem.seen_epochs.contains(&epoch) {
            return false;
        }
        let hb = self.cfg.timeouts.heartbeat;
        match self.mem.revive {
            Some((e, first)) if e == epoch => {
                if self.now >= plus(first, hb) {
                    self.mem.seen_epochs.retain(|e| *e != epoch);
                    self.mem.revive = None;
                    return false;
                }
            }
            _ => self.mem.revive = Some((epoch, self.now)),
        }
        true
    }

    /// Whether a state of an unannounced start has come twice, a `resync` apart.
    fn confirmed(&mut self, epoch: u64) -> bool {
        let resync = self.cfg.timeouts.resync;
        match self.mem.candidate {
            Some((e, first)) if e == epoch => self.now >= plus(first, resync),
            _ => {
                self.mem.candidate = Some((epoch, self.now));
                false
            }
        }
    }

    pub(crate) fn member_request_sync(&mut self) {
        self.out.push(Output::Send {
            to: Recipient::Seat(self.host_seat),
            message: Box::new(PeerMessage::Sync),
        });
        let resync = self.cfg.timeouts.resync;
        let now = self.now;
        if let Some(pending) = self.mem.pending.as_mut()
            && !pending.synced
        {
            pending.synced = true;
            pending.deadline = plus(now, resync);
        }
    }

    fn member_on_state(&mut self, state: RoomState) {
        let synced = self.mem.pending.as_ref().is_some_and(|p| p.synced) || self.mem.awaiting_sync;
        // Another start of the host (a restart): its `host_seq` counts from 0 again, so it is
        // taken whatever the number is; but only the one the last `Beat` announced, if any.
        // A state this device asked for (after a resumption, or the answer to a `Sync`) is taken as
        // it is; one that nobody asked for must be the one the last `Beat` announced.
        // The host's own `Beat` is the proof of which start is the live one, so a state it announced
        // is taken even when its `epoch` was seen before. A state nobody announced is taken only
        // for the first adoption, or as the answer to a `Sync` when no `Beat` said otherwise, and
        // never when it is of a start this device has left.
        let announced =
            self.mem.expected.as_ref().is_some_and(|(epoch, session)| {
                state.epoch == *epoch && state.session_id == *session
            });
        let other_start = state.epoch != self.room.epoch
            && !self.mem.seen_epochs.contains(&state.epoch)
            && (announced
                || self.room.epoch == 0
                || (self.mem.awaiting_sync && self.confirmed(state.epoch)));
        let same_start = state.epoch == self.room.epoch;
        let newer = other_start || (same_start && state.host_seq > self.room.host_seq);
        if !newer && !(same_start && state.host_seq == self.room.host_seq && synced) {
            if same_start && state.host_seq == self.room.host_seq {
                // The host's answer to a `Sync` shows nothing new: a failure it still does not
                // know of is sent again.
                self.local_on_state();
            }
            return;
        }
        if newer {
            let restarted = other_start && self.room.epoch != 0;
            let unfinished = self.room.attempt.clone().filter(|a| a.outcome.is_none());
            if restarted {
                let old = self.room.epoch;
                self.mem.seen_epochs.push(old);
                if self.mem.seen_epochs.len() > 32 {
                    self.mem.seen_epochs.remove(0);
                }
            }
            self.mem.expected = None;
            self.mem.candidate = None;
            self.adopt_state(state);
            if restarted {
                self.member_forget_old_host(unfinished);
            }
            self.recheck_status();
            self.retry_early_prepare();
            self.local_on_state();
        }
        if self.mem.awaiting_sync {
            self.mem.awaiting_sync = false;
            self.reconnecting = false;
            self.after_resume();
        }
        if let Some(early) = self.mem.early.take() {
            if early.host_seq <= self.room.host_seq {
                self.member_on_action_result(
                    early.request_id,
                    early.ok,
                    early.error,
                    early.host_seq,
                );
            } else {
                self.mem.early = Some(early);
            }
        }
        if self.mem.pending.as_ref().is_some_and(|p| p.synced) {
            self.settle_synced();
        }
    }

    /// The host's view of this seat's screen is not what this device sent (a `Status` was lost):
    /// send it again.
    pub(crate) fn recheck_status(&mut self) {
        let Some(sent) = self.status_sent else { return };
        let Some(view) = self.seat(self.my_seat) else { return };
        if view.scene != sent.scene || view.can_start != sent.can_start || view.busy != sent.reason
        {
            self.report(PeerMessage::Status {
                scene: sent.scene,
                can_start: sent.can_start,
                reason: sent.reason,
            });
        }
    }

    fn adopt_state(&mut self, state: RoomState) {
        self.room = state;
        let eligible = self.seat(self.my_seat).is_some_and(Self::eligible);
        if let Some(attempt) = &self.room.attempt
            && self.room.phase == Phase::Proposed
            && self.mem.queried != Some(attempt.attempt_id)
            && eligible
        {
            self.mem.queried = Some(attempt.attempt_id);
            let (attempt_id, chart) = (attempt.attempt_id, attempt.chart.clone());
            self.event(ArenaEvent::QueryChart { attempt_id, chart });
        }
    }

    fn member_on_action_result(
        &mut self,
        request_id: u64,
        ok: bool,
        error: Option<ErrorCode>,
        host_seq: u64,
    ) {
        if self.mem.pending.as_ref().is_none_or(|p| p.req != request_id) {
            return;
        }
        if host_seq > self.room.host_seq {
            // The answer is about a state this device has not seen (a `State` was lost): ask for
            // it and settle the request with it.
            self.mem.early = Some(EarlyResult { request_id, ok, error, host_seq });
            self.member_request_sync();
            return;
        }
        if let Some(pending) = self.mem.pending.take() {
            self.resolve_pending(pending, ok, error);
        }
    }

    /// Gives the player application the answer of a waiting request and sends the queued cancel
    /// when the request it takes back was accepted.
    fn resolve_pending(&mut self, pending: Pending, ok: bool, error: Option<ErrorCode>) {
        let decision = matches!(pending.kind, PKind::Propose { .. } | PKind::Ready { .. });
        if decision {
            if ok {
                if let PKind::Propose { sha } = &pending.kind {
                    let mine = self
                        .room
                        .attempt
                        .as_ref()
                        .filter(|a| a.chart.sha256 == *sha && self.room.picker == self.my_seat);
                    self.locked_attempt = mine.map(|a| a.attempt_id);
                    if mine.is_none()
                        && self
                            .room
                            .attempt
                            .as_ref()
                            .is_none_or(|a| a.outcome.is_some() || a.chart.sha256 != *sha)
                    {
                        // The proposal is already gone in the state this answer belongs to.
                        self.locked = false;
                    }
                }
            } else {
                self.locked = false;
                self.locked_attempt = None;
            }
        } else if !ok {
            self.cancelling = false;
        }
        let accepted_attempt = match &pending.kind {
            PKind::Propose { .. } => self.locked_attempt,
            PKind::Ready { attempt } => Some(*attempt),
            _ => None,
        };
        self.emit_result(pending.bmz_req, ok, error);
        let Some(queued) = self.mem.queued.take() else { return };
        match accepted_attempt {
            Some(attempt) if decision && ok => {
                let req = self.mem.take_request_id();
                let message = if queued.unready {
                    PeerMessage::Ready {
                        request_id: req,
                        attempt_id: attempt,
                        ready: false,
                        options: None,
                    }
                } else {
                    PeerMessage::Cancel { request_id: req, attempt_id: attempt }
                };
                self.out.push(Output::Send {
                    to: Recipient::Seat(self.host_seat),
                    message: Box::new(message),
                });
                self.cancelling = true;
                let kind = if queued.unready {
                    PKind::Unready { attempt }
                } else {
                    PKind::Cancel { attempt }
                };
                self.mem.pending = Some(Pending {
                    bmz_req: queued.bmz_req,
                    req,
                    kind,
                    deadline: plus(self.now, self.cfg.timeouts.action),
                    synced: false,
                });
            }
            _ => {
                // The decision it would take back was never made: nothing to cancel.
                self.cancelling = false;
                self.emit_result(queued.bmz_req, true, None);
            }
        }
    }

    /// A `State` came after a `Sync`: settles the waiting request by what the state shows.
    fn settle_synced(&mut self) {
        let Some(pending) = self.mem.pending.take() else { return };
        let attempt = self.room.attempt.as_ref();
        let visible = match &pending.kind {
            PKind::Propose { sha } => attempt.is_some_and(|a| {
                a.chart.sha256 == *sha && self.room.picker == self.my_seat && a.outcome.is_none()
            }),
            PKind::Ready { attempt: id } => attempt.is_some_and(|a| {
                a.attempt_id == *id
                    && (self.my_ready()
                        || matches!(
                            self.room.phase,
                            Phase::Starting | Phase::Aborting | Phase::Playing | Phase::Finished
                        ))
            }),
            PKind::Cancel { attempt: id } => attempt.is_none_or(|a| a.attempt_id != *id),
            PKind::Unready { attempt: id } => {
                attempt.is_none_or(|a| a.attempt_id != *id) || !self.my_ready()
            }
        };
        if visible {
            self.resolve_pending(pending, true, None);
        } else {
            self.resolve_pending(pending, false, Some(ErrorCode::Timeout));
        }
    }

    // ---------------------------------------------------------------------------------------
    // Connection
    // ---------------------------------------------------------------------------------------

    /// This device's own link dropped (`own`), or the relay says the host's link dropped.
    pub(crate) fn member_on_connection_lost(&mut self, own: bool) {
        if own {
            self.mem.own_dropped = true;
        } else {
            self.mem.host_notified = true;
        }
        let was_reconnecting = self.reconnecting;
        self.reconnecting = true;
        self.mem.awaiting_sync = false;
        self.mem.next_sync = None;
        self.set_resume_deadline();
        if was_reconnecting {
            return;
        }
        if let Some(pending) = self.mem.pending.take() {
            self.locked = false;
            self.cancelling = false;
            self.locked_attempt = None;
            self.emit_result(pending.bmz_req, false, Some(ErrorCode::Disconnected));
        }
        if let Some(queued) = self.mem.queued.take() {
            self.cancelling = false;
            self.emit_result(queued.bmz_req, false, Some(ErrorCode::Disconnected));
        }
        self.local_connection_lost();
    }

    /// While this device's own link is down it cannot hear the host, so the wait for the host does
    /// not run and the link itself has a limit; otherwise the host has 30 s from its drop.
    fn set_resume_deadline(&mut self) {
        let now = self.now;
        if self.mem.own_dropped {
            let since = *self.mem.own_down_since.get_or_insert(now);
            self.mem.host_resume_dl = Some(plus(since, self.cfg.timeouts.own_link));
        } else {
            let since = *self.mem.host_away_since.get_or_insert(now);
            self.mem.host_resume_dl = Some(plus(since, self.cfg.timeouts.host_resume));
        }
    }

    /// `host_present`: the host is connected to the relay (it was reported back, or this device's
    /// own `ConnectionResumed` lists it).
    pub(crate) fn member_on_connection_resumed(&mut self, host_present: bool) {
        if !self.reconnecting && !self.mem.awaiting_sync {
            return;
        }
        if !host_present {
            // The host is still away: wait for it until 30 s after it dropped, not 30 s after this
            // device came back. When this device's own link was down in between it cannot know
            // whether the host came back and dropped again, so the 30 s count from now.
            if self.mem.own_dropped {
                // A new look at the host starts here: the relay says it is absent, and this device
                // watches it for 30 s with a link that holds (section 9, both links: void).
                self.mem.host_away_since = Some(self.now);
                self.mem.own_dropped = false;
                self.mem.own_down_since = None;
                self.mem.host_notified = true;
            }
            self.set_resume_deadline();
            return;
        }
        self.mem.awaiting_sync = true;
        self.mem.own_down_since = None;
        self.mem.own_dropped = false;
        self.mem.host_away_since = None;
        // The host is back: from now on it decides, this device does not void a round.
        self.mem.host_notified = false;
        // The host is back: its answer is asked for every `resync` until it comes, for as long
        // as the relay keeps a room for a host that is away.
        self.mem.next_sync = Some(plus(self.now, self.cfg.timeouts.resync));
        self.mem.host_resume_dl = Some(plus(self.now, self.cfg.timeouts.host_resume));
        let hello = self.hello_message();
        self.out
            .push(Output::Send { to: Recipient::Seat(self.host_seat), message: Box::new(hello) });
        // A screen change made while the link was down was never sent.
        if self.status_sent.is_some() {
            self.status_sent = None;
            self.cmd_status(self.my_status);
        }
        self.out.push(Output::Send {
            to: Recipient::Seat(self.host_seat),
            message: Box::new(PeerMessage::Sync),
        });
    }

    /// The host's `State` is adopted again after a resumption.
    fn after_resume(&mut self) {
        self.mem.host_resume_dl = None;
        self.mem.host_away_since = None;
        self.mem.host_notified = false;
        self.mem.own_dropped = false;
        self.mem.own_down_since = None;
        self.local_after_resume();
    }

    // ---------------------------------------------------------------------------------------
    // Deadlines
    // ---------------------------------------------------------------------------------------

    pub(crate) fn member_deadlines(&self) -> Vec<Instant> {
        let mut all = Vec::new();
        all.extend(self.mem.pending.as_ref().map(|p| p.deadline));
        all.extend(self.mem.host_resume_dl);
        if self.mem.awaiting_sync {
            all.extend(self.mem.next_sync);
        }
        all
    }

    pub(crate) fn member_timers(&mut self) {
        let now = self.now;
        if self.mem.pending.as_ref().is_some_and(|p| now >= p.deadline) {
            if self.mem.pending.as_ref().is_some_and(|p| !p.synced) {
                self.member_request_sync();
            } else if let Some(pending) = self.mem.pending.take() {
                // The state did not come either: this device cannot be synchronised.
                self.locked = false;
                self.cancelling = false;
                self.locked_attempt = None;
                self.local.block_until_end = self.current_attempt();
                self.resolve_pending(pending, false, Some(ErrorCode::Timeout));
                self.cancelling = false;
                self.reconnecting = true;
                self.mem.own_dropped = true;
                self.set_resume_deadline();
                self.out.push(Output::Disconnect { reason: ErrorCode::Timeout });
            }
        }
        if self.mem.awaiting_sync && self.mem.next_sync.is_some_and(|at| now >= at) {
            self.mem.next_sync = Some(plus(now, self.cfg.timeouts.resync));
            self.out.push(Output::Send {
                to: Recipient::Seat(self.host_seat),
                message: Box::new(PeerMessage::Sync),
            });
        }
        if self.mem.host_resume_dl.is_some_and(|dl| now >= dl) {
            {
                self.mem.host_resume_dl = None;
                // Section 9: a round the host did not decide is void when the host was reported
                // gone and this device's own link held; after an outage of its own link it is
                // left undecided (the host decides, and may have decided otherwise).
                let void = self.mem.host_notified && !self.mem.own_dropped;
                let reason = if self.mem.own_dropped {
                    CloseReason::OwnLinkLost
                } else {
                    CloseReason::HostLost
                };
                self.close_with(reason, void);
            }
        }
    }
}

impl Session {
    /// The host's application started again: what this device kept about the old one (attempt
    /// ids start from 1 again) is dropped, and the host is told who this device is.
    fn member_forget_old_host(&mut self, unfinished: Option<bmz_arena_proto::AttemptView>) {
        self.local_close();
        // A round the old host never decided is void here (section 9): the player is told.
        if let Some(attempt) = unfinished {
            let reason = bmz_arena_proto::AbortReason {
                code: ErrorCode::Disconnected,
                seat: None,
                stage: attempt.stage,
            };
            let outcome = bmz_arena_proto::Outcome::Void { reason };
            self.locked = false;
            self.locked_attempt = None;
            self.cancelling = false;
            self.event(ArenaEvent::RoundFinished { attempt_id: attempt.attempt_id, outcome });
            self.event(ArenaEvent::OpponentEnd);
        }
        self.mem.queried = None;
        self.mem.early = None;
        self.notified = None;
        self.local.finished.clear();
        self.local.last_aborted = None;
        self.local.early_prepare = None;
        self.local.last_failure = None;
        self.local.pending_failed = None;
        self.local.block_until_end = None;
        self.local.late_cancel = None;
        self.local.resend = None;
        self.local.end_resend = None;
        self.plays.reset();
        self.plays.attempt = self.current_attempt();
        if let Some(pending) = self.mem.pending.take() {
            self.locked = false;
            self.cancelling = false;
            self.locked_attempt = None;
            self.emit_result(pending.bmz_req, false, Some(ErrorCode::Disconnected));
        }
        if let Some(queued) = self.mem.queued.take() {
            self.cancelling = false;
            self.emit_result(queued.bmz_req, false, Some(ErrorCode::Disconnected));
        }
        if self.room.attempt.is_none() {
            self.locked = false;
            self.locked_attempt = None;
        }
        let hello = self.hello_message();
        self.out
            .push(Output::Send { to: Recipient::Seat(self.host_seat), message: Box::new(hello) });
        if self.status_sent.is_some() {
            self.status_sent = None;
            self.cmd_status(self.my_status);
        }
    }
}
