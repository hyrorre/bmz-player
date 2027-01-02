//! The local player's operations (validation, the request log, execution), the requests of
//! members on the host, and the host's return from a lost connection.

use std::time::Duration;

use bmz_arena_proto::{
    AttemptBody, AttemptId, ChartInfo, ErrorCode, Outcome, PeerMessage, Phase, PlayOptions,
    Recipient, RoomState, Score, Seat, StartStage,
};

use super::match_::{Ev, HostReturn, Req};
use super::mirror::{PKind, Pending, Then, ThenKind};
use super::release::{Shown, Turn, rotation};
use super::seats::{SeatEntry, SeatReq, SeatSet};
use super::{REQUEST_LOG, ReqRecord, Session, plus};
use crate::api::{Action, AllowedActions, PlayerStatus};

/// What to do with a validated operation.
pub(crate) enum Disposition {
    Direct,
    /// A cancel while the request it takes back still waits for its answer.
    Queue,
}

/// What decides whose turn it is, from the room a device shows (`Turn`).
pub(crate) fn turn_of(room: &RoomState) -> Turn {
    let outcome = (room.phase == Phase::Finished)
        .then(|| room.attempt.as_ref().and_then(|a| a.outcome.as_ref()))
        .flatten();
    let shown = match outcome {
        Some(Outcome::Decided { .. }) => Shown::Decided,
        Some(Outcome::Void { .. }) => Shown::Void,
        None => Shown::Open,
    };
    Turn {
        shown,
        settings: room.settings,
        round: room.round,
        picker: room.picker,
        attempt_picker: room.attempt.as_ref().and_then(|a| a.picker),
        host: room.host,
        seats: rotation(room.seats.iter().map(|v| (v.seat, v.link))),
    }
}

/// The picker and round number a proposal made now has: after a decided round the next ones.
pub(crate) fn proposal_plan(room: &RoomState) -> (Seat, u32) {
    let plan = turn_of(room).plan();
    (plan.picker, plan.round)
}

/// Why the room, as shown, no longer lets a player take its decision back (the host answers the
/// same). `cancel`: the picker's cancel, which also takes a proposal back before the seats have
/// the chart; otherwise a `Ready(false)`.
fn take_back_error(room: &RoomState, cancel: bool) -> Option<ErrorCode> {
    let stage = room.attempt.as_ref().and_then(|a| a.stage);
    match (room.phase, stage) {
        (Phase::Proposed, _) if cancel => None,
        (Phase::Confirm, _) | (Phase::Starting, None | Some(StartStage::Preparing)) => None,
        (Phase::Starting, Some(StartStage::Loading | StartStage::Released)) => {
            Some(ErrorCode::AlreadyLoading)
        }
        _ => Some(ErrorCode::WrongPhase),
    }
}

fn status_error(status: &PlayerStatus) -> Option<ErrorCode> {
    if status.scene != bmz_arena_proto::Scene::Select {
        Some(ErrorCode::NotInSelect)
    } else if !status.can_start {
        Some(status.reason.unwrap_or(ErrorCode::Busy))
    } else {
        None
    }
}

impl Session {
    pub(crate) fn allowed(
        &self,
        room: &RoomState,
        locked: bool,
        cancelling: bool,
    ) -> AllowedActions {
        let id = room.attempt.as_ref().map_or(AttemptId(0), |a| a.attempt_id);
        let check = |action: Action| self.precheck(room, locked, cancelling, &action).map(|_| ());
        AllowedActions {
            propose: check(Action::Propose {
                chart: ChartInfo::default(),
                options: PlayOptions::default(),
                ready: true,
            }),
            ready: check(Action::Ready { attempt_id: id, ready: true, options: None }),
            unready: check(Action::Ready { attempt_id: id, ready: false, options: None }),
            cancel: check(Action::Cancel { attempt_id: None }),
            next_round: check(Action::NextRound),
            set_rules: check(Action::SetRules {
                rules: Default::default(),
                require_same_layout: false,
            }),
            leave: check(Action::Leave),
        }
    }

    /// Validates an operation of the local player.
    pub(crate) fn precheck(
        &self,
        room: &RoomState,
        locked: bool,
        cancelling: bool,
        action: &Action,
    ) -> Result<Disposition, ErrorCode> {
        let is_leave = matches!(action, Action::Leave);
        let reconnecting = matches!(self.link, super::seats::Link::Down { .. });
        if !is_leave && (reconnecting || self.mirror.sync.is_some()) && !self.is_host() {
            return Err(ErrorCode::Disconnected);
        }
        if !is_leave && reconnecting {
            return Err(ErrorCode::Disconnected);
        }
        if self.leaving {
            return Err(ErrorCode::NotAllowed);
        }
        let busy_local = !matches!(
            self.local,
            super::local::LocalPlay::Idle | super::local::LocalPlay::Dropping { .. }
        );
        let decides = matches!(action, Action::Propose { .. } | Action::Ready { ready: true, .. });
        if decides && matches!(self.local, super::local::LocalPlay::Dropping { .. }) {
            return Err(ErrorCode::Busy);
        }
        if is_leave && (self.mirror.pending.is_some() || locked || cancelling || busy_local) {
            return Err(ErrorCode::Decided);
        }
        // A phase this version does not know: the room is only shown, and can be left.
        if !is_leave && room.phase == Phase::Unknown {
            return Err(ErrorCode::WrongPhase);
        }
        if !self.is_host()
            && let Some(pending) = &self.mirror.pending
        {
            // The room already shows the attempt an acceptance waits on past the point where it
            // can be taken back. (A room that shows another attempt, or none, says nothing about
            // what the waiting request did.)
            let too_late = |cancel: bool| match pending.kind {
                PKind::Ready { attempt }
                    if room.attempt.as_ref().is_some_and(|a| a.attempt_id == attempt) =>
                {
                    take_back_error(room, cancel)
                }
                _ => None,
            };
            let queueable = matches!(pending.kind, PKind::Propose | PKind::Ready { .. })
                && pending.then.is_none();
            return match action {
                Action::Cancel { attempt_id: None } if queueable => {
                    if room.picker != self.my_seat && !matches!(pending.kind, PKind::Propose) {
                        Err(ErrorCode::NotPicker)
                    } else {
                        too_late(true).map_or(Ok(Disposition::Queue), Err)
                    }
                }
                // A `Ready(false)` names the attempt it takes back. What waits for an answer
                // decides which attempt that can be: a proposal has no number yet, so no number
                // matches; an acceptance only matches the attempt it accepted. An older attempt
                // must not take back the acceptance of a newer one.
                Action::Ready { attempt_id, ready: false, .. } => match pending.kind {
                    PKind::Propose => Err(ErrorCode::WrongAttempt),
                    PKind::Ready { attempt } if attempt != *attempt_id => {
                        Err(ErrorCode::WrongAttempt)
                    }
                    // The picker cannot take its acceptance back (as without a waiting request).
                    PKind::Ready { .. } if queueable && room.picker == self.my_seat => {
                        Err(ErrorCode::NotAllowed)
                    }
                    PKind::Ready { .. } if queueable => {
                        too_late(false).map_or(Ok(Disposition::Queue), Err)
                    }
                    _ => Err(ErrorCode::Busy),
                },
                _ => Err(ErrorCode::Busy),
            };
        }
        let attempt = room.attempt.as_ref().map(|a| a.attempt_id);
        let mine = room.seats.iter().find(|v| v.seat == self.my_seat);
        match action {
            Action::Propose { .. } => {
                let (picker, _) = proposal_plan(room);
                if picker != self.my_seat {
                    return Err(ErrorCode::NotPicker);
                }
                if !matches!(room.phase, Phase::Idle | Phase::Finished) {
                    return Err(ErrorCode::WrongPhase);
                }
                if let Some(error) = status_error(&self.my_status) {
                    return Err(error);
                }
            }
            Action::Ready { attempt_id, ready: true, .. } => {
                if room.phase != Phase::Confirm {
                    return Err(ErrorCode::WrongPhase);
                }
                if attempt != Some(*attempt_id) {
                    return Err(ErrorCode::WrongAttempt);
                }
                if mine.and_then(|v| v.have) != Some(true) {
                    return Err(ErrorCode::ChartNotFound);
                }
                if let Some(error) = status_error(&self.my_status) {
                    return Err(error);
                }
            }
            Action::Ready { attempt_id, ready: false, .. } => {
                if attempt != Some(*attempt_id) {
                    return Err(ErrorCode::WrongAttempt);
                }
                if room.picker == self.my_seat {
                    return Err(ErrorCode::NotAllowed);
                }
                if let Some(error) = take_back_error(room, false) {
                    return Err(error);
                }
                if !locked {
                    return Err(ErrorCode::NotAllowed);
                }
            }
            Action::Cancel { attempt_id } => {
                if room.picker != self.my_seat {
                    return Err(ErrorCode::NotPicker);
                }
                match (attempt, attempt_id) {
                    (None, _) => return Err(ErrorCode::WrongAttempt),
                    (Some(current), Some(given)) if current != *given => {
                        return Err(ErrorCode::WrongAttempt);
                    }
                    _ => {}
                }
                if let Some(error) = take_back_error(room, true) {
                    return Err(error);
                }
                if !locked {
                    return Err(ErrorCode::NotAllowed);
                }
            }
            Action::SetRules { .. } => {
                if !self.is_host() {
                    return Err(ErrorCode::NotHost);
                }
                if locked
                    && matches!(
                        room.phase,
                        Phase::Idle | Phase::Finished | Phase::Proposed | Phase::Confirm
                    )
                {
                    return Err(ErrorCode::Decided);
                }
            }
            Action::SetSettings { .. } => {
                if !self.is_host() {
                    return Err(ErrorCode::NotHost);
                }
            }
            Action::NextRound => {
                if !self.is_host() {
                    return Err(ErrorCode::NotHost);
                }
                if room.phase != Phase::Finished {
                    return Err(ErrorCode::WrongPhase);
                }
            }
            Action::Leave => {
                if locked || cancelling || busy_local {
                    return Err(ErrorCode::Decided);
                }
            }
        }
        Ok(Disposition::Direct)
    }

    pub(crate) fn cmd_action(&mut self, request_id: u64, expected_revision: u64, action: Action) {
        if let Some(record) = self.req_log.iter().find(|r| r.id == request_id) {
            let same = record.action == action;
            let result = record.result;
            if same {
                if let Some((ok, error)) = result {
                    self.emit_result(request_id, ok, error);
                }
            } else {
                // The original request keeps its own answer: this one is only refused.
                self.answer_event(request_id, false, Some(ErrorCode::DuplicateRequest));
            }
            return;
        }
        self.req_log.push_back(ReqRecord { id: request_id, action: action.clone(), result: None });
        while self.req_log.len() > REQUEST_LOG {
            self.req_log.pop_front();
        }
        self.commit_view();
        if expected_revision != self.revision() {
            self.emit_result(request_id, false, Some(ErrorCode::StaleState));
            return;
        }
        let room = self.room();
        let locked = self.locked_in(&room);
        let cancelling = self.cancelling_in();
        match self.precheck(&room, locked, cancelling, &action) {
            Err(error) => self.emit_result(request_id, false, Some(error)),
            Ok(Disposition::Queue) => {
                if let Some(pending) = self.mirror.pending.as_mut() {
                    let kind = match &action {
                        Action::Ready { attempt_id, .. } => {
                            ThenKind::Unready { attempt: *attempt_id }
                        }
                        _ => ThenKind::Cancel,
                    };
                    pending.then = Some(Then { bmz_req: request_id, kind });
                }
            }
            Ok(Disposition::Direct) => {
                if self.is_host() {
                    self.execute_as_host(request_id, action);
                } else {
                    self.execute_as_member(request_id, action);
                }
            }
        }
    }

    fn execute_as_host(&mut self, request_id: u64, action: Action) {
        let me = self.my_seat;
        let result = match action {
            Action::Leave => {
                self.start_leaving();
                Ok(())
            }
            other => match self.to_req(&other) {
                Some(req) => self.match_request(me, req),
                None => Err(ErrorCode::NotAllowed),
            },
        };
        self.emit_result(request_id, result.is_ok(), result.err());
    }

    /// The request of `Match` an operation of the host's own is.
    fn to_req(&self, action: &Action) -> Option<Req> {
        let room = self.room();
        let (_, round) = proposal_plan(&room);
        Some(match action.clone() {
            Action::Propose { chart, options, ready } => {
                Req::Propose { session_id: room.session_id.clone(), round, chart, options, ready }
            }
            Action::Ready { attempt_id, ready, options } => {
                Req::Ready { attempt_id, ready, options }
            }
            Action::Cancel { attempt_id } => Req::Cancel {
                attempt_id: attempt_id
                    .or(room.attempt.as_ref().map(|a| a.attempt_id))
                    .unwrap_or(AttemptId(0)),
            },
            Action::SetRules { rules, require_same_layout } => {
                Req::SetRules { options: rules, same_layout: require_same_layout }
            }
            Action::SetSettings { settings } => Req::SetSettings { settings },
            Action::NextRound => Req::NextRound,
            Action::Leave => return None,
        })
    }

    fn execute_as_member(&mut self, request_id: u64, action: Action) {
        let deadline = Some(plus(self.now, self.cfg.timeouts.action));
        let room = self.room();
        let (_, round) = proposal_plan(&room);
        let session_id = room.session_id.clone();
        let current = room.attempt.as_ref().map(|a| a.attempt_id);
        let host = Recipient::Seat(self.host_seat);
        let (kind, message) = match action {
            Action::Propose { chart, options, ready } => {
                let req = self.mirror.take_request_id();
                (
                    (req, PKind::Propose),
                    PeerMessage::Propose {
                        request_id: req,
                        session_id,
                        round,
                        chart,
                        options,
                        ready,
                    },
                )
            }
            Action::Ready { attempt_id, ready, options } => {
                let req = self.mirror.take_request_id();
                let kind =
                    if ready { PKind::Ready { attempt: attempt_id } } else { PKind::Unready };
                (
                    (req, kind),
                    PeerMessage::Attempt {
                        attempt_id,
                        body: AttemptBody::Ready { request_id: req, ready, options },
                    },
                )
            }
            Action::Cancel { attempt_id } => {
                let id = attempt_id.or(current).unwrap_or(AttemptId(0));
                let req = self.mirror.take_request_id();
                (
                    (req, PKind::Cancel),
                    PeerMessage::Attempt {
                        attempt_id: id,
                        body: AttemptBody::Cancel { request_id: req },
                    },
                )
            }
            Action::Leave => {
                self.start_leaving();
                self.emit_result(request_id, true, None);
                return;
            }
            Action::SetRules { .. } | Action::SetSettings { .. } | Action::NextRound => {
                self.emit_result(request_id, false, Some(ErrorCode::NotHost));
                return;
            }
        };
        let (req, kind) = kind;
        self.relay(host, message.clone());
        self.mirror.pending = Some(Pending {
            bmz_req: request_id,
            req,
            kind,
            message,
            deadline,
            then: None,
            gone_is_ok: false,
        });
    }

    fn start_leaving(&mut self) {
        self.leaving = true;
        if self.link_is_up() {
            self.out.push(crate::api::Output::Relay(Box::new(bmz_arena_proto::ToRelay::Leave)));
        }
        self.close(crate::api::CloseReason::Left);
    }

    // ---------------------------------------------------------------------------------------
    // Requests of members on the host
    // ---------------------------------------------------------------------------------------

    /// A request of another seat (or a resend of one).
    pub(crate) fn host_on_request(&mut self, from: Seat, request_id: u64, message: PeerMessage) {
        if self.host.is_none() {
            return;
        }
        // The log of the seat: a resend is answered with the result it got.
        let known = self
            .seats
            .get(&from)
            .and_then(|e| e.requests.iter().find(|r| r.id == request_id))
            .map(|r| (r.message.as_ref().map(|m| *m == message), r.result, r.attempt));
        match known {
            // Answered as failed by a `Sync` that came first: never carried out.
            Some((None, (ok, error), attempt)) | Some((Some(true), (ok, error), attempt)) => {
                self.answer(from, request_id, ok, error, attempt);
                return;
            }
            Some((Some(false), _, _)) => {
                self.answer(from, request_id, false, Some(ErrorCode::DuplicateRequest), None);
                return;
            }
            None => {}
        }
        let caps_ok = self.seats.get(&from).is_some_and(|e| e.caps_ok);
        let proposing = matches!(message, PeerMessage::Propose { .. });
        let result = if !caps_ok {
            Err(ErrorCode::Unsupported)
        } else {
            let req = match &message {
                PeerMessage::Propose { session_id, round, chart, options, ready, .. } => {
                    Some(Req::Propose {
                        session_id: session_id.clone(),
                        round: *round,
                        chart: chart.clone(),
                        options: options.clone(),
                        ready: *ready,
                    })
                }
                PeerMessage::Attempt { attempt_id, body } => match body {
                    AttemptBody::Cancel { .. } => Some(Req::Cancel { attempt_id: *attempt_id }),
                    AttemptBody::Ready { ready, options, .. } => Some(Req::Ready {
                        attempt_id: *attempt_id,
                        ready: *ready,
                        options: options.clone(),
                    }),
                    _ => None,
                },
                _ => None,
            };
            match req {
                Some(req) => self.match_request(from, req),
                None => Err(ErrorCode::NotAllowed),
            }
        };
        let (ok, error) = (result.is_ok(), result.err());
        // The attempt a proposal made is told to the proposer with the answer.
        let attempt =
            (proposing && ok).then(|| self.host.as_ref().and_then(|h| h.m.attempt_id())).flatten();
        self.record_request(
            from,
            SeatReq { id: request_id, message: Some(message), result: (ok, error), attempt },
        );
        self.answer(from, request_id, ok, error, attempt);
    }

    pub(crate) fn record_request(&mut self, seat: Seat, req: SeatReq) {
        if let Some(entry) = self.seats.get_mut(&seat) {
            entry.requests.push_back(req);
            while entry.requests.len() > REQUEST_LOG {
                entry.requests.pop_front();
            }
        }
    }

    /// The answer carries the `host_seq` that includes the request's effect.
    pub(crate) fn answer(
        &mut self,
        to: Seat,
        request_id: u64,
        ok: bool,
        error: Option<ErrorCode>,
        attempt_id: Option<AttemptId>,
    ) {
        self.sync_state();
        let host_seq = self.host.as_ref().map_or(0, |h| h.host_seq);
        self.relay(
            Recipient::Seat(to),
            PeerMessage::ActionResult { request_id, ok, error, host_seq, attempt_id },
        );
    }

    // ---------------------------------------------------------------------------------------
    // The host's own connection came back
    // ---------------------------------------------------------------------------------------

    /// The host's link is back. The seat table was replaced by the relay's; `change` says what
    /// it differs by. The `Match` is told everything at once (see [`HostReturn`]) and decides
    /// once, so a start that was made while the link was down is not judged before it is known.
    pub(crate) fn host_back(&mut self, away: Option<Duration>, change: TableChange) {
        let TableChange { left, fresh, outage_lapsed } = change;
        let lapsed = away.is_some_and(|a| a >= self.cfg.timeouts.play_resume);
        // Seats that went: out of the table and the totals, before the `Match` hears of them.
        for seat in &left {
            self.forget_seat(*seat);
        }
        let alone = !self.seats.iter().any(|(seat, e)| *seat != self.my_seat && e.is_up());
        // What the host's own `LocalPlay` reported while the link was down, for the current attempt.
        let current = self.host.as_ref().and_then(|h| h.m.attempt_id());
        let held = std::mem::take(&mut self.own_held);
        let mut own: Vec<AttemptBody> = Vec::new();
        if let Some((id, stage, error)) = held.start_failed
            && Some(id) == current
        {
            own.push(AttemptBody::StartFailed { stage, error });
        }
        let reports = self.local.report();
        for (id, body, _) in &reports {
            if Some(*id) == current {
                own.push(body.clone());
            }
        }
        if let Some(id) = held.aborted
            && Some(id) == current
        {
            own.push(AttemptBody::Aborted);
        }
        let back = HostReturn { lapsed, alone, left, outage_lapsed, own };
        // Devices that took a seat over while the host was away are new seats. They are in the
        // table before the `Match` decides, so a round it settles is told to them too.
        let taken: Vec<Seat> = fresh.iter().map(|(seat, _)| *seat).collect();
        for (seat, entry) in fresh {
            self.seats.insert(seat, entry);
            if let Some(host) = self.host.as_mut()
                && !host.agg.scores.iter().any(|s| s.seat == seat)
            {
                host.agg.scores.push(Score { seat, wins: 0 });
                host.agg.scores.sort_by_key(|s| s.seat);
            }
        }
        // What every seat has to see of the host's own play is sent again, before the `Match`
        // steps: the step may settle the attempt (the host's play ended during the cut), and
        // the guest is told the end and the lamp before the round (Review 4, point 5).
        // The result is not sent again when the room does not take it: the host's play is a
        // forfeit, and a member would show a lamp the room does not have. That is decided by what
        // the room holds of the host's own play, not by the length of this cut alone:
        // - the host's `end` is already a forfeit (it quit, left, or lapsed in an earlier cut):
        //   never, however often the host is back (Review 5, point 4);
        // - the play has no `end` yet and this cut lapsed (`play_resume` or longer): the `Match`
        //   decides the forfeit in the step below, which discards the result;
        // - the room took a result (`End::Result`): it may be sent again.
        let withhold_result = self
            .host
            .as_ref()
            .and_then(|h| h.m.facts())
            .and_then(|facts| facts.seats.get(&self.my_seat))
            .is_some_and(|f| match &f.end {
                Some(end) => end.is_forfeit(),
                None => lapsed,
            });
        for (id, body, to_all) in reports {
            if to_all
                && !(withhold_result
                    && Some(id) == current
                    && matches!(body, AttemptBody::Result(_)))
            {
                self.relay(Recipient::All, PeerMessage::Attempt { attempt_id: id, body });
            }
        }
        self.match_step(|m, cx| (m.on_host_back(cx, back), ()));
        for _ in &taken {
            self.match_event(Ev::Up);
        }
        let hello = self.hello_message();
        self.relay(Recipient::All, hello);
        self.sync_state();
        if let Some(host) = self.host.as_mut() {
            host.beat_at = self.now;
        }
        let up: Vec<Seat> = self
            .seats
            .iter()
            .filter(|(seat, e)| **seat != self.my_seat && e.is_up())
            .map(|(seat, _)| *seat)
            .collect();
        for seat in up {
            self.send_state_to(seat);
        }
    }

    /// A seat that is gone (left, or taken over by another device): out of the table and of the
    /// host's totals. The `Match` is told separately.
    pub(crate) fn forget_seat(&mut self, seat: Seat) {
        self.seats.remove(&seat);
        if let Some(host) = self.host.as_mut() {
            host.agg.scores.retain(|s| s.seat != seat);
            host.agg.taken_over.insert(seat);
            host.agg.forget_missing_chart(seat);
            // Whoever holds the pick now is gone: it goes to the host. The seat that picked the
            // attempt (`attempt_picker`) is not touched: a decided round hands the turn on from
            // that seat, whoever sits there by then (Review 8).
            if host.agg.picker == seat {
                host.agg.picker = self.host_seat;
            }
            if host.agg.retry_picker.is_some_and(|(picker, _)| picker == seat) {
                host.agg.retry_picker = None;
            }
            host.unacked.values_mut().for_each(|(_, set)| {
                set.remove(&seat);
            });
            host.unacked.retain(|_, (_, set)| !set.is_empty());
        }
    }
}

/// What a `Welcome` changed in the host's seat table.
pub(crate) struct TableChange {
    /// Seats that left, and seats whose device was replaced (the old seat). Ascending.
    pub left: Vec<Seat>,
    /// The seats of devices that came while the host was away.
    pub fresh: Vec<(Seat, SeatEntry)>,
    /// Seats that were away for `PLAY_RESUME_MS` or longer and are back (the relay's
    /// `lapsed_conn`).
    pub outage_lapsed: SeatSet,
}
