//! The local player's operations (validation, the request log, execution), the requests of
//! members on the host, and the host's return from a lost connection.

use std::time::Duration;

use bmz_arena_proto::{
    AttemptBody, AttemptId, ChartInfo, ErrorCode, Outcome, PeerMessage, Phase, PickMode,
    PlayOptions, Recipient, RoomState, Seat, SeatLink, Welcome,
};

use super::match_::{Ev, Req};
use super::mirror::{PKind, Pending, Then};
use super::seats::SeatReq;
use super::{REQUEST_LOG, ReqRecord, Session, plus};
use crate::api::{Action, AllowedActions, PlayerStatus};

/// What to do with a validated operation.
pub(crate) enum Disposition {
    Direct,
    /// A cancel while the request it takes back still waits for its answer.
    Queue,
}

/// The picker and round number a proposal made now has: after a decided round the next ones.
pub(crate) fn proposal_plan(room: &RoomState) -> (Seat, u32) {
    let decided = room.phase == Phase::Finished
        && room
            .attempt
            .as_ref()
            .is_some_and(|a| matches!(a.outcome, Some(Outcome::Decided { .. })));
    if !decided {
        return (room.picker, room.round);
    }
    let rounds = room.settings.rounds;
    if rounds > 0 && u32::try_from(room.history.len()).unwrap_or(u32::MAX) >= rounds {
        return (room.host, 1);
    }
    let picker = match room.settings.pick {
        PickMode::Host => room.host,
        PickMode::Alternate | PickMode::Rotate | PickMode::Unknown => {
            let seats: Vec<Seat> = room
                .seats
                .iter()
                .filter(|v| v.link != SeatLink::Disconnected)
                .map(|v| v.seat)
                .collect();
            super::release::next_after(room.picker, &seats).unwrap_or(room.host)
        }
    };
    (picker, room.round.saturating_add(1))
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
        if !self.is_host()
            && let Some(pending) = &self.mirror.pending
        {
            let queueable = matches!(pending.kind, PKind::Propose { .. } | PKind::Ready { .. })
                && pending.then.is_none();
            return match action {
                Action::Cancel { attempt_id: None } if queueable => {
                    if room.picker == self.my_seat || matches!(pending.kind, PKind::Propose { .. })
                    {
                        Ok(Disposition::Queue)
                    } else {
                        Err(ErrorCode::NotPicker)
                    }
                }
                Action::Ready { ready: false, .. } if queueable => Ok(Disposition::Queue),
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
                if room.picker == self.my_seat || !locked {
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
                self.emit_result(request_id, false, Some(ErrorCode::DuplicateRequest));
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
                    pending.then = Some(Then {
                        bmz_req: request_id,
                        unready: matches!(action, Action::Ready { .. }),
                    });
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
                let sha = chart.sha256.clone();
                (
                    (req, PKind::Propose { sha }),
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
                let kind = if ready {
                    PKind::Ready { attempt: attempt_id }
                } else {
                    PKind::Unready { attempt: attempt_id }
                };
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
                    (req, PKind::Cancel { attempt: id }),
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
            synced: false,
            then: None,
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
        let Some(host) = self.host.as_ref() else { return };
        let _ = host;
        let same = |a: &PeerMessage, b: &PeerMessage| a == b;
        // The log of the seat: a resend is answered with the result it got.
        let known = self
            .seats
            .get(&from)
            .and_then(|e| e.requests.iter().find(|r| r.id == request_id))
            .map(|r| (same(&r.message, &message), r.result));
        match known {
            Some((true, (ok, error))) => {
                self.answer(from, request_id, ok, error);
                return;
            }
            Some((false, _)) => {
                self.answer(from, request_id, false, Some(ErrorCode::DuplicateRequest));
                return;
            }
            None => {}
        }
        let caps_ok = self.seats.get(&from).is_some_and(|e| e.caps_ok);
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
        if let Some(entry) = self.seats.get_mut(&from) {
            entry.requests.push_back(SeatReq { id: request_id, message, result: (ok, error) });
            while entry.requests.len() > REQUEST_LOG {
                entry.requests.pop_front();
            }
        }
        self.answer(from, request_id, ok, error);
    }

    /// The answer carries the `host_seq` that includes the request's effect.
    fn answer(&mut self, to: Seat, request_id: u64, ok: bool, error: Option<ErrorCode>) {
        self.sync_state();
        let host_seq = self.host.as_ref().map_or(0, |h| h.host_seq);
        self.relay(
            Recipient::Seat(to),
            PeerMessage::ActionResult { request_id, ok, error, host_seq },
        );
    }

    // ---------------------------------------------------------------------------------------
    // The host's own connection came back
    // ---------------------------------------------------------------------------------------

    pub(crate) fn host_back(
        &mut self,
        away: Option<Duration>,
        _welcome: &Welcome,
        gone: Vec<Seat>,
    ) {
        let lapsed = away.is_some_and(|a| a >= self.cfg.timeouts.play_resume);
        for seat in gone {
            self.host_forget(seat);
        }
        let alone = !self.seats.iter().any(|(seat, e)| *seat != self.my_seat && e.is_up());
        self.match_event(Ev::HostBack { lapsed, alone });
        self.match_step(|m, cx| (m.after_table(cx), ()));
        // What this device held back while the link was down goes to the `Match` first.
        for (id, body) in std::mem::take(&mut self.held_reports) {
            let message = PeerMessage::Attempt { attempt_id: id, body };
            self.queue.push_back(super::Internal::ToMatch(message));
        }
        for (id, body, to_all) in self.local.report() {
            if to_all {
                self.broadcast_again(id, body);
            }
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

    fn broadcast_again(&mut self, id: AttemptId, body: AttemptBody) {
        self.relay(Recipient::All, PeerMessage::Attempt { attempt_id: id, body });
    }

    /// A seat that left while the host was away.
    fn host_forget(&mut self, seat: Seat) {
        self.seats.remove(&seat);
        if let Some(host) = self.host.as_mut() {
            host.agg.scores.retain(|s| s.seat != seat);
            if host.agg.picker == seat {
                host.agg.picker = self.host_seat;
            }
            host.unacked.values_mut().for_each(|(_, set)| {
                set.remove(&seat);
            });
            host.unacked.retain(|_, (_, set)| !set.is_empty());
        }
        self.match_event(Ev::Left { seat });
    }
}
