//! The local player's operations: validation, the request log and their execution.

use bmz_arena_proto::{AttemptId, ChartInfo, ErrorCode, PeerMessage, Phase, PlayOptions};

use super::member::{PKind, Pending, Queued};
use super::{REQUEST_LOG, ReqRecord, Session, plus};
use crate::api::{Action, AllowedActions, ArenaEvent, Output};

/// What to do with a validated operation.
pub(crate) enum Disposition {
    Direct,
    /// A cancel while the request it takes back still waits for its answer.
    Queue,
}

impl Session {
    pub(crate) fn allowed(&self) -> AllowedActions {
        let id = self.current_attempt().unwrap_or(AttemptId(0));
        let check = |action: Action| self.precheck(&action).map(|_| ());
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

    /// The seat that proposes next: the current picker, or the one after the finished round.
    pub(crate) fn proposal_picker(&self) -> bmz_arena_proto::Seat {
        if self.room.phase == Phase::Finished {
            self.next_round_plan().picker
        } else {
            self.room.picker
        }
    }

    /// The round number a proposal made now has.
    pub(crate) fn proposal_round(&self) -> u32 {
        if self.room.phase == Phase::Finished {
            self.next_round_plan().round
        } else {
            self.room.round
        }
    }

    /// Validates an operation of the local player (section "Operations" of the design).
    pub(crate) fn precheck(&self, action: &Action) -> Result<Disposition, ErrorCode> {
        let is_leave = matches!(action, Action::Leave);
        if !is_leave && (self.reconnecting || self.mem.awaiting_sync) {
            return Err(ErrorCode::Disconnected);
        }
        if self.leaving {
            return Err(ErrorCode::NotAllowed);
        }
        let decides = matches!(action, Action::Propose { .. } | Action::Ready { ready: true, .. });
        if decides {
            if self.local.block_until_end.is_some() {
                return Err(ErrorCode::Disconnected);
            }
            if self.local.late_cancel.is_some() {
                return Err(ErrorCode::Busy);
            }
        }
        if is_leave && (self.mem.pending.is_some() || self.locked || self.cancelling) {
            return Err(ErrorCode::Decided);
        }
        if let Some(pending) = &self.mem.pending {
            let queueable = matches!(pending.kind, PKind::Propose { .. } | PKind::Ready { .. })
                && self.mem.queued.is_none();
            return match action {
                Action::Cancel { attempt_id: None } if queueable => {
                    if self.room.picker == self.my_seat || self.is_pending_picker() {
                        Ok(Disposition::Queue)
                    } else {
                        Err(ErrorCode::NotPicker)
                    }
                }
                Action::Ready { ready: false, .. } if queueable => Ok(Disposition::Queue),
                _ => Err(ErrorCode::Busy),
            };
        }
        let attempt = self.current_attempt();
        match action {
            Action::Propose { .. } => {
                if self.proposal_picker() != self.my_seat {
                    return Err(ErrorCode::NotPicker);
                }
                if !matches!(self.room.phase, Phase::Idle | Phase::Finished) {
                    return Err(ErrorCode::WrongPhase);
                }
                if let Some(error) = Self::status_error(&self.my_status) {
                    return Err(error);
                }
            }
            Action::Ready { attempt_id, ready: true, .. } => {
                if self.room.phase != Phase::Confirm {
                    return Err(ErrorCode::WrongPhase);
                }
                if attempt != Some(*attempt_id) {
                    return Err(ErrorCode::WrongAttempt);
                }
                if self.seat(self.my_seat).and_then(|view| view.have) != Some(true) {
                    return Err(ErrorCode::ChartNotFound);
                }
                if let Some(error) = Self::status_error(&self.my_status) {
                    return Err(error);
                }
            }
            Action::Ready { attempt_id, ready: false, .. } => {
                if attempt != Some(*attempt_id) {
                    return Err(ErrorCode::WrongAttempt);
                }
                if self.room.picker == self.my_seat || !self.locked {
                    return Err(ErrorCode::NotAllowed);
                }
            }
            Action::Cancel { attempt_id } => {
                if self.room.picker != self.my_seat {
                    return Err(ErrorCode::NotPicker);
                }
                match (attempt, attempt_id) {
                    (None, _) => return Err(ErrorCode::WrongAttempt),
                    (Some(current), Some(given)) if current != *given => {
                        return Err(ErrorCode::WrongAttempt);
                    }
                    _ => {}
                }
                if !self.locked {
                    return Err(ErrorCode::NotAllowed);
                }
            }
            Action::SetRules { .. } => {
                if !self.is_host() {
                    return Err(ErrorCode::NotHost);
                }
                if self.locked
                    && matches!(
                        self.room.phase,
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
                if self.room.phase != Phase::Finished {
                    return Err(ErrorCode::WrongPhase);
                }
            }
            Action::Leave => {
                if self.locked || self.cancelling || self.local.flow.is_some() {
                    return Err(ErrorCode::Decided);
                }
            }
        }
        Ok(Disposition::Direct)
    }

    /// Whether the pending request is a proposal of this seat (it is the picker once accepted).
    fn is_pending_picker(&self) -> bool {
        matches!(self.mem.pending.as_ref().map(|p| &p.kind), Some(PKind::Propose { .. }))
    }

    pub(crate) fn cmd_action(&mut self, request_id: u64, expected_revision: u64, action: Action) {
        if let Some(record) = self.req_log.iter().find(|r| r.id == request_id) {
            if record.action == action {
                if let Some((ok, error)) = record.result {
                    self.commit_view();
                    let revision = self.revision;
                    self.event(ArenaEvent::ActionResult { request_id, revision, ok, error });
                }
            } else {
                self.commit_view();
                let revision = self.revision;
                self.event(ArenaEvent::ActionResult {
                    request_id,
                    revision,
                    ok: false,
                    error: Some(ErrorCode::DuplicateRequest),
                });
            }
            return;
        }
        self.req_log.push_back(ReqRecord { id: request_id, action: action.clone(), result: None });
        while self.req_log.len() > REQUEST_LOG {
            self.req_log.pop_front();
        }
        self.commit_view();
        if expected_revision != self.revision {
            self.emit_result(request_id, false, Some(ErrorCode::StaleState));
            return;
        }
        match self.precheck(&action) {
            Err(error) => self.emit_result(request_id, false, Some(error)),
            Ok(Disposition::Queue) => {
                self.mem.queued = Some(Queued {
                    bmz_req: request_id,
                    unready: matches!(action, Action::Ready { .. }),
                });
                self.cancelling = true;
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
            Action::Propose { chart, options, ready } => {
                let session = self.room.session_id.clone();
                let round = self.proposal_round();
                let result = self.host_propose(me, &session, round, chart, options, ready);
                if result.is_ok() {
                    self.locked = true;
                    self.locked_attempt = self.current_attempt();
                }
                result
            }
            Action::Ready { attempt_id, ready, options } => {
                let result = self.host_ready(me, attempt_id, ready, options);
                if result.is_ok() && ready {
                    self.locked = true;
                    self.locked_attempt = Some(attempt_id);
                }
                result
            }
            Action::Cancel { attempt_id } => {
                let id = attempt_id.or(self.current_attempt()).unwrap_or(AttemptId(0));
                self.host_cancel(me, id)
            }
            Action::SetRules { rules, require_same_layout } => {
                self.host_set_rules(rules, require_same_layout)
            }
            Action::SetSettings { settings } => self.host_set_settings(settings),
            Action::NextRound => self.host_next_round(),
            Action::Leave => {
                self.start_leaving();
                Ok(())
            }
        };
        self.emit_result(request_id, result.is_ok(), result.err());
    }

    fn execute_as_member(&mut self, request_id: u64, action: Action) {
        let deadline = plus(self.now, self.cfg.timeouts.action);
        let session_id = self.room.session_id.clone();
        let round = self.proposal_round();
        let host = self.host_seat;
        match action {
            Action::Propose { chart, options, ready } => {
                let req = self.mem.take_request_id();
                let sha = chart.sha256.clone();
                self.out.push(Output::Send {
                    to: crate::api::Recipient::Seat(host),
                    message: Box::new(PeerMessage::Propose {
                        request_id: req,
                        session_id,
                        round,
                        chart,
                        options,
                        ready,
                    }),
                });
                self.mem.pending = Some(Pending {
                    bmz_req: request_id,
                    req,
                    kind: PKind::Propose { sha },
                    deadline,
                    synced: false,
                });
                self.locked = true;
                self.locked_attempt = None;
            }
            Action::Ready { attempt_id, ready, options } => {
                let req = self.mem.take_request_id();
                self.out.push(Output::Send {
                    to: crate::api::Recipient::Seat(host),
                    message: Box::new(PeerMessage::Ready {
                        request_id: req,
                        attempt_id,
                        ready,
                        options,
                    }),
                });
                let kind = if ready {
                    self.locked = true;
                    self.locked_attempt = Some(attempt_id);
                    PKind::Ready { attempt: attempt_id }
                } else {
                    self.cancelling = true;
                    PKind::Unready { attempt: attempt_id }
                };
                self.mem.pending =
                    Some(Pending { bmz_req: request_id, req, kind, deadline, synced: false });
            }
            Action::Cancel { attempt_id } => {
                let id = attempt_id.or(self.current_attempt()).unwrap_or(AttemptId(0));
                let req = self.mem.take_request_id();
                self.out.push(Output::Send {
                    to: crate::api::Recipient::Seat(host),
                    message: Box::new(PeerMessage::Cancel { request_id: req, attempt_id: id }),
                });
                self.cancelling = true;
                self.mem.pending = Some(Pending {
                    bmz_req: request_id,
                    req,
                    kind: PKind::Cancel { attempt: id },
                    deadline,
                    synced: false,
                });
            }
            Action::Leave => {
                self.start_leaving();
                self.emit_result(request_id, true, None);
            }
            Action::SetRules { .. } | Action::SetSettings { .. } | Action::NextRound => {
                self.emit_result(request_id, false, Some(ErrorCode::NotHost));
            }
        }
    }

    fn start_leaving(&mut self) {
        self.leaving = true;
        self.out.push(Output::Leave);
    }
}
