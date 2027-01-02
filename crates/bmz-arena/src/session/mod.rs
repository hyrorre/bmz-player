//! [`Session`]: the state of one device and the entry points.
//!
//! The pieces: `Match` (the host's attempt, [`match_`]), `LocalPlay` (this device's start
//! procedure and play, [`local`]), the seat table and the connection ([`seats`]), and for a
//! member the mirror of the host's room ([`mirror`]). Everything the room shows is generated from
//! them; nothing is kept twice.

mod actions;
mod decide;
mod local;
mod match_;
mod mirror;
pub(crate) mod release;
mod seats;
mod view;
mod watch;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use bmz_arena_proto::{
    AbortReason, AttemptBody, AttemptId, Conn, ErrorCode, FromRelay, MembershipId, Outcome,
    PROTOCOL, Participant, PeerMessage, PlayExtras, PlayId, Recipient, RoomRules, RoomState,
    RoundRecord, Scene, Score, Seat, SessionId, Standing, StartStage, ToRelay, Welcome, cap,
};

use crate::api::{
    Action, ArenaCommand, ArenaEvent, ArenaSnapshot, CloseReason, IdSource, Input, Output,
    PlayerStatus, SessionConfig, Timeouts,
};
use crate::clean::clean_name;
use actions::TableChange;
use local::{Job, LOut, Lcx, LocalPlay};
use match_::{Act, Agg, Cx, Ev, Match, Req};
use mirror::Mirror;
pub use seats::Admit;
use seats::{Link, Presence, SeatEntry, SeatSet, Seats};
use watch::Watch;

pub(crate) const REQUEST_LOG: usize = seats::REQUEST_LOG;
/// Attempts whose `RoundFinished` was given that are remembered one by one.
const SETTLED_KEPT: usize = 64;
/// `Settled` notes the host keeps for seats that have not acknowledged them.
const UNACKED_KEPT: usize = 16;

/// How an attempt settled: what `RoundFinished` tells.
type Settlement =
    (Outcome, Vec<(Seat, bmz_arena_proto::SeatResult)>, Vec<Participant>, Option<Standing>);

fn record_standing(record: &RoundRecord) -> Option<Standing> {
    record.scores.clone().map(|scores| Standing { round: record.round, scores })
}

/// `at + d` that cannot panic: a limit from the caller that is too large is cut to ten years.
/// Whether a seat number the relay reported is one of the room's seats.
pub(crate) fn seat_fits(seat: Seat, capacity: u8) -> bool {
    seat != 0 && seat <= capacity
}

pub(crate) fn plus(at: Instant, d: Duration) -> Instant {
    at.checked_add(d)
        .or_else(|| at.checked_add(Duration::from_secs(10 * 365 * 86_400)))
        .unwrap_or(at)
}

pub(crate) struct Cfg {
    pub room_id: bmz_arena_proto::RoomId,
    pub capacity: u8,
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

/// The attempts that were given to the local player as a finished round.
#[derive(Default)]
struct Settled {
    ids: BTreeSet<AttemptId>,
    /// Attempts up to this one count as given.
    cutoff: AttemptId,
}

impl Settled {
    fn contains(&self, id: AttemptId) -> bool {
        id <= self.cutoff || self.ids.contains(&id)
    }

    fn insert(&mut self, id: AttemptId) {
        self.ids.insert(id);
        while self.ids.len() > SETTLED_KEPT {
            if let Some(first) = self.ids.pop_first() {
                self.cutoff = self.cutoff.max(first);
            }
        }
    }
}

/// The host's own state.
pub(crate) struct Host {
    pub m: Match,
    pub agg: Agg,
    pub host_seq: u64,
    pub last_sent: Option<RoomState>,
    /// Notes of settled attempts that seats have not acknowledged.
    pub unacked: BTreeMap<AttemptId, (RoundRecord, SeatSet)>,
    pub beat_at: Instant,
}

/// The reports of the host's own `LocalPlay` made while its link was down that `LocalPlay` does
/// not show again. One slot per kind: a later value replaces an earlier one. Everything else the
/// device reported is derived from `LocalPlay` when the link is back (design 4.1).
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnHeld {
    pub start_failed: Option<(AttemptId, StartStage, ErrorCode)>,
    pub aborted: Option<AttemptId>,
}

/// What passes between the host's two halves (the host's own seat is an ordinary seat).
enum Internal {
    /// A command of `Match` to the host's `LocalPlay`.
    ToLocal(AttemptId, AttemptBody),
    /// A report of the host's `LocalPlay` to `Match`.
    ToMatch(PeerMessage),
}

/// The state of one device.
pub struct Session {
    pub(crate) cfg: Cfg,
    pub(crate) ids: IdSource,
    pub(crate) now: Instant,
    pub(crate) my_seat: Seat,
    pub(crate) host_seat: Seat,
    pub(crate) token: String,
    pub(crate) link: Link,
    pub(crate) seats: Seats,
    pub(crate) closed: bool,
    pub(crate) leaving: bool,
    /// The largest attempt known to be over; only grows.
    pub(crate) floor: AttemptId,
    settled: Settled,
    pub(crate) my_status: PlayerStatus,
    pub(crate) status_sent: Option<PlayerStatus>,
    /// The player application gave a status at least once (it may not have been sent yet).
    pub(crate) status_given: bool,
    pub(crate) local: LocalPlay,
    pub(crate) watch: Watch,
    watch_attempt: Option<AttemptId>,
    /// The attempt this device last reported a start failure for, and when.
    pub(crate) failed_at: Option<(AttemptId, Instant)>,
    start_ids: u64,
    pub(crate) host: Option<Host>,
    pub(crate) mirror: Mirror,
    pub(crate) req_log: VecDeque<ReqRecord>,
    revision: u64,
    last_snapshot: Option<ArenaSnapshot>,
    state_changed: bool,
    pub(crate) out: Vec<Output>,
    queue: VecDeque<Internal>,
    /// The host device's reports made while its link was down, for the `Match` when it is back.
    pub(crate) own_held: OwnHeld,
    /// Attempts this device took part in and knows to be released, that were not given as a
    /// finished round yet, with the entries of their players when known (a `ReleaseStart` was
    /// given for them, or a `State` showed them released). A room that closes ends them as void.
    released: BTreeMap<AttemptId, Vec<Participant>>,
    /// Attempts this `Session` was given the start procedure of (its player application got the
    /// `Prepare`). Kept over a resume, empty in a new `Session` (a device that took the seat over).
    played: BTreeSet<AttemptId>,
    boot_at: Option<Instant>,
}

impl Session {
    /// Creates the session. Call [`poll`](Self::poll) once right after: it sends the `Hello`
    /// (and, for the host, the first `State`).
    pub fn new(config: SessionConfig, mut ids: IdSource, now: Instant) -> Session {
        let welcome = config.welcome;
        let my_seat = welcome.seat;
        let host_seat = welcome.host;
        let is_host = my_seat == host_seat;
        let mut seats = Seats::new();
        seats.insert(
            my_seat,
            SeatEntry::new(
                &config.my_name,
                Presence::Up { conn: welcome.conn },
                true,
                welcome.membership_id,
            ),
        );
        for info in &welcome.seats {
            if info.seat == my_seat || !seat_fits(info.seat, welcome.capacity) {
                continue;
            }
            let presence = match info.down_ms {
                None => Presence::Up { conn: info.conn },
                Some(ms) => Presence::Down {
                    since: now.checked_sub(Duration::from_millis(ms)).unwrap_or(now),
                    last: info.conn,
                },
            };
            seats
                .insert(info.seat, SeatEntry::new(&info.name, presence, false, info.membership_id));
        }
        let timeouts = config.timeouts.clamped();
        let host = is_host.then(|| {
            let session_id = SessionId::from_u64(ids());
            let scores = seats.keys().map(|seat| Score { seat: *seat, wins: 0 }).collect();
            Host {
                m: Match::Idle,
                agg: Agg {
                    session_id,
                    settings: config.settings,
                    rules: config.rules,
                    round: 1,
                    picker: host_seat,
                    attempt_picker: host_seat,
                    scores,
                    draws: 0,
                    history: Vec::new(),
                    last_settled: None,
                    notice: None,
                    next_attempt: 1,
                    pending_rules: None,
                    host: host_seat,
                    taken_over: SeatSet::new(),
                    retry_picker: None,
                    decided_pick: None,
                },
                host_seq: 0,
                last_sent: None,
                unacked: BTreeMap::new(),
                beat_at: plus(now, timeouts.heartbeat),
            }
        });
        let request_base = u64::from(my_seat) << 48;
        let mirror = Mirror::new(request_base, &seats, host_seat);
        Session {
            cfg: Cfg {
                room_id: config.room_id,
                capacity: welcome.capacity,
                my_name: config.my_name,
                version: config.version,
                timeouts,
            },
            ids,
            now,
            my_seat,
            host_seat,
            token: welcome.token,
            link: Link::Up { conn: welcome.conn },
            seats,
            closed: false,
            leaving: false,
            floor: AttemptId(0),
            settled: Settled::default(),
            my_status: PlayerStatus {
                scene: Scene::Other,
                can_start: false,
                reason: None,
                extras: PlayExtras::default(),
            },
            status_sent: None,
            status_given: false,
            local: LocalPlay::Idle,
            watch: Watch::default(),
            watch_attempt: None,
            failed_at: None,
            start_ids: 0,
            host,
            mirror,
            req_log: VecDeque::new(),
            revision: 1,
            last_snapshot: None,
            state_changed: false,
            out: Vec::new(),
            queue: VecDeque::new(),
            own_held: OwnHeld::default(),
            released: BTreeMap::new(),
            played: BTreeSet::new(),
            boot_at: Some(now),
        }
    }

    /// Handles the deadlines that have passed, then one input at time `now`, and returns what to
    /// do.
    pub fn handle(&mut self, now: Instant, input: Input) -> Vec<Output> {
        self.now = now;
        if !self.closed {
            self.run_deadlines();
            self.dispatch(input);
        }
        self.finish()
    }

    /// Handles the deadlines that have passed. Call it at [`next_deadline`](Self::next_deadline).
    pub fn poll(&mut self, now: Instant) -> Vec<Output> {
        self.now = now;
        if !self.closed {
            self.run_deadlines();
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
        let up = matches!(self.link, Link::Up { .. });
        if let Some(host) = &self.host
            && up
        {
            all.extend(host.m.deadlines(&self.seats, &self.cfg.timeouts, self.my_seat));
            if with_beat && self.others_up() {
                all.push(host.beat_at);
            }
        }
        all.extend(self.local.deadline());
        all.extend(self.watch.next_deadline());
        if up {
            all.extend(self.mirror_deadlines());
        }
        all.into_iter().min()
    }

    fn others_up(&self) -> bool {
        self.seats.iter().any(|(seat, e)| *seat != self.my_seat && e.is_up())
    }

    /// What to show.
    pub fn snapshot(&self) -> ArenaSnapshot {
        let room = self.room();
        let mut snapshot = self.snapshot_of(room);
        snapshot.revision = self.revision;
        snapshot
    }

    /// Per-device revision of the snapshot.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// This device's entry (0 when the relay did not send it).
    pub fn membership_id(&self) -> MembershipId {
        self.seats.get(&self.my_seat).map(|e| e.membership).unwrap_or_default()
    }

    pub fn is_host(&self) -> bool {
        self.host.is_some()
    }

    /// Whether the session has emitted [`ArenaEvent::Closed`] and ignores further input.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// The play this device runs: its `PlayStarted` was accepted and the session has not let go
    /// of it (it may have ended already). A refused `PlayStarted` does not change this.
    pub fn playing(&self) -> Option<PlayId> {
        match &self.local {
            LocalPlay::Playing { play, .. } => Some(*play),
            _ => None,
        }
    }

    /// The request that resumes this seat after the connection was lost.
    pub fn resume_request(&self) -> ToRelay {
        ToRelay::Resume {
            room: self.cfg.room_id.clone(),
            seat: self.my_seat,
            token: self.token.clone(),
        }
    }

    /// Whether a received message is for the room, the attempt this device is on, an attempt that
    /// is over, or not for this device at all.
    pub fn admit(&self, from: Seat, conn: Conn, message: &PeerMessage) -> Admit {
        let known = self
            .seats
            .get(&from)
            .is_some_and(|e| matches!(e.presence, Presence::Up { conn: c } if c == conn));
        if !known || from == self.my_seat {
            return Admit::Reject;
        }
        let from_host = from == self.host_seat;
        if seats::host_only(message) && !from_host {
            return Admit::Reject;
        }
        if seats::host_bound(message) && !self.is_host() {
            return Admit::Reject;
        }
        self.admit_attempt(from, message, false)
    }

    /// Rows 3 to 8 of the check. `internal`: from this device's own halves.
    fn admit_attempt(&self, from: Seat, message: &PeerMessage, internal: bool) -> Admit {
        let PeerMessage::Attempt { attempt_id, body } = message else {
            return Admit::Room;
        };
        let _ = internal;
        let to_match = self.is_host() && (seats::host_bound(message) || seats::is_play(body));
        if to_match {
            self.admit_match(from, *attempt_id, body)
        } else {
            self.admit_local(*attempt_id, body)
        }
    }

    fn admit_match(&self, from: Seat, id: AttemptId, body: &AttemptBody) -> Admit {
        let Some(host) = &self.host else { return Admit::Reject };
        match host.m.attempt_id() {
            Some(current) if id < current => Admit::Past,
            Some(current) if id == current => {
                if seats::player_only(body) && !self.match_players(host).contains(&from) {
                    Admit::Reject
                } else {
                    Admit::Current
                }
            }
            Some(_) => Admit::Reject,
            None => {
                if id.0 < host.agg.next_attempt {
                    Admit::Past
                } else {
                    Admit::Reject
                }
            }
        }
    }

    fn match_players(&self, host: &Host) -> Vec<Seat> {
        match &host.m {
            Match::Released { facts, .. } | Match::Playing { facts, .. } => {
                facts.seats.keys().copied().collect()
            }
            m => m.attempt().map(|a| a.players.clone()).unwrap_or_default(),
        }
    }

    fn admit_local(&self, id: AttemptId, body: &AttemptBody) -> Admit {
        if id <= self.floor {
            return Admit::Past;
        }
        if self.local.attempt_id() == Some(id) {
            return Admit::Current;
        }
        match body {
            AttemptBody::Prepare { .. } if self.local.is_idle() => Admit::Current,
            // An abort of an attempt this device never held is still answered.
            AttemptBody::Abort { .. } => Admit::Current,
            _ => Admit::Reject,
        }
    }

    // ---------------------------------------------------------------------------------------
    // Entry points
    // ---------------------------------------------------------------------------------------

    fn dispatch(&mut self, input: Input) {
        match input {
            Input::Command(command) => self.on_command(command),
            Input::Relay(message) => self.on_relay(message),
            Input::LinkDown => self.on_link_down(),
        }
    }

    fn on_command(&mut self, command: ArenaCommand) {
        match command {
            ArenaCommand::Status(status) => self.cmd_status(status),
            ArenaCommand::Action { request_id, expected_revision, action } => {
                self.cmd_action(request_id, expected_revision, action);
            }
            ArenaCommand::Sync => {
                if !self.is_host() {
                    self.request_sync();
                }
            }
            ArenaCommand::ChartStatus { attempt_id, available, reason } => {
                let body = AttemptBody::Have { available, reason };
                self.report_in_room(attempt_id, body);
            }
            ArenaCommand::PrepareResult { attempt_id, ok, error } => {
                self.local_step(|local, cx| local.prepare_result(cx, attempt_id, ok, error));
            }
            ArenaCommand::StartResult { attempt_id, start_id, ok, error } => {
                self.local_step(|local, cx| {
                    local.start_result(cx, attempt_id, start_id, ok, error)
                });
            }
            ArenaCommand::StartFailed { attempt_id, error } => {
                self.local_step(|local, cx| local.start_failed(cx, attempt_id, error));
            }
            ArenaCommand::PlayStart { attempt_id, start } => {
                self.local_step(|local, cx| local.play_start(cx, attempt_id, start));
            }
            ArenaCommand::StartReady { attempt_id, play_id } => {
                self.local_step(|local, cx| local.start_ready(cx, attempt_id, play_id));
            }
            ArenaCommand::PlayStarted { attempt_id, play_id } => {
                self.local_step(|local, cx| local.play_started(cx, attempt_id, play_id));
            }
            ArenaCommand::StartCancelled { attempt_id } => {
                self.local_step(|local, cx| local.start_cancelled(cx, attempt_id));
            }
            ArenaCommand::Judges { play_id, events } => {
                self.local_step(|local, cx| local.judges(cx, play_id, events));
            }
            ArenaCommand::Tick(tick) => self.local_step(|local, cx| local.tick(cx, tick)),
            ArenaCommand::PlayEnd { play_id, reason } => {
                self.local_step(|local, cx| local.play_end(cx, play_id, reason));
            }
            ArenaCommand::Result(result) => {
                self.local_step(|local, cx| local.result(cx, result));
            }
        }
    }

    /// Runs one transition of `LocalPlay` and carries out what it produced.
    pub(crate) fn local_step(&mut self, step: impl FnOnce(LocalPlay, &mut Lcx) -> LocalPlay) {
        let rules = self.current_rules();
        let mut cx = Lcx {
            now: self.now,
            t: &self.cfg.timeouts,
            me: self.my_seat,
            next_start_id: &mut self.start_ids,
            rules: &rules,
            out: Vec::new(),
        };
        let local = std::mem::replace(&mut self.local, LocalPlay::Idle);
        let local = step(local, &mut cx);
        let out = std::mem::take(&mut cx.out);
        if let Some(id) = local.attempt_id() {
            self.played.insert(id);
            while self.played.len() > SETTLED_KEPT {
                self.played.pop_first();
            }
        }
        self.local = local;
        self.local_out(out);
    }

    fn local_out(&mut self, out: Vec<LOut>) {
        for item in out {
            match item {
                LOut::Event(event) => {
                    if let ArenaEvent::ReleaseStart { attempt_id, .. } = &event {
                        let participants = self.participants_known(*attempt_id);
                        self.note_released(*attempt_id, participants);
                    }
                    self.event(event);
                }
                LOut::Report(id, body) => self.report(id, body),
                LOut::Broadcast(id, body) => self.broadcast(id, body),
                LOut::Floor(id) => self.raise_floor(id),
            }
        }
    }

    /// Keeps `id` until its round is given. `participants` are what is known of the attempt's
    /// players now; an attempt noted without them gets them when they become known.
    pub(crate) fn note_released(&mut self, id: AttemptId, participants: Vec<Participant>) {
        let known = self.released.entry(id).or_default();
        if known.is_empty() {
            *known = participants;
        }
        while self.released.len() > SETTLED_KEPT {
            self.released.pop_first();
        }
    }

    /// Whether this device is one of the players of `attempt`: its seat and entry are among the
    /// `participants`. When either is unknown (0 for this device, 0 recorded for its seat, or the
    /// host gave no participants) the seat number cannot tell who sat in it, so what this
    /// `Session` itself did decides: it took part when it was given the attempt's `Prepare`
    /// (`played`). A takeover starts a new `Session`, a resume keeps it (Review 6, B1 and B2).
    pub(crate) fn took_part(&self, attempt: &bmz_arena_proto::AttemptView) -> bool {
        self.in_participants(&attempt.participants, attempt.attempt_id)
    }

    /// Whether this device played attempt `id`, whose players the room recorded as `participants`.
    fn in_participants(&self, participants: &[Participant], id: AttemptId) -> bool {
        let mine = self.membership_id();
        if !participants.is_empty() && mine != MembershipId::default() {
            let mut unknown = false;
            for p in participants.iter().filter(|p| p.seat == self.my_seat) {
                if p.membership_id == mine {
                    return true;
                }
                unknown |= p.membership_id == MembershipId::default();
            }
            // An entry of 0 for this seat is the host not knowing it.
            unknown && self.played.contains(&id)
        } else {
            self.played.contains(&id)
        }
    }

    /// The players and entries of attempt `id` as the room shows them now (empty when the room
    /// shows another attempt or none, or the attempt has not begun its start procedure).
    pub(crate) fn participants_known(&self, id: AttemptId) -> Vec<Participant> {
        match &self.host {
            Some(host) => match &host.m {
                Match::Finished { attempt_id, participants, .. } if *attempt_id == id => {
                    participants.clone()
                }
                m => m
                    .attempt()
                    .filter(|attempt| attempt.id == id)
                    .map(|attempt| attempt.participants.clone())
                    .unwrap_or_default(),
            },
            None => self
                .mirror
                .room
                .attempt
                .as_ref()
                .filter(|attempt| attempt.attempt_id == id)
                .map(|attempt| attempt.participants.clone())
                .unwrap_or_default(),
        }
    }

    pub(crate) fn current_rules(&self) -> RoomRules {
        match &self.host {
            Some(host) => host.agg.rules.clone(),
            None => self.mirror.room.rules.clone(),
        }
    }

    fn link_up(&self) -> bool {
        matches!(self.link, Link::Up { .. })
    }

    pub(crate) fn relay(&mut self, to: Recipient, body: PeerMessage) {
        if self.link_up() {
            self.out.push(Output::Relay(Box::new(ToRelay::Send { to, body })));
        }
    }

    /// A report of this device's play to the host.
    fn report(&mut self, id: AttemptId, body: AttemptBody) {
        if matches!(body, AttemptBody::StartFailed { .. }) {
            self.failed_at = Some((id, self.now));
        }
        if !self.link_up() {
            self.hold_report(id, body);
            return;
        }
        let message = PeerMessage::Attempt { attempt_id: id, body };
        if self.is_host() {
            self.queue.push_back(Internal::ToMatch(message));
        } else {
            self.relay(Recipient::Seat(self.host_seat), message);
        }
    }

    /// The host's own report while its link is down. Only what `LocalPlay` does not show again
    /// is kept (a start failure and a drop), one of each kind: `Prepared`, `StartReady` and `Have`
    /// are void once the link is down (the `Match` withdraws the proposal or aborts the attempt),
    /// and `Started`, `PlayEnd` and `Result` are in `LocalPlay::Playing`. `LocalPlay` cannot leave
    /// `Playing` by itself while the link is down: the floor is only raised by an `Abort`, a
    /// `Settled` or a `State`, none of which is received then, and by the `Match`'s own decision,
    /// which is not made then.
    fn hold_report(&mut self, id: AttemptId, body: AttemptBody) {
        if !self.is_host() {
            return;
        }
        match body {
            AttemptBody::StartFailed { stage, error } => {
                self.own_held.start_failed = Some((id, stage, error));
            }
            AttemptBody::Aborted => self.own_held.aborted = Some(id),
            _ => {}
        }
    }

    /// A message to the host that is not a report of the play (`Have`, requests).
    fn report_in_room(&mut self, id: AttemptId, body: AttemptBody) {
        self.report(id, body);
    }

    /// A message of this device's play to every seat.
    fn broadcast(&mut self, id: AttemptId, body: AttemptBody) {
        // `Match` does not use `Tick`. A `Judges` is given to it even when the link is down (it
        // never decides alone and is not kept); the rest only while the link is up, since
        // `LocalPlay` keeps them for the return.
        let to_match = match &body {
            AttemptBody::Tick(_) => false,
            AttemptBody::Judges { .. } => true,
            _ => self.link_up(),
        };
        let message = PeerMessage::Attempt { attempt_id: id, body };
        if self.is_host() && to_match {
            self.queue.push_back(Internal::ToMatch(message.clone()));
        }
        self.relay(Recipient::All, message);
    }

    fn on_link_down(&mut self) {
        if matches!(self.link, Link::Down { .. }) {
            return;
        }
        self.link = Link::Down { since: self.now };
        // A start that is not released yet cannot go on without the link: the host aborts it when
        // a player is gone, and the state that shows it over lets go of it on the way back.
        if let Some(id) = self.local.attempt_id()
            && !matches!(
                self.local,
                LocalPlay::Releasing { .. }
                    | LocalPlay::Playing { .. }
                    | LocalPlay::Dropping { .. }
            )
        {
            let reason = AbortReason {
                code: ErrorCode::Disconnected,
                seat: Some(self.my_seat),
                stage: None,
            };
            self.local_step(|local, cx| local.abort(cx, id, reason));
            self.raise_floor(id);
        }
        if let Some(entry) = self.seats.get_mut(&self.my_seat) {
            entry.presence = Presence::Down {
                since: self.now,
                last: match entry.presence {
                    Presence::Up { conn } => conn,
                    Presence::Down { last, .. } => last,
                },
            };
        }
        if self.is_host() {
            self.match_event(Ev::LinkDown);
        } else {
            self.mirror_link_down();
        }
    }

    fn on_relay(&mut self, message: FromRelay) {
        match message {
            FromRelay::Welcome(welcome) => self.on_welcome(welcome),
            FromRelay::Joined { seat, name, conn, membership_id } => {
                self.on_joined(seat, name, conn, membership_id);
            }
            FromRelay::Left { seat } => self.on_left(seat),
            FromRelay::Down { seat } => self.on_down(seat),
            FromRelay::Up { seat, conn } => self.on_up(seat, conn),
            FromRelay::Msg { from, conn, body } => self.on_msg(from, conn, body),
            FromRelay::Closed { reason } => self.close(reason),
            FromRelay::Unknown => {}
        }
    }

    // ---------------------------------------------------------------------------------------
    // The relay's notices about seats
    // ---------------------------------------------------------------------------------------

    fn on_joined(&mut self, seat: Seat, name: String, conn: Conn, membership: MembershipId) {
        if seat == self.my_seat || !seat_fits(seat, self.cfg.capacity) {
            return;
        }
        // Another device in a seat that was not told to have left: the relay sends `Left` first,
        // so this is a safeguard.
        if self.seats.get(&seat).is_some_and(|e| e.membership != membership) {
            self.on_left(seat);
        }
        let caps = false;
        self.seats.insert(
            seat,
            SeatEntry::new(&clean_name(&name), Presence::Up { conn }, caps, membership),
        );
        if let Some(host) = self.host.as_mut() {
            host.unacked.values_mut().for_each(|(_, set)| {
                set.remove(&seat);
            });
            host.unacked.retain(|_, (_, set)| !set.is_empty());
            if !host.agg.scores.iter().any(|s| s.seat == seat) {
                host.agg.scores.push(Score { seat, wins: 0 });
                host.agg.scores.sort_by_key(|s| s.seat);
            }
            self.match_event(Ev::Up);
            let hello = self.hello_message();
            self.relay(Recipient::Seat(seat), hello);
            self.sync_state();
            self.send_state_to(seat);
        }
    }

    fn on_left(&mut self, seat: Seat) {
        if seat == self.my_seat {
            return;
        }
        // The one place that drops what is kept for the person in a seat (also used on the
        // host's return from a lost connection).
        self.forget_seat(seat);
        if self.host.is_some() {
            self.match_event(Ev::Left { seat });
        }
    }

    fn on_down(&mut self, seat: Seat) {
        if seat == self.my_seat {
            return;
        }
        let now = self.now;
        if let Some(entry) = self.seats.get_mut(&seat)
            && let Presence::Up { conn } = entry.presence
        {
            entry.presence = Presence::Down { since: now, last: conn };
        }
        if self.is_host() {
            self.match_event(Ev::Down { seat });
        }
    }

    fn on_up(&mut self, seat: Seat, conn: Conn) {
        if seat == self.my_seat {
            return;
        }
        if let Some(entry) = self.seats.get_mut(&seat) {
            entry.presence = Presence::Up { conn };
        }
        if self.is_host() {
            self.match_event(Ev::Up);
        } else if seat == self.host_seat {
            self.resend_after_reconnect();
        }
    }

    /// Our own connection is back (`resumed`): the seat table is replaced by the relay's. A seat
    /// that is no longer there left, and a seat whose `membership_id` changed is another device:
    /// both are a `Left` (and the second a `Joined` after it). What the host keeps about a seat
    /// that is still the same device stays.
    fn on_welcome(&mut self, welcome: Welcome) {
        if !welcome.resumed {
            return;
        }
        let was_down_since = match self.link {
            Link::Down { since } => Some(since),
            Link::Up { .. } => None,
        };
        let now = self.now;
        self.token = welcome.token.clone();
        self.link = Link::Up { conn: welcome.conn };
        let away = was_down_since.map(|since| now.saturating_duration_since(since));
        // What this device knew of each seat before the table is replaced.
        let known: BTreeMap<Seat, (MembershipId, Conn)> = self
            .seats
            .iter()
            .filter(|(seat, _)| **seat != self.my_seat)
            .map(|(seat, e)| {
                let conn = match e.presence {
                    Presence::Up { conn } => conn,
                    Presence::Down { last, .. } => last,
                };
                (*seat, (e.membership, conn))
            })
            .collect();
        let infos: Vec<&bmz_arena_proto::SeatInfo> = welcome
            .seats
            .iter()
            .filter(|info| info.seat != self.my_seat && seat_fits(info.seat, self.cfg.capacity))
            .collect();
        let mut left: Vec<Seat> = Vec::new();
        let mut fresh: Vec<(Seat, SeatEntry)> = Vec::new();
        let mut outage_lapsed = SeatSet::new();
        for seat in known.keys() {
            if !infos.iter().any(|info| info.seat == *seat) {
                left.push(*seat);
            }
        }
        let my_name = self.cfg.my_name.clone();
        let mine = self.seats.entry(self.my_seat).or_insert_with(|| {
            SeatEntry::new(
                &my_name,
                Presence::Up { conn: welcome.conn },
                true,
                welcome.membership_id,
            )
        });
        mine.presence = Presence::Up { conn: welcome.conn };
        // A `Resume` does not change the entry: the value is only taken when it was not known
        // (the relay did not send it with the first `Welcome`).
        if mine.membership == MembershipId::default() {
            mine.membership = welcome.membership_id;
        }
        for info in infos {
            let presence = match info.down_ms {
                None => Presence::Up { conn: info.conn },
                Some(ms) => Presence::Down {
                    since: now.checked_sub(Duration::from_millis(ms)).unwrap_or(now),
                    last: info.conn,
                },
            };
            let entry = || SeatEntry::new(&info.name, presence, false, info.membership_id);
            match known.get(&info.seat) {
                Some((membership, _)) if *membership != info.membership_id => {
                    // Another device: the old seat is gone and a new one is there.
                    if self.is_host() {
                        left.push(info.seat);
                        fresh.push((info.seat, entry()));
                    } else {
                        self.seats.insert(info.seat, entry());
                    }
                }
                Some((_, last)) => {
                    if let Some(e) = self.seats.get_mut(&info.seat) {
                        e.presence = presence;
                        e.name = clean_name(&info.name);
                    }
                    // An outage of `PLAY_RESUME_MS` or longer that the host did not see the end of:
                    // the relay's last one is from the connection the host knew on or later.
                    if info.lapsed_conn.is_some_and(|lapsed| lapsed >= *last) {
                        outage_lapsed.insert(info.seat);
                    }
                }
                None => {
                    if self.is_host() {
                        fresh.push((info.seat, entry()));
                    } else {
                        self.seats.insert(info.seat, entry());
                    }
                }
            }
        }
        left.sort_unstable();
        if self.is_host() {
            self.host_back(away, TableChange { left, fresh, outage_lapsed });
        } else {
            for seat in left {
                self.seats.remove(&seat);
            }
            self.resend_after_reconnect();
        }
    }

    // ---------------------------------------------------------------------------------------
    // Messages
    // ---------------------------------------------------------------------------------------

    fn on_msg(&mut self, from: Seat, conn: Conn, message: PeerMessage) {
        let admit = self.admit(from, conn, &message);
        if admit == Admit::Reject {
            return;
        }
        match message {
            PeerMessage::Hello { protocol, name, caps, .. } => {
                self.on_hello(from, protocol, &name, &caps);
            }
            PeerMessage::Status { scene, can_start, reason, extras } => {
                if let Some(entry) = self.seats.get_mut(&from) {
                    entry.status = PlayerStatus { scene, can_start, reason, extras };
                }
                self.match_event(Ev::Status { from });
            }
            PeerMessage::Sync { id, request_id } => self.respond_sync(from, id, request_id),
            PeerMessage::Propose { request_id, .. } => {
                self.host_on_request(from, request_id, message);
            }
            PeerMessage::SettledAck { attempt_id } => self.on_settled_ack(from, attempt_id),
            PeerMessage::Pong { id } => self.match_event(Ev::Pong { from, id }),
            PeerMessage::Ping { id } => {
                self.relay(Recipient::Seat(self.host_seat), PeerMessage::Pong { id });
            }
            PeerMessage::Settled { attempt_id, record } => self.on_settled(attempt_id, record),
            PeerMessage::State(_)
            | PeerMessage::ActionResult { .. }
            | PeerMessage::SyncDone { .. }
            | PeerMessage::Beat { .. } => self.mirror_on_message(message),
            PeerMessage::Attempt { attempt_id, body } => {
                self.on_attempt(from, attempt_id, body, admit);
            }
            PeerMessage::Unknown => {}
        }
    }

    fn on_hello(&mut self, from: Seat, protocol: u32, name: &str, caps: &[String]) {
        if !self.is_host() {
            return;
        }
        let ok = protocol == PROTOCOL
            && caps.iter().any(|c| c == cap::START_TRANSACTION)
            && caps.iter().any(|c| c == cap::ROOM_OPTIONS);
        let name = clean_name(name);
        let mut lost = false;
        if let Some(entry) = self.seats.get_mut(&from) {
            lost = entry.caps_ok && !ok;
            entry.caps_ok = ok;
            if !name.is_empty() {
                entry.name = name;
            }
        }
        if lost {
            // It cannot take part any more, as if it were cut: nobody waits for its decision.
            self.match_event(match_::Ev::Down { seat: from });
        }
    }

    /// A message of an attempt, from a seat. `admit` is `Current` or `Past`.
    fn on_attempt(&mut self, from: Seat, id: AttemptId, body: AttemptBody, admit: Admit) {
        let host_side = self.is_host()
            && (seats::host_bound(&PeerMessage::Attempt { attempt_id: id, body: body.clone() })
                || seats::is_play(&body));
        // The host's side of it: requests and facts.
        if host_side {
            match &body {
                AttemptBody::Cancel { request_id } => {
                    let message = PeerMessage::Attempt { attempt_id: id, body: body.clone() };
                    self.host_on_request(from, *request_id, message);
                    return;
                }
                AttemptBody::Ready { request_id, .. } => {
                    let message = PeerMessage::Attempt { attempt_id: id, body: body.clone() };
                    self.host_on_request(from, *request_id, message);
                    return;
                }
                AttemptBody::Aborted => {
                    if let Some(entry) = self.seats.get_mut(&from)
                        && entry.owes.is_some_and(|(owed, _)| owed <= id)
                    {
                        entry.owes = None;
                    }
                }
                _ => {}
            }
        }
        // This device's own play, or the other seats' plays to show. The display goes before the
        // room: the last `Result` can decide the round, and the display ends with it, so it has
        // to have been shown first (Review 4, point 5).
        let to_room = host_side && admit == Admit::Current;
        self.local_side(from, id, body.clone());
        if to_room {
            self.match_attempt_event(from, body);
        }
    }

    fn match_attempt_event(&mut self, from: Seat, body: AttemptBody) {
        let ev = match body {
            AttemptBody::Have { available, reason } => Ev::Have { from, available, reason },
            AttemptBody::Prepared => Ev::Prepared { from },
            AttemptBody::StartFailed { error, .. } => Ev::StartFailed { from, error },
            AttemptBody::StartReady { play_id } => Ev::StartReady { from, play_id },
            AttemptBody::Started { play_id } => Ev::Started { from, play_id },
            AttemptBody::Aborted => Ev::Aborted { from },
            AttemptBody::PlayStart(start) => Ev::PlayStart { from, start: Box::new(start) },
            AttemptBody::PlayEnd { play_id, reason } => Ev::PlayEnd { from, play_id, reason },
            AttemptBody::Judges { play_id, batch, events } => {
                Ev::Judges { from, play_id, batch, events }
            }
            AttemptBody::Result(result) => Ev::Result { from, result },
            _ => return,
        };
        self.match_event(ev);
    }

    /// The `LocalPlay` and display halves of an attempt message.
    fn local_side(&mut self, from: Seat, id: AttemptId, body: AttemptBody) {
        match body {
            AttemptBody::Prepare { sha256, players, seed, bms_random_seed, .. } => {
                if self.admit_local(
                    id,
                    &AttemptBody::Prepare {
                        sha256: String::new(),
                        rules_revision: 0,
                        players: Vec::new(),
                        seed: 0,
                        bms_random_seed: 0,
                    },
                ) != Admit::Current
                    || !players.contains(&self.my_seat)
                {
                    return;
                }
                let md5 = self.chart_of(id).map(|chart| chart.md5).filter(|md5| !md5.is_empty());
                let job = Job { attempt_id: id, sha256, md5, seed, bms_random_seed };
                self.watch_attempt = Some(id);
                self.local_step(|local, cx| local.prepare(cx, job));
            }
            AttemptBody::Load => {
                if self.admit_local(id, &AttemptBody::Load) == Admit::Current {
                    self.local_step(|local, cx| local.load(cx, id));
                }
            }
            AttemptBody::Release { lead_ms } => {
                if self.admit_local(id, &AttemptBody::Load) == Admit::Current {
                    self.local_step(|local, cx| local.release(cx, id, lead_ms));
                }
            }
            AttemptBody::Abort { reason } => self.on_abort(id, reason),
            AttemptBody::PlayStart(start) => {
                if self.watching(id) {
                    let name = self.seats.get(&from).map(|e| e.name.clone()).unwrap_or_default();
                    let mut events = Vec::new();
                    self.watch.play_start(from, name, start, &mut events);
                    events.into_iter().for_each(|e| self.event(e));
                }
            }
            AttemptBody::Judges { play_id, batch, events } => {
                if self.watching(id) {
                    let live = self.seat_live(from);
                    let mut out = Vec::new();
                    self.watch.judges(from, play_id, batch, &events, live, &mut out);
                    out.into_iter().for_each(|e| self.event(e));
                }
            }
            AttemptBody::Tick(tick) => {
                if self.watching(id) {
                    let live = self.seat_live(from);
                    let mut out = Vec::new();
                    self.watch.tick(from, tick, live, self.now, &mut out);
                    out.into_iter().for_each(|e| self.event(e));
                }
            }
            AttemptBody::PlayEnd { play_id, reason } => {
                if self.watching(id) {
                    self.watch.play_end(from, play_id, reason);
                }
            }
            AttemptBody::Result(result)
                if self.watching(id)
                    && self.room_takes_result(from, result.play_id, Some(result.clear)) =>
            {
                let mut out = Vec::new();
                self.watch.result(from, result, &mut out);
                out.into_iter().for_each(|e| self.event(e));
            }
            _ => {}
        }
    }

    /// Whether the room would still take a result of the seat's play: not after the play ended
    /// as a forfeit (quit, left, dropped for `play_resume`) or with a result already (the display
    /// then gets that lamp from the room when it ends). The display goes by the same rule, so it
    /// never shows a lamp the room discards (Review 4, point 6).
    ///
    /// A member also refuses a result that differs from the one the room already adopted for the
    /// play, as its last `State` shows it (a seat's result or the settled record): the room keeps
    /// the first valid one, so a second, different one entered by the player does not put another
    /// lamp on the display (Review 6, point 4). A result the room did not adopt (out of range) is
    /// no such result, so a correct one that follows is still shown.
    fn room_takes_result(
        &self,
        seat: Seat,
        play_id: bmz_arena_proto::PlayId,
        clear: Option<u8>,
    ) -> bool {
        match &self.host {
            Some(host) => host
                .m
                .facts()
                .and_then(|facts| facts.seats.get(&seat))
                .is_none_or(|facts| facts.end.is_none()),
            None => {
                let room = &self.mirror.room;
                let adopted = room
                    .seats
                    .iter()
                    .filter(|v| v.seat == seat)
                    .filter_map(|v| v.result.as_ref())
                    .chain(
                        room.last_settled
                            .iter()
                            .flat_map(|last| &last.results)
                            .filter(|(s, _)| *s == seat)
                            .map(|(_, r)| r),
                    )
                    .filter(|r| r.play_id == play_id);
                let mut adopted = adopted.peekable();
                adopted.peek().is_none() || adopted.all(|r| !r.forfeited && r.clear == clear)
            }
        }
    }

    /// The results the room has for the plays of attempt `id`, for the lamps of the displays that
    /// end with it: its record when it settled (a device that kept up has it in `last_settled`),
    /// else what the seats show now.
    fn room_lamps(&self, id: AttemptId) -> Vec<(Seat, bmz_arena_proto::SeatResult)> {
        let settled = match &self.host {
            Some(host) => host.agg.last_settled.as_ref(),
            None => self.mirror.room.last_settled.as_ref(),
        };
        if let Some(last) = settled.filter(|last| last.attempt_id == id) {
            return last.results.clone();
        }
        let room = self.room();
        if room.attempt.as_ref().is_some_and(|a| a.attempt_id == id) {
            return room.seats.into_iter().filter_map(|v| v.result.map(|r| (v.seat, r))).collect();
        }
        Vec::new()
    }

    /// The plays of this attempt are shown to the local player.
    fn watching(&self, id: AttemptId) -> bool {
        id > self.floor && self.local.attempt_id() == Some(id)
    }

    /// The chart of an attempt as the room shows it.
    fn chart_of(&self, id: AttemptId) -> Option<bmz_arena_proto::ChartInfo> {
        match &self.host {
            Some(host) => (host.m.attempt_id() == Some(id)).then(|| host.m.chart().cloned())?,
            None => self
                .mirror
                .room
                .attempt
                .as_ref()
                .filter(|a| a.attempt_id == id)
                .map(|a| a.chart.clone()),
        }
    }

    /// Whether the seat's play has started, as the room shows it.
    fn seat_live(&self, seat: Seat) -> bool {
        match &self.host {
            Some(host) => match &host.m {
                Match::Playing { .. } => true,
                Match::Released { facts, .. } => facts.seats.get(&seat).is_some_and(|f| f.started),
                _ => false,
            },
            None => {
                self.mirror.room.phase == bmz_arena_proto::Phase::Playing
                    || self.mirror.room.seats.iter().any(|v| {
                        v.seat == seat && v.start == Some(bmz_arena_proto::SeatStart::Started)
                    })
            }
        }
    }

    fn on_abort(&mut self, id: AttemptId, reason: AbortReason) {
        let holds = self.local.attempt_id() == Some(id);
        if holds {
            self.local_step(|local, cx| local.abort(cx, id, reason));
        }
        let dropping =
            matches!(self.local, LocalPlay::Dropping { attempt_id, .. } if attempt_id == id);
        self.raise_floor(id);
        // Nothing of the attempt is held (any more): the host hears that it is dropped.
        if !holds || (!dropping && self.local.is_idle()) {
            self.report(id, AttemptBody::Aborted);
        }
    }

    /// Raises the floor: the attempt, and everything before it, is over.
    pub(crate) fn raise_floor(&mut self, id: AttemptId) {
        self.raise_floor_with(id, None);
    }

    /// `raise_floor`, with the results the room settled the attempt with when they are at hand
    /// (the lamps a display was not given are taken from them).
    fn raise_floor_with(
        &mut self,
        id: AttemptId,
        settled: Option<&[(Seat, bmz_arena_proto::SeatResult)]>,
    ) {
        if id <= self.floor {
            return;
        }
        self.floor = id;
        if self.local.attempt_id().is_some_and(|a| a <= id) {
            self.local_step(|local, cx| local.floor(cx, id));
        }
        if self.watch_attempt.is_some_and(|a| a <= id) {
            let watched = self.watch_attempt.take();
            let lamps = match (settled, watched) {
                (Some(results), _) => results.to_vec(),
                (None, Some(attempt)) => self.room_lamps(attempt),
                (None, None) => Vec::new(),
            };
            let mut out = Vec::new();
            self.watch.end(&lamps, &mut out);
            out.into_iter().for_each(|e| self.event(e));
        }
    }

    // ---------------------------------------------------------------------------------------
    // Settled notes
    // ---------------------------------------------------------------------------------------

    fn on_settled(&mut self, id: AttemptId, record: RoundRecord) {
        let results = record.results.clone();
        let standing = record_standing(&record);
        self.give_round(id, record.outcome, record.results, record.participants, standing);
        self.relay(Recipient::Seat(self.host_seat), PeerMessage::SettledAck { attempt_id: id });
        self.raise_floor_with(id, Some(&results));
    }

    /// `RoundFinished` of an attempt, once.
    fn give_round(
        &mut self,
        id: AttemptId,
        outcome: Outcome,
        results: Vec<(Seat, bmz_arena_proto::SeatResult)>,
        participants: Vec<Participant>,
        standing: Option<Standing>,
    ) {
        if self.settled.contains(id) {
            return;
        }
        self.settled.insert(id);
        self.released.remove(&id);
        self.event(ArenaEvent::RoundFinished {
            attempt_id: id,
            outcome,
            results,
            participants,
            standing,
        });
    }

    fn on_settled_ack(&mut self, from: Seat, id: AttemptId) {
        if let Some(host) = self.host.as_mut()
            && let Some((_, set)) = host.unacked.get_mut(&id)
        {
            set.remove(&from);
            if set.is_empty() {
                host.unacked.remove(&id);
            }
        }
    }

    // ---------------------------------------------------------------------------------------
    // Output helpers
    // ---------------------------------------------------------------------------------------

    pub(crate) fn event(&mut self, event: ArenaEvent) {
        self.out.push(Output::Event(event));
    }

    pub(crate) fn hello_message(&self) -> PeerMessage {
        PeerMessage::Hello {
            protocol: PROTOCOL,
            version: self.cfg.version.clone(),
            name: self.cfg.my_name.clone(),
            caps: vec![cap::START_TRANSACTION.to_string(), cap::ROOM_OPTIONS.to_string()],
        }
    }

    /// Answers the local player's request. The `revision` is a placeholder here: `finish`
    /// rewrites it to the revision of the room as the input leaves, so that it can be used as the
    /// `expected_revision` of the next action.
    ///
    /// The answer to one request is the first one: it is recorded once (`record_result`), and a
    /// later answer to the same `request_id` (a refused duplicate) is only emitted
    /// (`answer_event`), never recorded.
    pub(crate) fn emit_result(&mut self, request_id: u64, ok: bool, error: Option<ErrorCode>) {
        self.record_result(request_id, ok, error);
        self.answer_event(request_id, ok, error);
    }

    /// Writes the answer into the request log. Does nothing when the request already has one.
    fn record_result(&mut self, request_id: u64, ok: bool, error: Option<ErrorCode>) {
        if let Some(record) = self.req_log.iter_mut().find(|r| r.id == request_id)
            && record.result.is_none()
        {
            record.result = Some((ok, error));
        }
    }

    /// Emits the answer without touching the request log.
    pub(crate) fn answer_event(&mut self, request_id: u64, ok: bool, error: Option<ErrorCode>) {
        let revision = self.revision;
        self.event(ArenaEvent::ActionResult { request_id, revision, ok, error });
    }

    // ---------------------------------------------------------------------------------------
    // The room as shown
    // ---------------------------------------------------------------------------------------

    /// The room: generated by the host, adopted by a member.
    pub(crate) fn room(&self) -> RoomState {
        match &self.host {
            Some(host) => view::room_state(&host.m, &host.agg, &self.seats, host.host_seq),
            None => self.mirror.room.clone(),
        }
    }

    /// The local player's decision is in force: the chart and the settings are fixed.
    fn locked_in(&self, room: &RoomState) -> bool {
        let mine = room.seats.iter().find(|v| v.seat == self.my_seat);
        if self.mirror.pending_decision() {
            return true;
        }
        if !matches!(self.local, LocalPlay::Idle | LocalPlay::Dropping { .. }) {
            return true;
        }
        // In a phase this version does not know, `ready` says nothing about a decision that can
        // still be taken back: the seat may leave.
        if mine.is_some_and(|v| v.ready) && room.phase != bmz_arena_proto::Phase::Unknown {
            return true;
        }
        // The picker's own proposal stays its decision even before it is ready.
        room.picker == self.my_seat
            && room.attempt.as_ref().is_some_and(|a| a.outcome.is_none())
            && matches!(
                room.phase,
                bmz_arena_proto::Phase::Proposed
                    | bmz_arena_proto::Phase::Confirm
                    | bmz_arena_proto::Phase::Starting
            )
    }

    fn cancelling_in(&self) -> bool {
        self.mirror.pending_cancel() || matches!(self.local, LocalPlay::Dropping { .. })
    }

    fn snapshot_of(&self, room: RoomState) -> ArenaSnapshot {
        let locked = self.locked_in(&room);
        let cancelling = self.cancelling_in();
        let allowed = self.allowed(&room, locked, cancelling);
        ArenaSnapshot {
            room_id: self.cfg.room_id.clone(),
            revision: self.revision,
            my_seat: self.my_seat,
            my_membership_id: self.membership_id(),
            is_host: self.is_host(),
            room,
            locked,
            cancelling,
            reconnecting: matches!(self.link, Link::Down { .. }),
            leaving: self.leaving,
            allowed,
        }
    }

    /// Bumps the revision when the shown state changed since the last call.
    pub(crate) fn commit_view(&mut self) {
        let mut snapshot = self.snapshot_of(self.room());
        snapshot.revision = 0;
        if self.last_snapshot.as_ref() != Some(&snapshot) {
            if self.last_snapshot.is_some() {
                self.revision += 1;
            }
            self.last_snapshot = Some(snapshot);
            self.state_changed = true;
        }
    }

    // ---------------------------------------------------------------------------------------
    // Status
    // ---------------------------------------------------------------------------------------

    fn cmd_status(&mut self, status: PlayerStatus) {
        self.my_status = status;
        self.status_given = true;
        if self.status_sent == Some(status) {
            return;
        }
        if self.is_host() {
            self.status_sent = Some(status);
            let me = self.my_seat;
            if let Some(entry) = self.seats.get_mut(&me) {
                entry.status = status;
            }
            self.match_event(Ev::Status { from: me });
        } else if self.link_up() {
            self.status_sent = Some(status);
            self.relay(
                Recipient::Seat(self.host_seat),
                PeerMessage::Status {
                    scene: status.scene,
                    can_start: status.can_start,
                    reason: status.reason,
                    extras: status.extras,
                },
            );
        }
    }

    // ---------------------------------------------------------------------------------------
    // Time
    // ---------------------------------------------------------------------------------------

    fn run_deadlines(&mut self) {
        if self.boot_at.take().is_some() {
            let hello = self.hello_message();
            self.relay(Recipient::All, hello);
            self.sync_state();
        }
        if self.is_host() && self.link_up() {
            self.match_time();
        }
        if self.local.deadline().is_some_and(|d| self.now >= d) {
            self.local_step(|local, cx| local.on_time(cx));
        }
        let mut events = Vec::new();
        self.watch.on_time(self.now, &mut events);
        events.into_iter().for_each(|e| self.event(e));
        self.mirror_time();
        self.beat();
    }

    // ---------------------------------------------------------------------------------------
    // Closing
    // ---------------------------------------------------------------------------------------

    /// The room is over for this device.
    pub(crate) fn close(&mut self, reason: CloseReason) {
        if self.closed {
            return;
        }
        if matches!(reason, CloseReason::HostLeft | CloseReason::HostLost) {
            // An attempt whose release was given and that nobody settled is void, unless a
            // `State` this device adopted shows how the host settled it: the host gave that
            // round (its `State` goes before its `Settled`, and its `last_settled` and history
            // stay in every later `State`, also after the room moved on to the next round), and
            // a device that was cut before the `Settled` gives the same one (Review 4, point 1).
            let mut ids = self.unsettled_released();
            if let Some(id) = self.shown_attempt()
                && !self.settled.contains(id)
                && !ids.contains(&id)
            {
                ids.push(id);
                ids.sort();
            }
            // An attempt this device saw in progress, whose `last_settled` or history record in
            // the last adopted `State` has this device among its players and that was not given
            // (it was cut before it learned of the release and the room moved on, Review 6,
            // point 1).
            for id in self.seen_settled() {
                if !self.settled.contains(id) && !ids.contains(&id) {
                    ids.push(id);
                }
            }
            ids.sort();
            for id in ids {
                match self.shown_settlement(id) {
                    Some((outcome, results, participants, standing)) => {
                        self.give_round(id, outcome, results, participants, standing);
                    }
                    None => {
                        let outcome = Outcome::Void {
                            reason: AbortReason {
                                code: ErrorCode::Disconnected,
                                seat: None,
                                stage: None,
                            },
                        };
                        let mut participants = self.released.get(&id).cloned().unwrap_or_default();
                        if participants.is_empty() {
                            participants = self.participants_known(id);
                        }
                        // Where the match stands is told only while the room shows this
                        // attempt: later it is another round's, or another match's.
                        let room = self.room();
                        let standing = room
                            .attempt
                            .as_ref()
                            .is_some_and(|a| a.attempt_id == id && a.outcome.is_none())
                            .then_some(Standing { round: room.round, scores: room.scores });
                        self.give_round(id, outcome, Vec::new(), participants, standing);
                    }
                }
            }
        }
        self.raise_floor(AttemptId(u64::MAX));
        self.event(ArenaEvent::Closed { reason });
        self.closed = true;
        self.leaving = self.leaving || reason == CloseReason::Left;
    }

    /// For a member: the attempts the last adopted `State` shows as settled (`last_settled`, the
    /// history) that this device saw in progress and played in: its seat and entry are among the
    /// recorded participants; when the entries cannot tell, this `Session` must have been given
    /// the attempt (`played`), as in `took_part`.
    fn seen_settled(&self) -> Vec<AttemptId> {
        if self.host.is_some() {
            return Vec::new();
        }
        let room = &self.mirror.room;
        let last = room.last_settled.iter().map(|r| (r.attempt_id, &r.participants));
        let history = room.history.iter().map(|r| (r.attempt_id, &r.participants));
        last.chain(history)
            .filter(|(id, participants)| {
                self.saw_live(*id) && self.in_participants(participants, *id)
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// For a member: the attempt the last adopted `State` shows as decided in its `attempt`
    /// (the room has not moved on yet).
    fn shown_attempt(&self) -> Option<AttemptId> {
        if self.host.is_some() {
            return None;
        }
        let attempt = self.mirror.room.attempt.as_ref()?;
        attempt.outcome.as_ref()?;
        // A device that took a seat over (or joined) once the round was decided never played it,
        // and one that watched a round another device played on its seat did not either (Review
        // 6, point 3): it must have seen the round live and be one of its players.
        (self.saw_live(attempt.attempt_id) && self.took_part(attempt)).then_some(attempt.attempt_id)
    }

    /// For a member: how the host settled attempt `id`, as the last adopted `State` shows it,
    /// with the outcome and the results the host's `RoundFinished` has. Looked up in
    /// `last_settled` (decided or void, until the next attempt settles), in the history (decided
    /// rounds) and in the shown attempt, so the room moving on to the next round does not hide
    /// it. A shown void attempt has only the results the seats show.
    fn shown_settlement(&self, id: AttemptId) -> Option<Settlement> {
        if self.host.is_some() {
            return None;
        }
        let room = &self.mirror.room;
        if let Some(last) = room.last_settled.as_ref().filter(|last| last.attempt_id == id) {
            return Some((
                last.outcome.clone(),
                last.results.clone(),
                last.participants.clone(),
                last.standing.clone(),
            ));
        }
        if let Some(record) = room.history.iter().find(|record| record.attempt_id == id) {
            return Some((
                record.outcome.clone(),
                record.results.clone(),
                record.participants.clone(),
                record_standing(record),
            ));
        }
        let attempt = room.attempt.as_ref().filter(|attempt| attempt.attempt_id == id)?;
        let outcome = attempt.outcome.clone()?;
        let mut seats: Vec<_> = room.seats.iter().collect();
        seats.sort_by_key(|seat| seat.seat);
        let results = seats
            .into_iter()
            .filter_map(|seat| seat.result.clone().map(|result| (seat.seat, result)))
            .collect();
        Some((outcome, results, attempt.participants.clone(), None))
    }

    /// The attempts whose release was given and that were not given as a finished round, in
    /// order: those this device took part in and knows to be released (`released`: it gave a
    /// `ReleaseStart`, or a `State` it adopted showed the release, whatever became of its
    /// `LocalPlay` and of the room since) and the host's own `Match`. `close` gives these as
    /// void rounds, except those `shown_settlement` knows to be settled (a member's last `State`
    /// carries them): those are given with that outcome.
    fn unsettled_released(&self) -> Vec<AttemptId> {
        let mut ids: BTreeSet<AttemptId> = self.released.keys().copied().collect();
        // A member has nothing more to add: the last `State` it adopted went through
        // `adopt_state`, which keeps an attempt it shows as released in `released`.
        if let Some(host) = &self.host
            && host.m.released_or_later()
        {
            ids.extend(host.m.attempt_id());
        }
        ids.into_iter().filter(|id| !self.settled.contains(*id)).collect()
    }

    // ---------------------------------------------------------------------------------------
    // Finishing an input
    // ---------------------------------------------------------------------------------------

    fn finish(&mut self) -> Vec<Output> {
        if !self.closed {
            self.drain();
            self.sync_state();
            let live = |session: &Session, seat: Seat| session.seat_live(seat);
            let mut events = Vec::new();
            let snapshot_live: Vec<(Seat, bool)> =
                self.seats.keys().map(|seat| (*seat, live(self, *seat))).collect();
            self.watch.release_live(
                &|seat| snapshot_live.iter().any(|(s, l)| *s == seat && *l),
                &mut events,
            );
            events.into_iter().for_each(|e| self.event(e));
        }
        self.commit_view();
        let revision_now = self.revision;
        for out in &mut self.out {
            if let Output::Event(ArenaEvent::ActionResult { revision, .. }) = out {
                *revision = revision_now;
            }
        }
        if self.state_changed {
            self.state_changed = false;
            self.out.push(Output::Event(ArenaEvent::StateChanged));
        }
        std::mem::take(&mut self.out)
    }

    /// The messages between the host's two halves, one at a time.
    fn drain(&mut self) {
        while let Some(item) = self.queue.pop_front() {
            match item {
                Internal::ToLocal(id, body) => {
                    if self.admit_local(id, &body) != Admit::Reject {
                        let me = self.my_seat;
                        self.local_side(me, id, body);
                    }
                }
                Internal::ToMatch(message) => self.internal_to_match(message),
            }
        }
    }

    fn internal_to_match(&mut self, message: PeerMessage) {
        let me = self.my_seat;
        let admit = self.admit_attempt(me, &message, true);
        if admit == Admit::Reject {
            return;
        }
        if let PeerMessage::Attempt { attempt_id, body } = message {
            match &body {
                AttemptBody::Aborted => {}
                _ if admit == Admit::Past => return,
                _ => {}
            }
            if admit == Admit::Current {
                self.match_attempt_event(me, body);
            }
            let _ = attempt_id;
        }
    }
}

impl Session {
    // ---------------------------------------------------------------------------------------
    // The host: carrying out transitions
    // ---------------------------------------------------------------------------------------

    /// Runs one transition of `Match` and carries out what it produced.
    pub(crate) fn match_step<T>(
        &mut self,
        step: impl FnOnce(Match, &mut Cx) -> (Match, T),
    ) -> Option<T> {
        let host = self.host.as_mut()?;
        let m = std::mem::replace(&mut host.m, Match::Idle);
        let mut cx = Cx {
            now: self.now,
            t: &self.cfg.timeouts,
            seats: &mut self.seats,
            agg: &mut host.agg,
            ids: &mut self.ids,
            acts: Vec::new(),
        };
        let (m, value) = step(m, &mut cx);
        let acts = std::mem::take(&mut cx.acts);
        host.m = m;
        self.run_acts(acts);
        Some(value)
    }

    pub(crate) fn match_event(&mut self, ev: Ev) {
        self.match_step(|m, cx| (m.on(cx, ev), ()));
    }

    fn match_time(&mut self) {
        self.match_step(|m, cx| (m.on_time(cx), ()));
    }

    pub(crate) fn match_request(&mut self, from: Seat, req: Req) -> Result<(), ErrorCode> {
        self.match_step(|m, cx| m.request(cx, from, req)).unwrap_or(Err(ErrorCode::NotHost))
    }

    fn run_acts(&mut self, acts: Vec<Act>) {
        if acts.is_empty() {
            return;
        }
        // The state goes out before anything that depends on it.
        self.sync_state();
        for act in acts {
            match act {
                Act::Attempt { to, id, body } => self.host_send(to, id, body),
                Act::Ping { to, id } => self.host_message(to, PeerMessage::Ping { id }),
                Act::Query { id, chart } => {
                    self.event(ArenaEvent::QueryChart { attempt_id: id, chart });
                }
                Act::Settle { id, record } => self.settle(id, record),
            }
        }
    }

    fn host_message(&mut self, to: Seat, message: PeerMessage) {
        if to == self.my_seat {
            return;
        }
        self.relay(Recipient::Seat(to), message);
    }

    /// A message of the host to seats; the host's own seat is reached through the queue.
    fn host_send(&mut self, to: Recipient, id: AttemptId, body: AttemptBody) {
        let message = PeerMessage::Attempt { attempt_id: id, body: body.clone() };
        match to {
            Recipient::All => {
                self.relay(Recipient::All, message);
                self.queue.push_back(Internal::ToLocal(id, body));
            }
            Recipient::Seat(seat) if seat == self.my_seat => {
                self.queue.push_back(Internal::ToLocal(id, body));
            }
            Recipient::Seat(_) => self.relay(to, message),
        }
    }

    /// The attempt is settled: every seat is told, and the host gives its own `RoundFinished`.
    fn settle(&mut self, id: AttemptId, record: RoundRecord) {
        let me = self.my_seat;
        let targets: SeatSet = self.seats.keys().copied().filter(|s| *s != me).collect();
        if let Some(host) = self.host.as_mut() {
            if !targets.is_empty() {
                host.unacked.insert(id, (record.clone(), targets.clone()));
            }
            while host.unacked.len() > UNACKED_KEPT {
                host.unacked.pop_first();
            }
        }
        for seat in targets {
            self.relay(
                Recipient::Seat(seat),
                PeerMessage::Settled { attempt_id: id, record: record.clone() },
            );
        }
        self.give_round(
            id,
            record.outcome.clone(),
            record.results.clone(),
            record.participants.clone(),
            record_standing(&record),
        );
        self.raise_floor_with(id, Some(&record.results));
    }

    /// Generates the room state and sends it to everyone when it changed.
    pub(crate) fn sync_state(&mut self) {
        let Some(host) = self.host.as_mut() else { return };
        let mut room = view::room_state(&host.m, &host.agg, &self.seats, host.host_seq);
        if let Some(last) = &host.last_sent
            && *last == room
        {
            return;
        }
        host.host_seq = host.host_seq.saturating_add(1);
        room.host_seq = host.host_seq;
        host.last_sent = Some(room.clone());
        self.relay(Recipient::All, PeerMessage::State(room));
    }

    fn send_state_to(&mut self, seat: Seat) {
        let Some(host) = self.host.as_ref() else { return };
        let room = view::room_state(&host.m, &host.agg, &self.seats, host.host_seq);
        self.relay(Recipient::Seat(seat), PeerMessage::State(room));
    }

    /// Everything the host still owes a seat that asked for the state, in this order: the state,
    /// the notes and aborts owed, the answer of the request the `Sync` names, and `SyncDone`.
    ///
    /// A request that was never received is answered as failed and recorded as such, so a copy of
    /// it that arrives later (a relay that reorders) is not carried out: the answer given is the
    /// one that holds.
    fn respond_sync(&mut self, seat: Seat, id: u64, request_id: Option<u64>) {
        self.sync_state();
        self.send_state_to(seat);
        self.send_owed(seat);
        if let Some(request_id) = request_id {
            let known = self
                .seats
                .get(&seat)
                .and_then(|e| e.requests.iter().find(|r| r.id == request_id))
                .map(|r| (r.result, r.attempt));
            match known {
                Some(((ok, error), attempt)) => self.answer(seat, request_id, ok, error, attempt),
                None => {
                    let result = (false, Some(ErrorCode::Timeout));
                    self.record_request(
                        seat,
                        seats::SeatReq { id: request_id, message: None, result, attempt: None },
                    );
                    self.answer(seat, request_id, false, Some(ErrorCode::Timeout), None);
                }
            }
        }
        let host_seq = self.host.as_ref().map_or(0, |h| h.host_seq);
        self.relay(Recipient::Seat(seat), PeerMessage::SyncDone { id, host_seq });
    }

    /// The notes and aborts a seat has not confirmed, and the start steps it is behind on.
    fn send_owed(&mut self, seat: Seat) {
        let Some(host) = self.host.as_ref() else { return };
        let mut messages: Vec<PeerMessage> = Vec::new();
        for (id, (record, set)) in &host.unacked {
            if set.contains(&seat) {
                messages.push(PeerMessage::Settled { attempt_id: *id, record: record.clone() });
            }
        }
        let abort = match &host.m {
            Match::Aborting { attempt_id, reason, waiting, .. } if waiting.contains(&seat) => {
                Some((*attempt_id, *reason))
            }
            _ => None,
        };
        let abort = abort.or_else(|| self.seats.get(&seat).and_then(|e| e.owes));
        if let Some((id, reason)) = abort {
            messages
                .push(PeerMessage::Attempt { attempt_id: id, body: AttemptBody::Abort { reason } });
        }
        match &host.m {
            Match::Preparing { attempt, prepared, .. }
                if attempt.players.contains(&seat) && !prepared.contains(&seat) =>
            {
                messages.push(PeerMessage::Attempt {
                    attempt_id: attempt.id,
                    body: AttemptBody::Prepare {
                        sha256: attempt.chart.sha256.clone(),
                        rules_revision: attempt.rules_revision,
                        players: attempt.players.clone(),
                        seed: attempt.seed,
                        bms_random_seed: attempt.bms_random_seed,
                    },
                });
            }
            Match::Loading { attempt, held, .. }
                if attempt.players.contains(&seat) && !held.contains(&seat) =>
            {
                messages
                    .push(PeerMessage::Attempt { attempt_id: attempt.id, body: AttemptBody::Load });
            }
            _ => {}
        }
        for message in messages {
            self.relay(Recipient::Seat(seat), message);
        }
    }

    /// The host's heartbeat: the latest `host_seq`, and what seats still owe or are owed.
    fn beat(&mut self) {
        let now = self.now;
        let heartbeat = self.cfg.timeouts.heartbeat;
        let Some(host) = self.host.as_mut() else { return };
        if now < host.beat_at {
            return;
        }
        host.beat_at = plus(now, heartbeat);
        if !self.link_up() || !self.others_up() {
            return;
        }
        self.sync_state();
        let seq = self.host.as_ref().map_or(0, |h| h.host_seq);
        self.relay(Recipient::All, PeerMessage::Beat { host_seq: seq });
        let up: Vec<Seat> = self
            .seats
            .iter()
            .filter(|(seat, e)| **seat != self.my_seat && e.is_up())
            .map(|(seat, _)| *seat)
            .collect();
        for seat in up {
            self.send_owed(seat);
        }
    }
}
