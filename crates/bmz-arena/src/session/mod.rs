//! [`Session`]: the state of one device and the entry points.

mod actions;
mod host;
mod local;
mod member;
mod play;
pub(crate) mod release;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bmz_arena_proto::{
    AbortReason, AttemptId, ErrorCode, Outcome, PROTOCOL, PeerMessage, Phase, RoomState, Scene,
    Score, Seat, SeatLink, SeatResult, SeatStart, SeatView, SessionId, StartStage, cap,
};

use crate::api::{
    Action, AllowedActions, ArenaCommand, ArenaEvent, ArenaSnapshot, CloseReason, IdSource, Input,
    Output, PlayerStatus, Recipient, SessionConfig, Timeouts,
};
use crate::clean::clean_name;

pub(crate) const REQUEST_LOG: usize = 32;

/// `at + d` that cannot panic: a limit from the caller that is too large is cut to ten years.
pub(crate) fn plus(at: Instant, d: Duration) -> Instant {
    at.checked_add(d)
        .or_else(|| at.checked_add(Duration::from_secs(10 * 365 * 86_400)))
        .unwrap_or(at)
}

pub(crate) struct Cfg {
    pub generation: u64,
    pub capacity: u8,
    pub room_id: bmz_arena_proto::RoomId,
    pub my_name: String,
    pub version: String,
    pub timeouts: Timeouts,
}

/// One entry of the log of the local player's requests (for answering a resend).
pub(crate) struct ReqRecord {
    pub id: u64,
    pub action: Action,
    pub result: Option<(bool, Option<ErrorCode>)>,
}

/// What the room shows, minus what changes too often. A change bumps `revision`.
#[derive(PartialEq)]
struct ViewKey {
    phase: Phase,
    attempt: Option<(AttemptId, Option<StartStage>, Vec<Seat>, Option<Outcome>)>,
    picker: Seat,
    round: u32,
    rules: bmz_arena_proto::RoomRules,
    notice: Option<AbortReason>,
    scores: Vec<Score>,
    draws: u32,
    history: usize,
    seats: Vec<SeatKey>,
    flags: [bool; 4],
    allowed: AllowedActions,
}

type SeatKey = (Seat, SeatLink, bool, Option<bool>, bool, Option<SeatStart>, Option<SeatResult>);

/// The state of one device.
pub struct Session {
    pub(crate) cfg: Cfg,
    pub(crate) ids: IdSource,
    pub(crate) now: Instant,
    boot_at: Option<Instant>,
    pub(crate) my_seat: Seat,
    /// Identifies this start of the application (sent with `Hello`; the room's `epoch` for a host).
    pub(crate) start_epoch: u64,
    pub(crate) host_seat: Seat,
    pub(crate) room: RoomState,
    revision: u64,
    last_key: Option<ViewKey>,
    state_changed: bool,
    pub(crate) out: Vec<Output>,
    /// Messages this device's own host logic receives from this device's own player.
    pub(crate) to_host: VecDeque<PeerMessage>,
    /// Messages this device's own player logic receives from this device's own host logic.
    pub(crate) from_host: VecDeque<PeerMessage>,
    pub(crate) my_status: PlayerStatus,
    status_sent: Option<PlayerStatus>,
    pub(crate) locked: bool,
    pub(crate) locked_attempt: Option<AttemptId>,
    pub(crate) cancelling: bool,
    pub(crate) reconnecting: bool,
    pub(crate) leaving: bool,
    pub(crate) closed: bool,
    pub(crate) req_log: VecDeque<ReqRecord>,
    pub(crate) mem: member::MemberSide,
    pub(crate) host: Option<host::HostSide>,
    pub(crate) local: local::LocalSide,
    pub(crate) plays: play::PlaySide,
    pub(crate) notified: Option<AttemptId>,
}

impl Session {
    /// Creates the session. Call [`poll`](Self::poll) once right after: it sends the `Hello`
    /// (and, for the host, the first `State`).
    pub fn new(config: SessionConfig, mut ids: IdSource, now: Instant) -> Session {
        let is_host = config.my_seat == config.host_seat;
        let session_id = if is_host { SessionId::from_u64(ids()) } else { SessionId::default() };
        let mut seats = vec![new_seat(config.my_seat, &config.my_name, true)];
        for member in &config.members {
            seats.push(new_seat(member.seat, &member.name, false));
        }
        seats.sort_by_key(|seat| seat.seat);
        let scores = seats.iter().map(|seat| Score { seat: seat.seat, wins: 0 }).collect();
        // One start of this application: the caller's `generation` is mixed in, so that a start
        // with an id source that repeats an earlier one still gets another value.
        let start_epoch =
            ids().wrapping_add(config.generation.wrapping_mul(0x9E37_79B9_7F4A_7C15)).max(1);
        let epoch = if is_host { start_epoch } else { 0 };
        let room = RoomState {
            session_id,
            epoch,
            host_seq: 0,
            host: config.host_seat,
            settings: config.settings,
            rules: config.rules,
            round: 1,
            picker: config.host_seat,
            phase: Phase::Idle,
            attempt: None,
            seats,
            scores,
            draws: 0,
            history: Vec::new(),
            notice: None,
        };
        Session {
            cfg: Cfg {
                generation: config.generation,
                capacity: config.capacity,
                room_id: config.room_id,
                my_name: config.my_name,
                version: config.version,
                timeouts: config.timeouts.clamped(),
            },
            ids,
            now,
            boot_at: Some(now),
            my_seat: config.my_seat,
            start_epoch,
            host_seat: config.host_seat,
            room,
            revision: 1,
            last_key: None,
            state_changed: false,
            out: Vec::new(),
            to_host: VecDeque::new(),
            from_host: VecDeque::new(),
            my_status: PlayerStatus { scene: Scene::Other, can_start: false, reason: None },
            status_sent: None,
            locked: false,
            locked_attempt: None,
            cancelling: false,
            reconnecting: false,
            leaving: false,
            closed: false,
            req_log: VecDeque::new(),
            mem: if is_host {
                member::MemberSide::default()
            } else {
                member::MemberSide::starting(start_epoch)
            },
            host: is_host.then(host::HostSide::default),
            local: local::LocalSide::default(),
            plays: play::PlaySide::default(),
            notified: None,
        }
    }

    /// Handles one input at time `now` and returns what to do.
    pub fn handle(&mut self, now: Instant, input: Input) -> Vec<Output> {
        self.now = now;
        if !self.closed {
            self.dispatch(input);
        }
        self.finish()
    }

    /// Handles the deadlines that have passed. Call it at [`next_deadline`](Self::next_deadline).
    pub fn poll(&mut self, now: Instant) -> Vec<Output> {
        self.now = now;
        if !self.closed {
            self.run_timers();
        }
        self.finish()
    }

    /// The earliest time something has to happen without any input, the host's `Beat` included.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.earliest(true)
    }

    /// The earliest deadline of something that waits for an answer, a start step or a result;
    /// without the host's `Beat`. `None` means nothing is pending.
    pub fn pending_deadline(&self) -> Option<Instant> {
        self.earliest(false)
    }

    fn earliest(&self, with_beat: bool) -> Option<Instant> {
        if self.closed {
            return None;
        }
        let mut all: Vec<Instant> = Vec::new();
        all.extend(self.boot_at);
        all.extend(self.host_deadlines(with_beat));
        all.extend(self.member_deadlines());
        all.extend(self.local_deadlines());
        all.extend(self.play_deadlines());
        all.into_iter().min()
    }

    /// What to show.
    pub fn snapshot(&self) -> ArenaSnapshot {
        ArenaSnapshot {
            generation: self.cfg.generation,
            room_id: self.cfg.room_id.clone(),
            revision: self.revision,
            my_seat: self.my_seat,
            is_host: self.is_host(),
            room: self.room.clone(),
            locked: self.locked,
            cancelling: self.cancelling,
            reconnecting: self.reconnecting || self.mem.awaiting_sync,
            leaving: self.leaving,
            allowed: self.allowed(),
        }
    }

    /// Per-device revision of the snapshot.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_host(&self) -> bool {
        self.host.is_some()
    }

    // ---------------------------------------------------------------------------------------
    // Entry points
    // ---------------------------------------------------------------------------------------

    fn dispatch(&mut self, input: Input) {
        match input {
            Input::Command(command) => self.on_command(command),
            Input::Peer { from, message } => self.on_peer(from, message),
            Input::MemberJoined { seat, name } => self.on_member_joined(seat, name),
            Input::MemberLeft { seat } => self.on_member_left(seat),
            Input::MemberDisconnected { seat } => self.on_member_disconnected(seat),
            Input::MemberResumed { seat } => self.on_member_resumed(seat),
            Input::ConnectionLost => self.on_connection_lost(),
            Input::ConnectionResumed { connected } => self.on_connection_resumed(connected),
            Input::Closed { reason } => self.close(reason),
        }
    }

    fn on_command(&mut self, command: ArenaCommand) {
        match command {
            ArenaCommand::Status(status) => self.cmd_status(status),
            ArenaCommand::Action { request_id, expected_revision, action } => {
                self.cmd_action(request_id, expected_revision, action);
            }
            ArenaCommand::Sync => self.cmd_sync(),
            ArenaCommand::ChartStatus { attempt_id, available, reason } => {
                self.cmd_chart_status(attempt_id, available, reason);
            }
            ArenaCommand::PrepareResult { attempt_id, ok, error } => {
                self.cmd_prepare_result(attempt_id, ok, error);
            }
            ArenaCommand::StartResult { attempt_id, start_id, ok, error } => {
                self.cmd_start_result(attempt_id, start_id, ok, error);
            }
            ArenaCommand::StartFailed { attempt_id, error } => {
                self.cmd_start_failed(attempt_id, error);
            }
            ArenaCommand::PlayStart { attempt_id, start } => self.cmd_play_start(attempt_id, start),
            ArenaCommand::StartReady { attempt_id, play_id } => {
                self.cmd_start_ready(attempt_id, play_id);
            }
            ArenaCommand::PlayStarted { attempt_id, play_id } => {
                self.cmd_play_started(attempt_id, play_id);
            }
            ArenaCommand::StartCancelled { attempt_id } => self.cmd_start_cancelled(attempt_id),
            ArenaCommand::Judges { play_id, events } => self.cmd_judges(play_id, events),
            ArenaCommand::Tick(tick) => self.cmd_tick(tick),
            ArenaCommand::PlayEnd { play_id, reason } => self.cmd_play_end(play_id, reason),
            ArenaCommand::Result(result) => self.cmd_result(result),
        }
    }

    fn on_peer(&mut self, from: Seat, message: PeerMessage) {
        match message {
            PeerMessage::State(_)
            | PeerMessage::ActionResult { .. }
            | PeerMessage::Prepare { .. }
            | PeerMessage::Load { .. }
            | PeerMessage::Release { .. }
            | PeerMessage::Abort { .. }
            | PeerMessage::Ping { .. }
            | PeerMessage::Beat { .. } => {
                if !self.is_host() && from == self.host_seat {
                    self.member_on_host_message(message);
                }
            }
            PeerMessage::PlayStart { .. }
            | PeerMessage::Judges { .. }
            | PeerMessage::Tick { .. }
            | PeerMessage::PlayEnd { .. }
            | PeerMessage::Result { .. } => self.on_play_message(from, message),
            PeerMessage::Unknown => {}
            other => {
                if self.is_host() {
                    self.host_on_peer(from, other);
                }
            }
        }
    }

    /// Everything that has to be done after an input or a poll.
    fn finish(&mut self) -> Vec<Output> {
        if !self.closed {
            for _ in 0..8 {
                self.drain();
                self.flush_state();
                self.reconcile();
                if self.to_host.is_empty() && self.from_host.is_empty() && !self.host_dirty() {
                    break;
                }
            }
        }
        self.commit_view();
        if self.state_changed {
            self.state_changed = false;
            self.out.push(Output::Event(ArenaEvent::StateChanged));
        }
        std::mem::take(&mut self.out)
    }

    fn drain(&mut self) {
        loop {
            if let Some(message) = self.to_host.pop_front() {
                let me = self.my_seat;
                self.on_peer_as_host(me, message);
            } else if let Some(message) = self.from_host.pop_front() {
                self.member_on_host_message(message);
            } else {
                break;
            }
        }
    }

    /// A message from this device's own player logic to this device's own host logic.
    fn on_peer_as_host(&mut self, from: Seat, message: PeerMessage) {
        match message {
            PeerMessage::PlayStart { .. }
            | PeerMessage::Judges { .. }
            | PeerMessage::Tick { .. }
            | PeerMessage::PlayEnd { .. }
            | PeerMessage::Result { .. } => self.on_play_message(from, message),
            other => self.host_on_peer(from, other),
        }
    }

    fn run_timers(&mut self) {
        if self.boot_at.take().is_some() {
            self.boot();
        }
        for _ in 0..16 {
            let before = self.timer_signature();
            self.host_timers();
            self.member_timers();
            self.local_timers();
            self.play_timers();
            self.drain();
            if self.timer_signature() == before {
                break;
            }
        }
    }

    /// Cheap fingerprint to notice that a timer pass did something.
    fn timer_signature(&self) -> (usize, usize, usize) {
        (self.out.len(), self.to_host.len(), self.from_host.len())
    }

    pub(crate) fn hello_message(&self) -> PeerMessage {
        PeerMessage::Hello {
            protocol: PROTOCOL,
            version: self.cfg.version.clone(),
            name: self.cfg.my_name.clone(),
            caps: vec![cap::START_TRANSACTION.to_string(), cap::ROOM_OPTIONS.to_string()],
            epoch: self.start_epoch,
        }
    }

    fn boot(&mut self) {
        let hello = self.hello_message();
        self.out.push(Output::Send { to: Recipient::All, message: Box::new(hello) });
        if self.is_host() {
            self.touch();
            self.host_boot();
        }
    }

    // ---------------------------------------------------------------------------------------
    // Seats
    // ---------------------------------------------------------------------------------------

    pub(crate) fn seat(&self, seat: Seat) -> Option<&SeatView> {
        self.room.seats.iter().find(|view| view.seat == seat)
    }

    pub(crate) fn seat_mut(&mut self, seat: Seat) -> Option<&mut SeatView> {
        self.room.seats.iter_mut().find(|view| view.seat == seat)
    }

    /// Whether a seat takes part in a proposal: connected and able to run the start procedure.
    pub(crate) fn eligible(view: &SeatView) -> bool {
        view.link == SeatLink::Connected && view.caps_ok
    }

    pub(crate) fn startable(view: &SeatView) -> bool {
        Self::eligible(view) && view.scene == Scene::Select && view.can_start
    }

    pub(crate) fn eligible_seats(&self) -> Vec<Seat> {
        self.room.seats.iter().filter(|v| Self::eligible(v)).map(|v| v.seat).collect()
    }

    pub(crate) fn current_attempt(&self) -> Option<AttemptId> {
        self.room.attempt.as_ref().map(|attempt| attempt.attempt_id)
    }

    pub(crate) fn my_ready(&self) -> bool {
        self.seat(self.my_seat).is_some_and(|view| view.ready)
    }

    /// Why a status cannot start a proposal (`None` when it can).
    pub(crate) fn status_error(status: &PlayerStatus) -> Option<ErrorCode> {
        if status.scene != Scene::Select {
            Some(ErrorCode::NotInSelect)
        } else if !status.can_start {
            Some(status.reason.unwrap_or(ErrorCode::Busy))
        } else {
            None
        }
    }

    pub(crate) fn seat_error(view: &SeatView) -> ErrorCode {
        if view.scene != Scene::Select {
            ErrorCode::NotInSelect
        } else {
            view.busy.unwrap_or(ErrorCode::Busy)
        }
    }

    // ---------------------------------------------------------------------------------------
    // Output helpers
    // ---------------------------------------------------------------------------------------

    pub(crate) fn event(&mut self, event: ArenaEvent) {
        self.out.push(Output::Event(event));
    }

    /// A message to the host. The host's own logic gets it through the loopback queue.
    pub(crate) fn report(&mut self, message: PeerMessage) {
        if self.is_host() {
            self.to_host.push_back(message);
        } else {
            self.out.push(Output::Send {
                to: Recipient::Seat(self.host_seat),
                message: Box::new(message),
            });
        }
    }

    /// A message to every other device (and to the host's own logic when this is the host).
    pub(crate) fn broadcast(&mut self, message: PeerMessage) {
        if self.is_host() {
            self.to_host.push_back(message.clone());
        }
        self.out.push(Output::Send { to: Recipient::All, message: Box::new(message) });
    }

    /// Answers the local player's request.
    pub(crate) fn emit_result(&mut self, request_id: u64, ok: bool, error: Option<ErrorCode>) {
        self.commit_view();
        if let Some(record) = self.req_log.iter_mut().find(|r| r.id == request_id) {
            record.result = Some((ok, error));
        }
        let revision = self.revision;
        self.event(ArenaEvent::ActionResult { request_id, revision, ok, error });
    }

    // ---------------------------------------------------------------------------------------
    // View revision
    // ---------------------------------------------------------------------------------------

    fn view_key(&self) -> ViewKey {
        ViewKey {
            phase: self.room.phase,
            attempt: self
                .room
                .attempt
                .as_ref()
                .map(|a| (a.attempt_id, a.stage, a.players.clone(), a.outcome.clone())),
            picker: self.room.picker,
            round: self.room.round,
            rules: self.room.rules.clone(),
            notice: self.room.notice,
            scores: self.room.scores.clone(),
            draws: self.room.draws,
            history: self.room.history.len(),
            seats: self
                .room
                .seats
                .iter()
                .map(|v| (v.seat, v.link, v.caps_ok, v.have, v.ready, v.start, v.result.clone()))
                .collect(),
            flags: [
                self.locked,
                self.cancelling,
                self.reconnecting || self.mem.awaiting_sync,
                self.leaving,
            ],
            allowed: self.allowed(),
        }
    }

    /// Bumps the revision when the shown state changed since the last call.
    pub(crate) fn commit_view(&mut self) {
        let key = self.view_key();
        if self.last_key.as_ref() != Some(&key) {
            if self.last_key.is_some() {
                self.revision += 1;
            }
            self.last_key = Some(key);
            self.state_changed = true;
        }
    }

    // ---------------------------------------------------------------------------------------
    // Reconciling the local player's decision with the room
    // ---------------------------------------------------------------------------------------

    /// Brings `locked`, `cancelling`, the local start procedure and the round notification in
    /// line with the room. Runs after every input.
    fn reconcile(&mut self) {
        self.reconcile_lock();
        self.reconcile_local();
        self.notify_outcome();
        self.play_reconcile();
    }

    fn reconcile_lock(&mut self) {
        if self.mem.pending.is_some() {
            return;
        }
        let attempt = self.room.attempt.clone();
        if self.locked && self.locked_attempt.is_none() {
            // The attempt this seat decided on, when only the room knows it.
            if let Some(a) = &attempt
                && self.room.picker == self.my_seat
                && a.outcome.is_none()
                && self.room.phase != Phase::Idle
            {
                self.locked_attempt = Some(a.attempt_id);
            }
        }
        if self.locked
            && let Some(mine) = self.locked_attempt
        {
            let same = attempt.as_ref().filter(|a| a.attempt_id == mine);
            let release = match same {
                None => true,
                Some(a) => {
                    a.outcome.is_some()
                        || (self.room.picker != self.my_seat
                            && self.room.phase == Phase::Confirm
                            && !self.my_ready())
                }
            };
            if release {
                self.locked = false;
                self.locked_attempt = None;
            }
        }
        if self.cancelling {
            let mine = self.locked_attempt;
            let gone = match (&attempt, mine) {
                (None, _) => true,
                (Some(a), Some(id)) => a.attempt_id != id || a.outcome.is_some(),
                (Some(_), None) => true,
            };
            if gone || !self.locked {
                self.cancelling = false;
            }
        }
    }

    /// Emits `RoundFinished` once per attempt.
    fn notify_outcome(&mut self) {
        let Some(attempt) = self.room.attempt.clone() else { return };
        let Some(outcome) = attempt.outcome else { return };
        if self.notified == Some(attempt.attempt_id) {
            return;
        }
        self.notified = Some(attempt.attempt_id);
        self.locked = false;
        self.locked_attempt = None;
        self.cancelling = false;
        self.event(ArenaEvent::RoundFinished { attempt_id: attempt.attempt_id, outcome });
        self.event(ArenaEvent::OpponentEnd);
    }

    /// The room is over for this device.
    pub(crate) fn close(&mut self, reason: CloseReason) {
        self.close_with(reason, self.is_host());
    }

    /// Closes the session. `void`: a round nobody decided is ended as void.
    pub(crate) fn close_with(&mut self, reason: CloseReason, void: bool) {
        if self.closed {
            return;
        }
        // A member that closes by itself cannot know how the round ended: it keeps the attempt as
        // it is and reports nothing. Only the host decides outcomes.
        if void
            && let Some(attempt) = self.room.attempt.as_mut()
            && attempt.outcome.is_none()
        {
            let stage = attempt.stage;
            attempt.outcome = Some(Outcome::Void {
                reason: AbortReason { code: ErrorCode::Disconnected, seat: None, stage },
            });
            attempt.stage = None;
            self.room.phase = Phase::Finished;
        }
        self.local_close();
        self.notify_outcome();
        self.event(ArenaEvent::Closed { reason });
        self.closed = true;
    }

    // ---------------------------------------------------------------------------------------
    // Status
    // ---------------------------------------------------------------------------------------

    fn cmd_status(&mut self, status: PlayerStatus) {
        self.my_status = status;
        if self.status_sent == Some(status) {
            return;
        }
        self.status_sent = Some(status);
        self.report(PeerMessage::Status {
            scene: status.scene,
            can_start: status.can_start,
            reason: status.reason,
        });
    }

    fn cmd_sync(&mut self) {
        if self.is_host() {
            return;
        }
        self.member_request_sync();
    }

    // ---------------------------------------------------------------------------------------
    // Seat events from the relay
    // ---------------------------------------------------------------------------------------

    fn on_member_joined(&mut self, seat: Seat, name: String) {
        if seat == self.my_seat {
            return;
        }
        if self.is_host() {
            self.host_on_joined(seat, clean_name(&name));
        }
    }

    fn on_member_left(&mut self, seat: Seat) {
        if self.is_host() {
            self.host_on_left(seat);
        }
    }

    fn on_member_disconnected(&mut self, seat: Seat) {
        if self.is_host() {
            self.host_on_disconnected(seat);
        } else if seat == self.host_seat {
            self.member_on_connection_lost(false);
        }
    }

    fn on_member_resumed(&mut self, seat: Seat) {
        if self.is_host() {
            self.host_on_resumed(seat);
        } else if seat == self.host_seat {
            self.member_on_connection_resumed(true);
        }
    }

    fn on_connection_lost(&mut self) {
        if self.is_host() {
            self.host_on_connection_lost();
        } else {
            self.member_on_connection_lost(true);
        }
    }

    fn on_connection_resumed(&mut self, connected: Vec<Seat>) {
        if self.is_host() {
            self.host_on_connection_resumed(connected);
        } else {
            let host_present = connected.contains(&self.host_seat);
            self.member_on_connection_resumed(host_present);
        }
    }
}

fn new_seat(seat: Seat, name: &str, caps_ok: bool) -> SeatView {
    SeatView {
        seat,
        name: clean_name(name),
        link: SeatLink::Connected,
        caps_ok,
        scene: Scene::Other,
        can_start: false,
        busy: None,
        have: None,
        ready: false,
        start: None,
        result: None,
    }
}
