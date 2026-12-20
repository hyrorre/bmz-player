//! The host's decisions: proposals, readiness, the start procedure, aborts and results.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use bmz_arena_proto::{
    AbortReason, AttemptId, AttemptView, ChartInfo, ErrorCode, Outcome, PROTOCOL, PeerMessage,
    Phase, PickMode, PlayEndReason, PlayId, PlayOptions, RoomSettings, RoundRecord, RuleOptions,
    Scene, Score, Seat, SeatLink, SeatResult, SeatStart, SessionId, StartStage, cap,
};

use super::release::{Pings, next_after, release_plan};
use super::{Session, new_seat, plus};
use crate::api::{ArenaEvent, CloseReason, Output, Recipient};
use crate::clean::{clean_chart, clean_name, same_sha};

/// How a seat's play was settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fin {
    /// Its `Result` arrived.
    Result,
    /// The result did not arrive, but the judge track is complete.
    Track,
    /// The result did not arrive and the seat won because every other seat forfeited.
    Missing,
    Forfeit,
}

pub(crate) struct AbortRun {
    pub reason: AbortReason,
    pub waiting: BTreeSet<Seat>,
    pub deadline: Instant,
    pub next_resend: Instant,
}

/// The attempt the host is running.
pub(crate) struct Att {
    pub id: AttemptId,
    pub picker: Seat,
    pub planned: BTreeMap<Seat, PlayOptions>,
    pub reserve_ready: bool,
    pub have_dl: Option<Instant>,
    pub prepare_dl: Option<Instant>,
    pub load_dl: Option<Instant>,
    pub started_dl: Option<Instant>,
    pub released_at: Option<Instant>,
    pub releases: Vec<(Seat, Instant)>,
    pub own_release: Option<Instant>,
    pub abort: Option<AbortRun>,
    pub fin: BTreeMap<Seat, Fin>,
    /// A `StartReady` that came before the `PlayStart` it belongs to.
    pub early_ready: BTreeMap<Seat, PlayId>,
}

pub(crate) struct SeatReq {
    pub id: u64,
    pub message: PeerMessage,
    pub result: (bool, Option<ErrorCode>),
}

#[derive(Default)]
pub(crate) struct HostSide {
    pub next_attempt: u64,
    pub att: Option<Att>,
    pub pending_rules: Option<(RuleOptions, bool)>,
    pub seat_reqs: BTreeMap<Seat, VecDeque<SeatReq>>,
    /// The `epoch` of the last `Hello` of each seat.
    pub member_epochs: BTreeMap<Seat, u64>,
    /// The `epoch`s a seat had before its current one: a late `Hello` of one of them (an old link
    /// is a different relay connection, so it may arrive after the new one's) is ignored.
    pub old_member_epochs: BTreeMap<Seat, Vec<u64>>,
    /// Seats that have not confirmed an abort, with the attempt and the reason to resend.
    pub unconfirmed: BTreeMap<Seat, (AttemptId, AbortReason)>,
    /// Seats that left while an attempt was running; removed when it ends.
    pub gone: BTreeSet<Seat>,
    pub dirty: bool,
    /// The host's own connection dropped while a start or a play went on.
    pub lost_at: Option<Instant>,
    pub resume_dl: BTreeMap<Seat, Instant>,
    pub result_dl: BTreeMap<Seat, Instant>,
    pub host_resume_dl: Option<Instant>,
    pub pings: Pings,
    /// When the next `Beat` is due.
    pub beat_at: Option<Instant>,
    /// Seats whose screen left the select screen during this round.
    pub left_select: std::collections::BTreeSet<Seat>,
}

/// Round and picker of the next proposal.
/// Rounds kept in the history of a room without a round limit.
const MAX_HISTORY: usize = 100;

pub(crate) struct RoundPlan {
    pub round: u32,
    pub picker: Seat,
    pub new_match: bool,
}

impl Session {
    fn hs(&mut self) -> &mut HostSide {
        self.host.as_mut().expect("host session")
    }

    fn att_mut(&mut self) -> Option<&mut Att> {
        self.host.as_mut().and_then(|host| host.att.as_mut())
    }

    fn att_deadline(&self, pick: fn(&Att) -> Option<Instant>) -> Option<Instant> {
        self.host.as_ref().and_then(|h| h.att.as_ref()).and_then(pick)
    }

    pub(crate) fn touch(&mut self) {
        if let Some(host) = self.host.as_mut() {
            host.dirty = true;
        }
    }

    pub(crate) fn host_dirty(&self) -> bool {
        self.host.as_ref().is_some_and(|host| host.dirty)
    }

    /// Sends the decided state to everyone when it changed. A state always goes out before the
    /// messages that depend on it.
    pub(crate) fn flush_state(&mut self) {
        let Some(host) = self.host.as_mut() else { return };
        if !host.dirty {
            return;
        }
        host.dirty = false;
        self.room.host_seq = self.room.host_seq.saturating_add(1);
        let message = PeerMessage::State(self.room.clone());
        self.out.push(Output::Send { to: Recipient::All, message: Box::new(message) });
    }

    pub(crate) fn host_send(&mut self, to: Recipient, message: PeerMessage) {
        self.flush_state();
        match to {
            Recipient::All => {
                self.out.push(Output::Send { to, message: Box::new(message.clone()) });
                self.from_host.push_back(message);
            }
            Recipient::Seat(seat) if seat == self.my_seat => self.from_host.push_back(message),
            Recipient::Seat(_) => self.out.push(Output::Send { to, message: Box::new(message) }),
        }
    }

    fn send_state_to(&mut self, seat: Seat) {
        self.flush_state();
        let message = PeerMessage::State(self.room.clone());
        self.out.push(Output::Send { to: Recipient::Seat(seat), message: Box::new(message) });
    }

    /// The `Abort` this seat still owes a confirmation for: one that timed out (`unconfirmed`) or
    /// the abort that is running now.
    fn owed_abort(&mut self, seat: Seat) -> Option<(AttemptId, AbortReason)> {
        if let Some(owed) = self.hs().unconfirmed.get(&seat).copied() {
            return Some(owed);
        }
        let att = self.host.as_ref()?.att.as_ref()?;
        let run = att.abort.as_ref()?;
        run.waiting.contains(&seat).then_some((att.id, run.reason))
    }

    fn resend_abort_to(&mut self, seat: Seat) {
        let Some((attempt_id, reason)) = self.owed_abort(seat) else { return };
        self.host_send(Recipient::Seat(seat), PeerMessage::Abort { attempt_id, reason });
    }

    fn reply(&mut self, to: Seat, request_id: u64, ok: bool, error: Option<ErrorCode>) {
        self.flush_state();
        let host_seq = self.room.host_seq;
        self.out.push(Output::Send {
            to: Recipient::Seat(to),
            message: Box::new(PeerMessage::ActionResult { request_id, ok, error, host_seq }),
        });
    }

    fn att_picker(&self) -> Option<Seat> {
        self.host.as_ref().and_then(|h| h.att.as_ref()).map(|a| a.picker)
    }

    fn stage(&self) -> Option<StartStage> {
        self.room.attempt.as_ref().and_then(|a| a.stage)
    }

    fn players(&self) -> Vec<Seat> {
        self.room.attempt.as_ref().map(|a| a.players.clone()).unwrap_or_default()
    }

    // ---------------------------------------------------------------------------------------
    // Messages of members
    // ---------------------------------------------------------------------------------------

    pub(crate) fn host_on_peer(&mut self, from: Seat, message: PeerMessage) {
        if self.seat(from).is_none() {
            return;
        }
        match message {
            PeerMessage::Hello { protocol, name, caps, epoch, .. } => {
                self.host_on_hello(from, protocol, &name, &caps, epoch);
            }
            PeerMessage::Status { scene, can_start, reason } => {
                self.host_on_status(from, scene, can_start, reason);
            }
            PeerMessage::Sync => {
                self.send_state_to(from);
                self.resend_abort_to(from);
            }
            PeerMessage::Propose { .. }
            | PeerMessage::Cancel { .. }
            | PeerMessage::Ready { .. } => {
                self.host_on_request(from, message);
            }
            PeerMessage::Have { attempt_id, available, reason } => {
                self.host_on_have(from, attempt_id, available, reason);
            }
            PeerMessage::Prepared { attempt_id } => self.host_on_prepared(from, attempt_id),
            PeerMessage::StartFailed { attempt_id, error, .. } => {
                self.host_on_start_failed(from, attempt_id, error);
            }
            PeerMessage::StartReady { attempt_id, play_id } => {
                self.host_on_start_ready(from, attempt_id, play_id);
            }
            PeerMessage::Started { attempt_id, play_id } => {
                self.host_on_started(from, attempt_id, play_id);
            }
            PeerMessage::Aborted { attempt_id } => self.host_on_aborted(from, attempt_id),
            PeerMessage::Pong { id } => {
                let now = self.now;
                self.hs().pings.pong(now, from, id);
            }
            _ => {}
        }
    }

    fn host_on_hello(
        &mut self,
        from: Seat,
        protocol: u32,
        name: &str,
        caps: &[String],
        epoch: u64,
    ) {
        // A seat that comes with another `epoch` is another application: the requests of the old
        // one are forgotten (its request ids start from 1 again), and a play it had is lost.
        if epoch != 0
            && self.hs().old_member_epochs.get(&from).is_some_and(|old| old.contains(&epoch))
        {
            return;
        }
        let before = if epoch == 0 { None } else { self.hs().member_epochs.insert(from, epoch) };
        let restarted = before.is_some_and(|before| before != epoch);
        if let (true, Some(before)) = (restarted, before) {
            let old = self.hs().old_member_epochs.entry(from).or_default();
            old.push(before);
            if old.len() > 32 {
                old.remove(0);
            }
        }
        if restarted {
            self.hs().seat_reqs.remove(&from);
            if self.room.phase == Phase::Playing && self.players().contains(&from) {
                self.set_fin(from, Fin::Forfeit);
            }
        }
        let ok = protocol == PROTOCOL
            && caps.iter().any(|c| c == cap::START_TRANSACTION)
            && caps.iter().any(|c| c == cap::ROOM_OPTIONS);
        let name = clean_name(name);
        if let Some(view) = self.seat_mut(from) {
            view.caps_ok = ok;
            if !name.is_empty() {
                view.name = name;
            }
        }
        self.touch();
        if self.owed_abort(from).is_some() {
            self.send_state_to(from);
            self.resend_abort_to(from);
        }
    }

    fn host_on_status(
        &mut self,
        from: Seat,
        scene: Scene,
        can_start: bool,
        reason: Option<ErrorCode>,
    ) {
        let Some(view) = self.seat_mut(from) else { return };
        let scene_changed = view.scene != scene;
        view.scene = scene;
        view.can_start = can_start;
        view.busy = reason;
        let view = view.clone();
        if scene != Scene::Select
            && matches!(self.room.phase, Phase::Starting | Phase::Playing | Phase::Finished)
        {
            self.hs().left_select.insert(from);
        }
        self.touch();
        let startable = Self::startable(&view);
        let players = self.players();
        match self.room.phase {
            Phase::Proposed | Phase::Confirm if !startable => {
                if self.att_picker() == Some(from) {
                    self.withdraw(Self::seat_error(&view), Some(from));
                } else if view.ready
                    && let Some(v) = self.seat_mut(from)
                {
                    v.ready = false;
                }
            }
            Phase::Starting
                if !startable
                    && self.stage() == Some(StartStage::Preparing)
                    && players.contains(&from) =>
            {
                self.host_abort(Self::seat_error(&view), Some(from), Some(StartStage::Preparing));
            }
            Phase::Finished if scene_changed && scene == Scene::Select => self.maybe_auto_next(),
            _ => {}
        }
    }

    fn host_on_request(&mut self, from: Seat, message: PeerMessage) {
        let request_id = match &message {
            PeerMessage::Propose { request_id, .. }
            | PeerMessage::Cancel { request_id, .. }
            | PeerMessage::Ready { request_id, .. } => *request_id,
            _ => return,
        };
        let known = self
            .hs()
            .seat_reqs
            .get(&from)
            .and_then(|log| log.iter().find(|r| r.id == request_id))
            .map(|r| (r.message == message, r.result));
        if let Some((same, result)) = known {
            if same {
                self.reply(from, request_id, result.0, result.1);
            } else {
                self.reply(from, request_id, false, Some(ErrorCode::DuplicateRequest));
            }
            return;
        }
        let result = match message.clone() {
            PeerMessage::Propose { session_id, round, chart, options, ready, .. } => {
                self.host_propose(from, &session_id, round, chart, options, ready)
            }
            PeerMessage::Cancel { attempt_id, .. } => self.host_cancel(from, attempt_id),
            PeerMessage::Ready { attempt_id, ready, options, .. } => {
                self.host_ready(from, attempt_id, ready, options)
            }
            _ => return,
        };
        let record = SeatReq { id: request_id, message, result: (result.is_ok(), result.err()) };
        let log = self.hs().seat_reqs.entry(from).or_default();
        log.push_back(record);
        while log.len() > super::REQUEST_LOG {
            log.pop_front();
        }
        self.reply(from, request_id, result.is_ok(), result.err());
    }

    // ---------------------------------------------------------------------------------------
    // Proposal, readiness
    // ---------------------------------------------------------------------------------------

    pub(crate) fn host_propose(
        &mut self,
        from: Seat,
        session_id: &SessionId,
        round: u32,
        chart: ChartInfo,
        options: PlayOptions,
        ready: bool,
    ) -> Result<(), ErrorCode> {
        if *session_id != self.room.session_id {
            return Err(ErrorCode::WrongSession);
        }
        if self.room.phase == Phase::Finished {
            let plan = self.next_round_plan();
            if from != plan.picker {
                return Err(ErrorCode::NotPicker);
            }
            if round != plan.round {
                return Err(ErrorCode::StaleState);
            }
            self.advance_round();
        }
        if self.room.phase != Phase::Idle {
            return Err(ErrorCode::WrongPhase);
        }
        if from != self.room.picker {
            return Err(ErrorCode::NotPicker);
        }
        if round != self.room.round {
            return Err(ErrorCode::StaleState);
        }
        let view = self.seat(from).cloned().ok_or(ErrorCode::NotAllowed)?;
        if !Self::startable(&view) {
            return Err(Self::seat_error(&view));
        }
        // An unconfirmed seat is not eligible, so it is checked before the count: the refusal is
        // about that seat.
        if self.room.seats.iter().any(|v| v.link == SeatLink::Unconfirmed) {
            return Err(ErrorCode::PeerUnconfirmed);
        }
        let eligible = self.eligible_seats();
        if eligible.len() < 2 {
            return Err(ErrorCode::NotEnoughPlayers);
        }
        for seat in &eligible {
            if *seat != from && self.seat(*seat).is_some_and(|v| !Self::startable(v)) {
                return Err(ErrorCode::PeerBusy);
            }
        }
        if self.room.rules.check(&options).is_err() {
            return Err(ErrorCode::RulesViolation);
        }
        let have_dl = plus(self.now, self.cfg.timeouts.have);
        let host = self.hs();
        host.next_attempt = host.next_attempt.max(1);
        let id = AttemptId(host.next_attempt);
        host.next_attempt += 1;
        host.att = Some(Att {
            id,
            picker: from,
            planned: BTreeMap::from([(from, options)]),
            reserve_ready: ready,
            have_dl: Some(have_dl),
            prepare_dl: None,
            load_dl: None,
            started_dl: None,
            released_at: None,
            releases: Vec::new(),
            own_release: None,
            abort: None,
            fin: BTreeMap::new(),
            early_ready: BTreeMap::new(),
        });
        self.plays.reset();
        for seat in &mut self.room.seats {
            seat.have = None;
            seat.ready = false;
            seat.start = None;
            seat.result = None;
        }
        let chart = clean_chart(chart);
        self.room.attempt = Some(AttemptView {
            attempt_id: id,
            chart: chart.clone(),
            rules_revision: self.room.rules.rules_revision,
            stage: None,
            players: Vec::new(),
            outcome: None,
        });
        self.room.phase = Phase::Proposed;
        self.room.notice = None;
        self.touch();
        self.event(ArenaEvent::QueryChart { attempt_id: id, chart });
        self.mem.queried = Some(id);
        Ok(())
    }

    pub(crate) fn host_ready(
        &mut self,
        from: Seat,
        attempt_id: AttemptId,
        ready: bool,
        options: Option<PlayOptions>,
    ) -> Result<(), ErrorCode> {
        if ready {
            if self.room.phase != Phase::Confirm {
                return Err(ErrorCode::WrongPhase);
            }
            if self.current_attempt() != Some(attempt_id) {
                return Err(ErrorCode::WrongAttempt);
            }
            let view = self.seat(from).cloned().ok_or(ErrorCode::NotAllowed)?;
            if view.have != Some(true) {
                return Err(ErrorCode::ChartNotFound);
            }
            if !view.caps_ok {
                return Err(ErrorCode::Unsupported);
            }
            if !Self::startable(&view) {
                return Err(Self::seat_error(&view));
            }
            if let Some(options) = &options
                && self.room.rules.check(options).is_err()
            {
                return Err(ErrorCode::RulesViolation);
            }
            if view.ready {
                return Ok(());
            }
            if let Some(options) = options
                && let Some(att) = self.att_mut()
            {
                att.planned.insert(from, options);
            }
            if let Some(v) = self.seat_mut(from) {
                v.ready = true;
            }
            self.touch();
            self.check_all_ready();
            return Ok(());
        }
        if self.current_attempt() != Some(attempt_id) {
            return Err(ErrorCode::WrongAttempt);
        }
        match (self.room.phase, self.stage()) {
            (Phase::Confirm, _) => {
                if self.att_picker() == Some(from) {
                    return Err(ErrorCode::NotAllowed);
                }
                if let Some(v) = self.seat_mut(from) {
                    v.ready = false;
                }
                self.touch();
                Ok(())
            }
            (Phase::Starting, Some(StartStage::Preparing)) => {
                if self.att_picker() == Some(from) {
                    return Err(ErrorCode::NotAllowed);
                }
                self.host_abort(ErrorCode::Cancelled, Some(from), Some(StartStage::Preparing));
                Ok(())
            }
            (Phase::Starting, _) => Err(ErrorCode::AlreadyLoading),
            _ => Err(ErrorCode::WrongPhase),
        }
    }

    pub(crate) fn host_cancel(
        &mut self,
        from: Seat,
        attempt_id: AttemptId,
    ) -> Result<(), ErrorCode> {
        if self.current_attempt() != Some(attempt_id) {
            return Err(ErrorCode::WrongAttempt);
        }
        match (self.room.phase, self.stage()) {
            (Phase::Proposed | Phase::Confirm, _) => {
                if self.att_picker() != Some(from) {
                    return Err(ErrorCode::NotPicker);
                }
                self.withdraw(ErrorCode::Cancelled, Some(from));
                Ok(())
            }
            (Phase::Starting, Some(StartStage::Preparing)) => {
                if self.att_picker() != Some(from) {
                    return Err(ErrorCode::NotPicker);
                }
                self.host_abort(ErrorCode::Cancelled, Some(from), Some(StartStage::Preparing));
                Ok(())
            }
            (Phase::Starting, _) => Err(ErrorCode::AlreadyLoading),
            _ => Err(ErrorCode::WrongPhase),
        }
    }

    pub(crate) fn host_set_rules(
        &mut self,
        options: RuleOptions,
        require_same_layout: bool,
    ) -> Result<(), ErrorCode> {
        match self.room.phase {
            Phase::Idle | Phase::Finished => self.apply_rules(options, require_same_layout),
            Phase::Proposed | Phase::Confirm => {
                self.apply_rules(options, require_same_layout);
                self.withdraw(ErrorCode::RulesChanged, None);
            }
            _ => self.hs().pending_rules = Some((options, require_same_layout)),
        }
        Ok(())
    }

    fn apply_rules(&mut self, options: RuleOptions, require_same_layout: bool) {
        self.room.rules.options = options;
        self.room.rules.require_same_layout = require_same_layout;
        self.room.rules.rules_revision = self.room.rules.rules_revision.saturating_add(1);
        self.touch();
    }

    pub(crate) fn host_set_settings(&mut self, settings: RoomSettings) -> Result<(), ErrorCode> {
        if !matches!(self.room.phase, Phase::Idle | Phase::Finished) {
            return Err(ErrorCode::WrongPhase);
        }
        self.room.settings = settings;
        if settings.pick == PickMode::Host && self.room.phase == Phase::Idle {
            self.room.picker = self.host_seat;
        }
        self.touch();
        Ok(())
    }

    pub(crate) fn host_next_round(&mut self) -> Result<(), ErrorCode> {
        if self.room.phase != Phase::Finished {
            return Err(ErrorCode::WrongPhase);
        }
        self.advance_round();
        Ok(())
    }

    fn host_on_have(
        &mut self,
        from: Seat,
        attempt_id: AttemptId,
        available: bool,
        reason: Option<ErrorCode>,
    ) {
        if self.room.phase != Phase::Proposed || self.current_attempt() != Some(attempt_id) {
            return;
        }
        if let Some(view) = self.seat_mut(from) {
            view.have = Some(available);
        }
        self.touch();
        if !available {
            self.withdraw(reason.unwrap_or(ErrorCode::ChartNotFound), Some(from));
            return;
        }
        let eligible = self.eligible_seats();
        if eligible.iter().all(|seat| self.seat(*seat).is_some_and(|v| v.have == Some(true))) {
            self.room.phase = Phase::Confirm;
            let reserved = match self.att_mut() {
                Some(att) => {
                    att.have_dl = None;
                    att.reserve_ready.then_some(att.picker)
                }
                None => None,
            };
            if let Some(picker) = reserved
                && let Some(v) = self.seat_mut(picker)
            {
                v.ready = true;
            }
            self.check_all_ready();
        }
    }

    fn check_all_ready(&mut self) {
        if self.room.phase != Phase::Confirm {
            return;
        }
        let eligible = self.eligible_seats();
        if eligible.len() >= 2
            && eligible.iter().all(|seat| self.seat(*seat).is_some_and(|v| v.ready))
        {
            self.enter_starting(eligible);
        }
    }

    // ---------------------------------------------------------------------------------------
    // Withdrawing, aborting
    // ---------------------------------------------------------------------------------------

    /// Drops the attempt back to `Idle`. `round` and `picker` are kept.
    pub(crate) fn drop_attempt(&mut self, reason: AbortReason) {
        let pending = {
            let host = self.hs();
            host.att = None;
            host.result_dl.clear();
            host.resume_dl.clear();
            host.pings.stop();
            host.pending_rules.take()
        };
        self.room.attempt = None;
        self.room.phase = Phase::Idle;
        self.room.notice = Some(reason);
        self.clear_seats();
        self.plays.reset();
        if let Some((options, same)) = pending {
            self.apply_rules(options, same);
        }
        self.touch();
    }

    fn clear_seats(&mut self) {
        let gone: Vec<Seat> = std::mem::take(&mut self.hs().gone).into_iter().collect();
        for seat in gone {
            self.remove_seat(seat);
        }
        for seat in &mut self.room.seats {
            seat.have = None;
            seat.ready = false;
            seat.start = None;
            seat.result = None;
        }
    }

    fn remove_seat(&mut self, seat: Seat) {
        self.room.seats.retain(|v| v.seat != seat);
        self.room.scores.retain(|s| s.seat != seat);
        if self.room.picker == seat {
            self.room.picker = self.host_seat;
        }
        self.hs().seat_reqs.remove(&seat);
        self.hs().unconfirmed.remove(&seat);
    }

    pub(crate) fn withdraw(&mut self, code: ErrorCode, seat: Option<Seat>) {
        self.drop_attempt(AbortReason { code, seat, stage: None });
    }

    /// Aborts a start before the release is decided: every player is told to drop its
    /// reservation and confirms.
    pub(crate) fn host_abort(
        &mut self,
        code: ErrorCode,
        seat: Option<Seat>,
        stage: Option<StartStage>,
    ) {
        if self.room.phase != Phase::Starting {
            return;
        }
        let reason = AbortReason { code, seat, stage };
        let Some(attempt_id) = self.current_attempt() else { return };
        let now = self.now;
        let waiting: BTreeSet<Seat> = self.players().into_iter().collect();
        let (confirm, resend) = (self.cfg.timeouts.abort_confirm, self.cfg.timeouts.resend);
        if let Some(att) = self.att_mut() {
            att.prepare_dl = None;
            att.load_dl = None;
            att.started_dl = None;
            att.releases.clear();
            att.own_release = None;
            att.abort = Some(AbortRun {
                reason,
                waiting,
                deadline: plus(now, confirm),
                next_resend: plus(now, resend),
            });
        }
        self.hs().pings.stop();
        self.room.phase = Phase::Aborting;
        self.touch();
        self.host_send(Recipient::All, PeerMessage::Abort { attempt_id, reason });
    }

    fn host_on_aborted(&mut self, from: Seat, attempt_id: AttemptId) {
        if self.hs().unconfirmed.get(&from).is_some_and(|(id, _)| *id == attempt_id) {
            self.hs().unconfirmed.remove(&from);
            if let Some(view) = self.seat_mut(from)
                && view.link == SeatLink::Unconfirmed
            {
                view.link = SeatLink::Connected;
            }
            self.touch();
        }
        if self.room.phase != Phase::Aborting || self.current_attempt() != Some(attempt_id) {
            return;
        }
        let done = self.att_mut().and_then(|att| att.abort.as_mut()).is_some_and(|run| {
            run.waiting.remove(&from);
            run.waiting.is_empty()
        });
        if done {
            self.finish_abort();
        }
    }

    /// Every confirmation is in, or the time is up: the attempt is gone.
    fn finish_abort(&mut self) {
        let Some(att) = self.att_mut() else { return };
        let Some(run) = att.abort.take() else { return };
        let attempt_id = att.id;
        for seat in run.waiting {
            if seat == self.my_seat {
                continue;
            }
            if let Some(view) = self.seat_mut(seat) {
                view.link = SeatLink::Unconfirmed;
            }
            self.hs().unconfirmed.insert(seat, (attempt_id, run.reason));
        }
        self.drop_attempt(run.reason);
    }

    // ---------------------------------------------------------------------------------------
    // The start procedure
    // ---------------------------------------------------------------------------------------

    fn enter_starting(&mut self, players: Vec<Seat>) {
        let now = self.now;
        let seed = (self.ids)() & ((1u64 << 48) - 1);
        let bms_seed = (self.ids)();
        let prepare_dl = plus(now, self.cfg.timeouts.prepare);
        let Some(attempt_id) = self.current_attempt() else { return };
        if let Some(att) = self.att_mut() {
            att.prepare_dl = Some(prepare_dl);
        }
        for seat in &mut self.room.seats {
            seat.start = players.contains(&seat.seat).then_some(SeatStart::PrepareWait);
        }
        let Some(attempt) = self.room.attempt.as_mut() else { return };
        attempt.stage = Some(StartStage::Preparing);
        attempt.players = players.clone();
        let (sha256, rules_revision) = (attempt.chart.sha256.clone(), attempt.rules_revision);
        self.room.phase = Phase::Starting;
        self.hs().pings.start(now);
        self.touch();
        self.host_send(
            Recipient::All,
            PeerMessage::Prepare {
                attempt_id,
                sha256,
                rules_revision,
                players,
                seed,
                bms_random_seed: bms_seed,
            },
        );
        self.send_pings();
    }

    fn other_players(&self) -> Vec<Seat> {
        self.players().into_iter().filter(|s| *s != self.my_seat).collect()
    }

    fn send_pings(&mut self) {
        let targets = self.other_players();
        let (now, interval, count) =
            (self.now, self.cfg.timeouts.ping_interval, self.cfg.timeouts.ping_count);
        if let Some(id) = self.hs().pings.due(now, &targets, interval, count) {
            for seat in targets {
                self.host_send(Recipient::Seat(seat), PeerMessage::Ping { id });
            }
        }
    }

    fn start_of(&self, seat: Seat) -> Option<SeatStart> {
        self.seat(seat).and_then(|v| v.start)
    }

    fn set_start(&mut self, seat: Seat, start: SeatStart) {
        if let Some(view) = self.seat_mut(seat) {
            view.start = Some(start);
        }
        self.touch();
    }

    fn all_players_at(&self, start: SeatStart) -> bool {
        let players = self.players();
        !players.is_empty() && players.iter().all(|seat| self.start_of(*seat) == Some(start))
    }

    fn in_stage(&self, attempt_id: AttemptId, stage: StartStage) -> bool {
        self.room.phase == Phase::Starting
            && self.current_attempt() == Some(attempt_id)
            && self.stage() == Some(stage)
    }

    fn host_on_prepared(&mut self, from: Seat, attempt_id: AttemptId) {
        if !self.in_stage(attempt_id, StartStage::Preparing)
            || self.start_of(from) != Some(SeatStart::PrepareWait)
        {
            return;
        }
        self.set_start(from, SeatStart::Prepared);
        if self.all_players_at(SeatStart::Prepared) {
            let load_dl = plus(self.now, self.cfg.timeouts.load);
            if let Some(att) = self.att_mut() {
                att.prepare_dl = None;
                att.load_dl = Some(load_dl);
            }
            if let Some(a) = self.room.attempt.as_mut() {
                a.stage = Some(StartStage::Loading);
            }
            for seat in self.players() {
                self.set_start(seat, SeatStart::Loading);
            }
            self.host_send(Recipient::All, PeerMessage::Load { attempt_id });
        }
    }

    fn host_on_start_failed(&mut self, from: Seat, attempt_id: AttemptId, error: ErrorCode) {
        if self.room.phase != Phase::Starting || self.current_attempt() != Some(attempt_id) {
            return;
        }
        match self.stage() {
            Some(stage @ (StartStage::Preparing | StartStage::Loading)) => {
                self.host_abort(error, Some(from), Some(stage));
            }
            Some(StartStage::Released) if self.start_of(from) != Some(SeatStart::Started) => {
                self.void_attempt(AbortReason {
                    code: error,
                    seat: Some(from),
                    stage: Some(StartStage::Released),
                });
            }
            Some(StartStage::Released) => {}
            None => {}
        }
    }

    fn host_on_start_ready(&mut self, from: Seat, attempt_id: AttemptId, play_id: PlayId) {
        if !self.in_stage(attempt_id, StartStage::Loading)
            || self.start_of(from) != Some(SeatStart::Loading)
        {
            return;
        }
        match self.plays.recs.get(&from) {
            // The `PlayStart` is on its way (two sends need not arrive in order): keep this.
            None => {
                if let Some(att) = self.att_mut() {
                    att.early_ready.insert(from, play_id);
                }
                return;
            }
            Some(rec) if rec.play_id != play_id => {
                self.host_abort(ErrorCode::Failed, Some(from), Some(StartStage::Loading));
                return;
            }
            Some(_) => {}
        }
        self.set_start(from, SeatStart::Held);
        if self.all_players_at(SeatStart::Held) {
            self.decide_release();
        }
    }

    /// Every player holds: the release is decided and its times planned.
    fn decide_release(&mut self) {
        let Some(attempt_id) = self.current_attempt() else { return };
        let now = self.now;
        let others = self.other_players();
        let one_way: Vec<(Seat, Duration)> =
            others.iter().map(|&seat| (seat, self.hs().pings.one_way(seat))).collect();
        let plan = release_plan(&one_way);
        let started_dl = plus(now, self.cfg.timeouts.started);
        let i_play = self.players().contains(&self.my_seat);
        if let Some(att) = self.att_mut() {
            att.load_dl = None;
            att.started_dl = Some(started_dl);
            att.released_at = Some(now);
            att.releases = plan
                .to
                .iter()
                .filter(|(_, wait)| !wait.is_zero())
                .map(|&(seat, wait)| (seat, plus(now, wait)))
                .collect();
            att.own_release = (i_play && !plan.own.is_zero()).then_some(plus(now, plan.own));
        }
        self.hs().pings.stop();
        if let Some(a) = self.room.attempt.as_mut() {
            a.stage = Some(StartStage::Released);
        }
        self.touch();
        for (seat, wait) in plan.to {
            if wait.is_zero() {
                self.send_release(attempt_id, seat);
            }
        }
        if i_play && plan.own.is_zero() {
            self.send_release(attempt_id, self.my_seat);
        }
    }

    fn send_release(&mut self, attempt_id: AttemptId, seat: Seat) {
        self.set_start(seat, SeatStart::Released);
        let lead_ms = self.cfg.timeouts.lead_ms;
        self.host_send(Recipient::Seat(seat), PeerMessage::Release { attempt_id, lead_ms });
    }

    fn host_on_started(&mut self, from: Seat, attempt_id: AttemptId, play_id: PlayId) {
        if !self.in_stage(attempt_id, StartStage::Released)
            || self.start_of(from) != Some(SeatStart::Released)
            || self.plays.recs.get(&from).is_none_or(|rec| rec.play_id != play_id)
        {
            return;
        }
        self.set_start(from, SeatStart::Started);
        if self.all_players_at(SeatStart::Started) {
            self.enter_playing();
        }
    }

    fn enter_playing(&mut self) {
        let lead = Duration::from_millis(u64::from(self.cfg.timeouts.lead_ms));
        let grace = self.cfg.timeouts.result_grace;
        let now = self.now;
        let released_at = self.att_mut().and_then(|att| {
            att.started_dl = None;
            att.released_at
        });
        let base = released_at.unwrap_or(now);
        let mut deadlines = Vec::new();
        for seat in self.players() {
            let end = self.plays.recs.get(&seat).map_or(0, |rec| rec.end_time_us).max(0);
            let end = Duration::from_micros(u64::try_from(end).unwrap_or(0));
            deadlines.push((seat, plus(plus(plus(base, lead), end), grace)));
        }
        self.hs().result_dl.extend(deadlines);
        if let Some(a) = self.room.attempt.as_mut() {
            a.stage = None;
        }
        self.room.phase = Phase::Playing;
        self.touch();
    }

    // ---------------------------------------------------------------------------------------
    // Void attempts
    // ---------------------------------------------------------------------------------------

    /// The attempt does not count. Seats that have not started are told to drop their wait;
    /// seats that did start keep playing.
    pub(crate) fn void_attempt(&mut self, reason: AbortReason) {
        let Some(attempt_id) = self.current_attempt() else { return };
        let unstarted: Vec<Seat> = if self.stage() == Some(StartStage::Released) {
            self.players()
                .into_iter()
                .filter(|s| self.start_of(*s) != Some(SeatStart::Started))
                .collect()
        } else {
            Vec::new()
        };
        if let Some(att) = self.att_mut() {
            att.prepare_dl = None;
            att.load_dl = None;
            att.started_dl = None;
            att.releases.clear();
            att.own_release = None;
        }
        let host = self.hs();
        host.result_dl.clear();
        host.resume_dl.clear();
        host.pings.stop();
        if let Some(a) = self.room.attempt.as_mut() {
            a.outcome = Some(Outcome::Void { reason });
            a.stage = None;
        }
        self.room.phase = Phase::Finished;
        self.room.notice = Some(reason);
        self.touch();
        for seat in unstarted {
            self.host_send(Recipient::Seat(seat), PeerMessage::Abort { attempt_id, reason });
        }
        self.maybe_auto_next();
    }

    fn void_started_timeout(&mut self) {
        let seat =
            self.players().into_iter().find(|s| self.start_of(*s) != Some(SeatStart::Started));
        let disconnected =
            seat.and_then(|s| self.seat(s)).is_some_and(|v| v.link != SeatLink::Connected);
        let code = if disconnected { ErrorCode::Disconnected } else { ErrorCode::Timeout };
        self.void_attempt(AbortReason { code, seat, stage: Some(StartStage::Released) });
    }

    // ---------------------------------------------------------------------------------------
    // Plays
    // ---------------------------------------------------------------------------------------

    /// The decision part of a play message (the display part is in `play.rs`).
    pub(crate) fn host_on_play(&mut self, from: Seat, message: &PeerMessage) {
        let attempt_id = match message {
            PeerMessage::PlayStart { attempt_id, .. }
            | PeerMessage::PlayEnd { attempt_id, .. }
            | PeerMessage::Result { attempt_id, .. } => *attempt_id,
            _ => return,
        };
        if self.current_attempt() != Some(attempt_id) {
            return;
        }
        // A seat that sends its end or result again did not see the state that settles it.
        if from != self.my_seat
            && matches!(message, PeerMessage::PlayEnd { .. } | PeerMessage::Result { .. })
            && (self.room.phase == Phase::Finished
                || self
                    .host
                    .as_ref()
                    .and_then(|h| h.att.as_ref())
                    .is_some_and(|a| a.fin.contains_key(&from)))
        {
            self.send_state_to(from);
        }
        match message {
            PeerMessage::PlayStart { start, .. } => self.host_check_play_start(from, start.play_id),
            PeerMessage::PlayEnd { play_id, reason: PlayEndReason::Aborted, .. } => {
                if self.plays.recs.get(&from).is_none_or(|rec| rec.play_id != *play_id) {
                    return;
                }
                match (self.room.phase, self.stage()) {
                    (Phase::Starting, Some(StartStage::Loading)) => {
                        if matches!(self.start_of(from), Some(SeatStart::Loading | SeatStart::Held))
                        {
                            self.host_abort(
                                ErrorCode::Interrupted,
                                Some(from),
                                Some(StartStage::Loading),
                            );
                        }
                    }
                    (Phase::Starting, Some(StartStage::Released)) => {
                        if self.start_of(from) != Some(SeatStart::Started) {
                            self.void_attempt(AbortReason {
                                code: ErrorCode::Interrupted,
                                seat: Some(from),
                                stage: Some(StartStage::Released),
                            });
                        }
                    }
                    (Phase::Playing, _) => self.set_fin(from, Fin::Forfeit),
                    _ => {}
                }
            }
            PeerMessage::Result { result, .. }
                if self.room.phase == Phase::Playing
                    && self
                        .plays
                        .recs
                        .get(&from)
                        .is_some_and(|rec| rec.play_id == result.play_id) =>
            {
                self.set_fin(from, Fin::Result);
            }
            _ => {}
        }
    }

    /// Checks a registered play against the attempt and the room rules.
    fn host_check_play_start(&mut self, from: Seat, play_id: PlayId) {
        if !(self.room.phase == Phase::Starting && self.stage() == Some(StartStage::Loading))
            || self.start_of(from) != Some(SeatStart::Loading)
        {
            return;
        }
        let Some(rec) = self.plays.recs.get_mut(&from) else { return };
        if rec.play_id != play_id || rec.checked {
            return;
        }
        rec.checked = true;
        let sha = self.room.attempt.as_ref().map(|a| a.chart.sha256.clone()).unwrap_or_default();
        let chart_ok = same_sha(&rec.chart_sha, &sha);
        let applied = rec.applied.clone();
        let lane_hash = rec.lane_hash.clone();
        let stage = Some(StartStage::Loading);
        if !chart_ok {
            self.host_abort(ErrorCode::ChartMismatch, Some(from), stage);
        } else if self.room.rules.check(&applied).is_err() {
            self.host_abort(ErrorCode::RulesViolation, Some(from), stage);
        } else if self.room.rules.require_same_layout {
            let others_differ = self
                .plays
                .recs
                .iter()
                .any(|(seat, rec)| *seat != from && rec.checked && rec.lane_hash != lane_hash);
            if lane_hash.is_none() || others_differ {
                self.host_abort(ErrorCode::LayoutMismatch, Some(from), stage);
            }
        }
        if self.room.phase == Phase::Starting
            && let Some(attempt_id) = self.current_attempt()
            && let Some(early) = self.att_mut().and_then(|a| a.early_ready.remove(&from))
        {
            self.host_on_start_ready(from, attempt_id, early);
        }
    }

    fn set_fin(&mut self, seat: Seat, fin: Fin) {
        let Some(att) = self.att_mut() else { return };
        if att.fin.contains_key(&seat) {
            return;
        }
        att.fin.insert(seat, fin);
        let result = match self.plays.recs.get(&seat) {
            Some(rec) => SeatResult {
                play_id: rec.play_id,
                ex: match (fin, &rec.result) {
                    (Fin::Result, Some(result)) => result.ex,
                    _ => rec.track.ex_score(),
                },
                max_ex: rec.total_notes.saturating_mul(2),
                rule_mode: rec.rule_mode.clone(),
                ln_policy: rec.ln_policy.clone(),
                clear: if fin == Fin::Result { rec.result.as_ref().map(|r| r.clear) } else { None },
                forfeited: fin == Fin::Forfeit,
            },
            None => SeatResult {
                play_id: PlayId(0),
                ex: 0,
                max_ex: 0,
                rule_mode: String::new(),
                ln_policy: String::new(),
                clear: None,
                forfeited: fin == Fin::Forfeit,
            },
        };
        if let Some(view) = self.seat_mut(seat) {
            view.result = Some(result);
        }
        let host = self.hs();
        host.result_dl.remove(&seat);
        host.resume_dl.remove(&seat);
        self.touch();
        self.try_decide();
    }

    fn try_decide(&mut self) {
        if self.room.phase != Phase::Playing {
            return;
        }
        let Some(attempt) = self.room.attempt.clone() else { return };
        let Some(att) = self.host.as_ref().and_then(|h| h.att.as_ref()) else { return };
        if !attempt.players.iter().all(|seat| att.fin.contains_key(seat)) {
            return;
        }
        let fin = att.fin.clone();
        let ex_of = |seat: &Seat| {
            self.seat(*seat).and_then(|v| v.result.as_ref()).map_or(0, |result| result.ex)
        };
        let forfeits: Vec<Seat> =
            attempt.players.iter().copied().filter(|s| fin[s] == Fin::Forfeit).collect();
        let standing: Vec<Seat> =
            attempt.players.iter().copied().filter(|s| fin[s] != Fin::Forfeit).collect();
        let best = standing.iter().map(ex_of).max().unwrap_or(0);
        let top: Vec<Seat> = standing.iter().copied().filter(|s| ex_of(s) == best).collect();
        let winner = if top.len() == 1 { Some(top[0]) } else { None };
        let outcome = Outcome::Decided { winner, forfeits };
        let results: Vec<(Seat, SeatResult)> = attempt
            .players
            .iter()
            .filter_map(|seat| {
                self.seat(*seat).and_then(|v| v.result.clone()).map(|result| (*seat, result))
            })
            .collect();
        let round = self.room.round;
        self.room.history.push(RoundRecord {
            round,
            chart: attempt.chart.clone(),
            outcome: outcome.clone(),
            results,
        });
        match winner {
            Some(seat) => {
                if let Some(score) = self.room.scores.iter_mut().find(|s| s.seat == seat) {
                    score.wins = score.wins.saturating_add(1);
                } else {
                    self.room.scores.push(Score { seat, wins: 1 });
                }
            }
            None => self.room.draws = self.room.draws.saturating_add(1),
        }
        if self.room.settings.rounds == 0 && self.room.history.len() > MAX_HISTORY {
            self.room.history.remove(0);
        }
        if let Some(a) = self.room.attempt.as_mut() {
            a.outcome = Some(outcome);
            a.stage = None;
        }
        self.room.phase = Phase::Finished;
        let host = self.hs();
        host.result_dl.clear();
        host.resume_dl.clear();
        self.touch();
        self.maybe_auto_next();
    }

    /// The result of `seat` did not arrive in time.
    fn on_result_deadline(&mut self, seat: Seat) {
        let complete = self
            .plays
            .recs
            .get(&seat)
            .is_some_and(|rec| !rec.gap && rec.track.past_notes() == rec.total_notes);
        let others_forfeit = self
            .host
            .as_ref()
            .and_then(|h| h.att.as_ref())
            .is_some_and(|att| att.fin.iter().any(|(s, f)| *s != seat && *f == Fin::Forfeit));
        if complete {
            self.set_fin(seat, Fin::Track);
        } else if others_forfeit {
            self.set_fin(seat, Fin::Missing);
        } else {
            self.void_attempt(AbortReason {
                code: ErrorCode::ResultMissing,
                seat: Some(seat),
                stage: None,
            });
        }
    }

    // ---------------------------------------------------------------------------------------
    // Rounds
    // ---------------------------------------------------------------------------------------

    pub(crate) fn next_round_plan(&self) -> RoundPlan {
        let decided = matches!(
            self.room.attempt.as_ref().and_then(|a| a.outcome.as_ref()),
            Some(Outcome::Decided { .. })
        );
        if !decided {
            return RoundPlan {
                round: self.room.round,
                picker: self.room.picker,
                new_match: false,
            };
        }
        let rounds = self.room.settings.rounds;
        if rounds > 0 && u32::try_from(self.room.history.len()).unwrap_or(u32::MAX) >= rounds {
            return RoundPlan { round: 1, picker: self.host_seat, new_match: true };
        }
        let picker = match self.room.settings.pick {
            PickMode::Host => self.host_seat,
            PickMode::Alternate | PickMode::Rotate | PickMode::Unknown => {
                let seats: Vec<Seat> = self
                    .room
                    .seats
                    .iter()
                    .filter(|v| v.link == SeatLink::Connected)
                    .map(|v| v.seat)
                    .collect();
                next_after(self.room.picker, &seats).unwrap_or(self.host_seat)
            }
        };
        RoundPlan { round: self.room.round.saturating_add(1), picker, new_match: false }
    }

    /// Goes on to the next selection.
    pub(crate) fn advance_round(&mut self) {
        let plan = self.next_round_plan();
        if plan.new_match {
            self.room.session_id = SessionId::from_u64((self.ids)());
            for score in &mut self.room.scores {
                score.wins = 0;
            }
            self.room.draws = 0;
            self.room.history.clear();
        }
        self.room.round = plan.round;
        self.room.picker = plan.picker;
        let host = self.hs();
        host.left_select.clear();
        host.att = None;
        host.result_dl.clear();
        host.resume_dl.clear();
        let pending = host.pending_rules.take();
        self.room.attempt = None;
        self.room.phase = Phase::Idle;
        self.clear_seats();
        self.plays.reset();
        if let Some((options, same)) = pending {
            self.apply_rules(options, same);
        }
        if self.seat(self.room.picker).is_none() {
            self.room.picker = self.host_seat;
        }
        self.touch();
    }

    // ---------------------------------------------------------------------------------------
    // Seats coming and going
    // ---------------------------------------------------------------------------------------

    pub(crate) fn host_on_joined(&mut self, seat: Seat, name: String) {
        let capacity = usize::from(self.cfg.capacity);
        if seat == 0 || usize::from(seat) > capacity {
            return;
        }
        if self.seat(seat).is_none() && self.room.seats.len() >= capacity {
            return;
        }
        match self.seat_mut(seat) {
            Some(view) => {
                view.name = name.clone();
                view.link = SeatLink::Connected;
            }
            None => {
                self.room.seats.push(new_seat(seat, &name, false));
                self.room.seats.sort_by_key(|v| v.seat);
                self.room.scores.push(Score { seat, wins: 0 });
                self.room.scores.sort_by_key(|s| s.seat);
            }
        }
        let host = self.hs();
        host.unconfirmed.remove(&seat);
        host.gone.remove(&seat);
        if let Some(before) = host.member_epochs.remove(&seat) {
            host.old_member_epochs.entry(seat).or_default().push(before);
        }
        host.seat_reqs.remove(&seat);
        self.touch();
        let hello = PeerMessage::Hello {
            protocol: PROTOCOL,
            version: self.cfg.version.clone(),
            name: self.cfg.my_name.clone(),
            caps: vec![cap::START_TRANSACTION.to_string(), cap::ROOM_OPTIONS.to_string()],
            epoch: self.start_epoch,
        };
        self.host_send(Recipient::Seat(seat), hello);
        self.send_state_to(seat);
    }

    pub(crate) fn host_on_disconnected(&mut self, seat: Seat) {
        let Some(view) = self.seat_mut(seat) else { return };
        if view.link == SeatLink::Connected {
            view.link = SeatLink::Disconnected;
        }
        self.touch();
        self.host_seat_gone(seat, false);
    }

    pub(crate) fn host_on_left(&mut self, seat: Seat) {
        if self.seat(seat).is_none() {
            return;
        }
        if let Some(view) = self.seat_mut(seat) {
            view.link = SeatLink::Disconnected;
        }
        self.hs().seat_reqs.remove(&seat);
        self.hs().unconfirmed.remove(&seat);
        self.host_seat_gone(seat, true);
        if self.room.attempt.is_none() {
            self.remove_seat(seat);
        } else {
            self.hs().gone.insert(seat);
        }
        self.touch();
    }

    /// A seat dropped or left.
    fn host_seat_gone(&mut self, seat: Seat, left: bool) {
        let is_player = self.players().contains(&seat);
        match (self.room.phase, self.stage()) {
            (Phase::Proposed | Phase::Confirm, _) => {
                let remaining = self.eligible_seats().len();
                if self.att_picker() == Some(seat) || remaining < 2 {
                    self.withdraw(ErrorCode::Disconnected, Some(seat));
                } else if let Some(view) = self.seat_mut(seat) {
                    view.ready = false;
                }
            }
            (Phase::Starting, Some(stage @ (StartStage::Preparing | StartStage::Loading))) => {
                if is_player {
                    self.host_abort(ErrorCode::Disconnected, Some(seat), Some(stage));
                }
            }
            (Phase::Starting, Some(StartStage::Released)) => {
                if left && is_player && self.start_of(seat) != Some(SeatStart::Started) {
                    self.void_attempt(AbortReason {
                        code: ErrorCode::Disconnected,
                        seat: Some(seat),
                        stage: Some(StartStage::Released),
                    });
                }
            }
            (Phase::Aborting, _) => {
                if left {
                    let done =
                        self.att_mut().and_then(|att| att.abort.as_mut()).is_some_and(|run| {
                            run.waiting.remove(&seat);
                            run.waiting.is_empty()
                        });
                    if done {
                        self.finish_abort();
                    }
                }
            }
            (Phase::Playing, _) => {
                let open = self
                    .host
                    .as_ref()
                    .and_then(|h| h.att.as_ref())
                    .is_some_and(|att| !att.fin.contains_key(&seat));
                if is_player && open {
                    if left {
                        self.set_fin(seat, Fin::Forfeit);
                    } else {
                        let dl = plus(self.now, self.cfg.timeouts.play_resume);
                        self.hs().resume_dl.insert(seat, dl);
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn host_on_resumed(&mut self, seat: Seat) {
        let Some(view) = self.seat_mut(seat) else { return };
        if view.link == SeatLink::Disconnected {
            view.link = SeatLink::Connected;
        }
        self.hs().resume_dl.remove(&seat);
        self.touch();
        self.send_state_to(seat);
        self.resend_abort_to(seat);
    }

    pub(crate) fn host_on_connection_lost(&mut self) {
        let now = self.now;
        let resume = self.cfg.timeouts.host_resume;
        let me = self.my_seat;
        self.reconnecting = true;
        {
            let host = self.hs();
            host.lost_at.get_or_insert(now);
            host.host_resume_dl = Some(plus(now, resume));
        }
        match (self.room.phase, self.stage()) {
            (Phase::Proposed | Phase::Confirm, _) => {
                self.withdraw(ErrorCode::Disconnected, Some(me))
            }
            (Phase::Starting, Some(StartStage::Preparing | StartStage::Loading))
            | (Phase::Aborting, _) => {
                let Some(attempt_id) = self.current_attempt() else { return };
                let reason = AbortReason {
                    code: ErrorCode::Disconnected,
                    seat: Some(me),
                    stage: self.stage(),
                };
                let others = self.other_players();
                self.local_on_abort(attempt_id, reason);
                for seat in others {
                    if let Some(view) = self.seat_mut(seat) {
                        view.link = SeatLink::Unconfirmed;
                    }
                    self.hs().unconfirmed.insert(seat, (attempt_id, reason));
                }
                self.drop_attempt(reason);
            }
            _ => {}
        }
    }

    pub(crate) fn host_on_connection_resumed(&mut self, connected: Vec<Seat>) {
        self.reconnecting = false;
        let now = self.now;
        let play_resume = self.cfg.timeouts.play_resume;
        let lost_at = {
            let host = self.hs();
            host.host_resume_dl = None;
            host.lost_at.take()
        };
        let me = self.my_seat;
        for view in &mut self.room.seats {
            if view.seat == me || view.link == SeatLink::Unconfirmed {
                continue;
            }
            view.link = if connected.contains(&view.seat) {
                SeatLink::Connected
            } else {
                SeatLink::Disconnected
            };
        }
        self.touch();
        if let Some(lost_at) = lost_at {
            match (self.room.phase, self.stage()) {
                (Phase::Starting, Some(StartStage::Released)) => {
                    let late = self.att_deadline(|a| a.started_dl).is_some_and(|dl| now >= dl);
                    if late {
                        self.void_started_timeout();
                    }
                }
                (Phase::Playing, _) if now.saturating_duration_since(lost_at) >= play_resume => {
                    let others_here =
                        self.players().iter().any(|s| *s != me && connected.contains(s));
                    if others_here {
                        // The host was away for longer than the limit: it forfeits even when its own
                        // play had ended while it was away.
                        if let Some(att) = self.att_mut() {
                            att.fin.remove(&me);
                        }
                        self.set_fin(me, Fin::Forfeit);
                    } else {
                        self.void_attempt(AbortReason {
                            code: ErrorCode::Disconnected,
                            seat: Some(me),
                            stage: None,
                        });
                    }
                }
                _ => {}
            }
        }
        let unconfirmed: Vec<Seat> = self.hs().unconfirmed.keys().copied().collect();
        for seat in unconfirmed {
            self.resend_abort_to(seat);
        }
    }

    // ---------------------------------------------------------------------------------------
    // Deadlines
    // ---------------------------------------------------------------------------------------

    pub(crate) fn host_deadlines(&self, with_beat: bool) -> Vec<Instant> {
        let Some(host) = self.host.as_ref() else { return Vec::new() };
        let mut all = Vec::new();
        if with_beat && !self.reconnecting && self.others_connected() {
            all.extend(host.beat_at);
        }
        all.extend(host.host_resume_dl);
        let suspended = host.lost_at.is_some();
        if let Some(att) = &host.att {
            all.extend(att.have_dl);
            all.extend(att.prepare_dl);
            all.extend(att.load_dl);
            if !suspended {
                all.extend(att.started_dl);
            }
            all.extend(att.releases.iter().map(|&(_, at)| at));
            all.extend(att.own_release);
            if let Some(run) = &att.abort {
                all.push(run.deadline);
                if run.next_resend < run.deadline {
                    all.push(run.next_resend);
                }
            }
        }
        if !suspended {
            all.extend(host.result_dl.values().copied());
            all.extend(host.resume_dl.values().copied());
        }
        if self.room.phase == Phase::Starting && self.stage() != Some(StartStage::Released) {
            all.extend(host.pings.next_at);
        }
        all
    }

    pub(crate) fn host_timers(&mut self) {
        if self.host.is_none() {
            return;
        }
        let now = self.now;
        let due = |dl: Option<Instant>| dl.is_some_and(|dl| now >= dl);
        let suspended = self.hs().lost_at.is_some();
        self.beat_timer();
        if due(self.hs().host_resume_dl) {
            self.hs().host_resume_dl = None;
            self.close(CloseReason::HostLost);
            return;
        }
        if due(self.att_deadline(|a| a.have_dl)) {
            if let Some(att) = self.att_mut() {
                att.have_dl = None;
            }
            if self.room.phase == Phase::Proposed {
                let missing = self
                    .eligible_seats()
                    .into_iter()
                    .find(|seat| self.seat(*seat).is_some_and(|v| v.have.is_none()));
                self.withdraw(ErrorCode::ChartNotFound, missing);
            }
        }
        if due(self.att_deadline(|a| a.prepare_dl)) {
            if let Some(att) = self.att_mut() {
                att.prepare_dl = None;
            }
            let seat = self.first_start_not(&[SeatStart::Prepared]);
            self.host_abort(ErrorCode::Timeout, seat, Some(StartStage::Preparing));
        }
        if due(self.att_deadline(|a| a.load_dl)) {
            if let Some(att) = self.att_mut() {
                att.load_dl = None;
            }
            let seat = self.first_start_not(&[SeatStart::Held]);
            self.host_abort(ErrorCode::Timeout, seat, Some(StartStage::Loading));
        }
        self.release_timers();
        if !suspended && due(self.att_deadline(|a| a.started_dl)) {
            if let Some(att) = self.att_mut() {
                att.started_dl = None;
            }
            if self.room.phase == Phase::Starting {
                self.void_started_timeout();
            }
        }
        self.abort_timers();
        if self.room.phase == Phase::Starting && self.stage() != Some(StartStage::Released) {
            self.send_pings();
        }
        if !suspended {
            let results: Vec<Seat> = self
                .hs()
                .result_dl
                .iter()
                .filter(|&(_, &dl)| now >= dl)
                .map(|(&seat, _)| seat)
                .collect();
            for seat in results {
                self.hs().result_dl.remove(&seat);
                if self.room.phase == Phase::Playing {
                    self.on_result_deadline(seat);
                }
            }
            let resumes: Vec<Seat> = self
                .hs()
                .resume_dl
                .iter()
                .filter(|&(_, &dl)| now >= dl)
                .map(|(&seat, _)| seat)
                .collect();
            for seat in resumes {
                self.hs().resume_dl.remove(&seat);
                if self.room.phase == Phase::Playing {
                    self.set_fin(seat, Fin::Forfeit);
                }
            }
        }
    }

    /// Sends the releases whose time has come.
    fn release_timers(&mut self) {
        let now = self.now;
        let Some(attempt_id) = self.current_attempt() else { return };
        let Some(att) = self.att_mut() else { return };
        let mut ready = Vec::new();
        att.releases.retain(|&(seat, at)| {
            if now >= at {
                ready.push(seat);
                false
            } else {
                true
            }
        });
        let own_due = att.own_release.is_some_and(|at| now >= at);
        if own_due {
            att.own_release = None;
        }
        for seat in ready {
            self.send_release(attempt_id, seat);
        }
        if own_due {
            self.send_release(attempt_id, self.my_seat);
        }
    }

    fn abort_timers(&mut self) {
        let now = self.now;
        let resend = self.cfg.timeouts.resend;
        let Some(att) = self.host.as_mut().and_then(|h| h.att.as_mut()) else { return };
        let attempt_id = att.id;
        let Some(run) = att.abort.as_mut() else { return };
        if now >= run.deadline {
            self.finish_abort();
            return;
        }
        if now >= run.next_resend {
            run.next_resend = plus(now, resend);
            let reason = run.reason;
            let targets: Vec<Seat> =
                run.waiting.iter().copied().filter(|s| *s != self.my_seat).collect();
            for seat in targets {
                self.host_send(Recipient::Seat(seat), PeerMessage::Abort { attempt_id, reason });
            }
        }
    }

    /// The smallest player seat whose start is not one of `ok`.
    fn first_start_not(&self, ok: &[SeatStart]) -> Option<Seat> {
        self.players()
            .into_iter()
            .find(|seat| !self.start_of(*seat).is_some_and(|start| ok.contains(&start)))
    }
}

impl Session {
    fn others_connected(&self) -> bool {
        self.room.seats.iter().any(|v| v.seat != self.my_seat && v.link != SeatLink::Disconnected)
    }

    /// Arms the first `Beat`.
    pub(crate) fn host_boot(&mut self) {
        let at = plus(self.now, self.cfg.timeouts.heartbeat);
        self.hs().beat_at = Some(at);
    }

    /// Sends the `Beat` when it is due: the latest `host_seq` lets a member that missed a `State`
    /// ask for it.
    fn beat_timer(&mut self) {
        let now = self.now;
        if !self.hs().beat_at.is_some_and(|at| now >= at) {
            return;
        }
        let next = plus(now, self.cfg.timeouts.heartbeat);
        self.hs().beat_at = Some(next);
        if self.reconnecting || !self.others_connected() {
            return;
        }
        self.flush_state();
        let message = PeerMessage::Beat {
            host_seq: self.room.host_seq,
            session_id: self.room.session_id.clone(),
            epoch: self.room.epoch,
        };
        self.out.push(Output::Send { to: Recipient::All, message: Box::new(message) });
        // A seat that has not confirmed an abort is asked again with every beat.
        let owed: Vec<Seat> = self.hs().unconfirmed.keys().copied().collect();
        for seat in owed {
            if self.seat(seat).is_some_and(|v| v.link != SeatLink::Disconnected) {
                self.resend_abort_to(seat);
            }
        }
    }

    /// The round goes on to the next selection at once when every player that is still connected
    /// is already on the select screen.
    fn maybe_auto_next(&mut self) {
        if self.room.phase != Phase::Finished {
            return;
        }
        let players = self.players();
        let all_back = players.iter().all(|seat| {
            self.seat(*seat)
                .is_none_or(|v| v.link != SeatLink::Connected || v.scene == Scene::Select)
                && self.host.as_ref().is_some_and(|h| {
                    h.left_select.contains(seat)
                        || self.seat(*seat).is_none_or(|v| v.link != SeatLink::Connected)
                })
        });
        if all_back {
            // The members see the outcome before the room moves on.
            self.flush_state();
            self.notify_outcome();
            self.advance_round();
        }
    }
}
