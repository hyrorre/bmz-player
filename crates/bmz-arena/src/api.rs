//! The types a caller uses to drive a [`Session`](crate::Session).

use bmz_arena_proto::{
    AbortReason, AttemptId, ChartInfo, ErrorCode, FromRelay, JudgeEvent, MembershipId, Participant,
    PlayEndReason, PlayExtras, PlayId, PlayOptions, PlayResult, PlayStart, RoomId, RoomRules,
    RoomSettings, RoomState, RuleOptions, Scene, Seat, SeatResult, Sha256Hex, Standing, Tick,
    ToRelay, Welcome,
};
pub use bmz_arena_proto::{CloseReason, Recipient};
use std::time::Duration;

/// Source of the session id, attempt seeds and random numbers. Tests pass a fixed sequence.
pub type IdSource = Box<dyn FnMut() -> u64 + Send>;

/// Time limits of the state machine. They are the design's example values, not measured ones.
/// A limit is never extended by a resend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeouts {
    /// A member sent a request and waits for `ActionResult`.
    pub action: Duration,
    /// A member sent `Sync` and waits for the `State`.
    pub resync: Duration,
    /// The host accepted a proposal and waits for every `Have`.
    pub have: Duration,
    /// The host entered `Preparing` and waits for every reservation. A device also waits this
    /// long for the player's `PrepareResult`.
    pub prepare: Duration,
    /// The host decided `Load` and waits for every seat to hold.
    pub load: Duration,
    /// The host decided the release and waits for every `Started`. A device also waits this
    /// long for `PlayStarted` after `ReleaseStart`.
    pub started: Duration,
    /// The host decided to abort and waits for every `Aborted`. A device also waits this long
    /// for `StartCancelled`.
    pub abort_confirm: Duration,
    /// Added to the host's limits for the limits a member keeps on its own: waiting for `Load`
    /// is `prepare + member_margin` and waiting for `Release` is `load + member_margin`.
    pub member_margin: Duration,
    /// A seat that dropped during a play can return to the same play within this time. Where the
    /// host judges a drop it did not see the end of (it was away itself), the relay's
    /// `PLAY_RESUME_MS` is the limit, whatever this is set to.
    pub play_resume: Duration,
    /// How long after the chart's end time a result is waited for.
    pub result_grace: Duration,
    /// Interval of the round-trip measurement from entering `Starting`.
    pub ping_interval: Duration,
    /// Number of pings.
    pub ping_count: u32,
    /// From the release to chart time 0.
    pub lead_ms: u32,
    /// Interval of the host's `Beat` (the latest `host_seq` and what a seat still owes or is
    /// owed), which lets a member notice a lost `State`.
    pub heartbeat: Duration,
}

impl Timeouts {
    /// The lowest value of a period: shorter ones are raised to it, so that a caller that polls at
    /// `next_deadline()` always makes progress (`heartbeat` has its own floor).
    pub const MIN_PERIOD: Duration = Duration::from_millis(100);
    /// The lowest `heartbeat`.
    pub const MIN_HEARTBEAT: Duration = Duration::from_secs(1);

    /// The values a session really uses: every period at least [`Self::MIN_PERIOD`], `heartbeat`
    /// at least [`Self::MIN_HEARTBEAT`], `ping_count` at most 10.
    pub fn clamped(mut self) -> Self {
        let floor = |d: Duration| d.max(Self::MIN_PERIOD);
        self.action = floor(self.action);
        self.resync = floor(self.resync);
        self.have = floor(self.have);
        self.prepare = floor(self.prepare);
        self.load = floor(self.load);
        self.started = floor(self.started);
        self.abort_confirm = floor(self.abort_confirm);
        self.member_margin = floor(self.member_margin);
        self.play_resume = floor(self.play_resume);
        self.result_grace = floor(self.result_grace);
        self.ping_interval = floor(self.ping_interval);
        self.ping_count = self.ping_count.min(10);
        self.heartbeat = self.heartbeat.max(Self::MIN_HEARTBEAT);
        self
    }
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            action: Duration::from_secs(5),
            resync: Duration::from_secs(5),
            have: Duration::from_secs(10),
            prepare: Duration::from_secs(5),
            load: Duration::from_secs(60),
            started: Duration::from_secs(10),
            abort_confirm: Duration::from_secs(5),
            member_margin: Duration::from_secs(5),
            play_resume: Duration::from_millis(bmz_arena_proto::PLAY_RESUME_MS),
            result_grace: Duration::from_secs(15),
            ping_interval: Duration::from_secs(1),
            ping_count: 3,
            lead_ms: 2000,
            heartbeat: Duration::from_secs(5),
        }
    }
}

/// What a session needs to know when it is created.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub room_id: RoomId,
    pub my_name: String,
    pub version: String,
    /// Used by the host only; a member takes them from the host's `State`.
    pub settings: RoomSettings,
    pub rules: RoomRules,
    pub timeouts: Timeouts,
    /// What the relay answered when this device entered (`resumed` is false).
    pub welcome: Welcome,
}

/// The screen and start readiness of the local player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerStatus {
    pub scene: Scene,
    pub can_start: bool,
    pub reason: Option<ErrorCode>,
    pub extras: PlayExtras,
}

/// An operation of the local player on the room.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Propose {
        chart: ChartInfo,
        options: PlayOptions,
        ready: bool,
    },
    /// `ready: false` takes back the acceptance of the attempt it names, and only of that one:
    /// naming another attempt than the one this seat accepted (or still waits an answer for)
    /// is refused as `WrongAttempt`.
    Ready {
        attempt_id: AttemptId,
        ready: bool,
        options: Option<PlayOptions>,
    },
    /// `None` means the proposal this seat is waiting an answer for (it has no number yet).
    Cancel {
        attempt_id: Option<AttemptId>,
    },
    /// Host only.
    SetRules {
        rules: RuleOptions,
        require_same_layout: bool,
    },
    /// Host only.
    SetSettings {
        settings: RoomSettings,
    },
    /// Host only.
    NextRound,
    Leave,
}

/// From the local player application to the session.
#[derive(Debug, Clone, PartialEq)]
pub enum ArenaCommand {
    Status(PlayerStatus),
    /// An action; one refused with `stale_state` is tried again after a fresh `snapshot()`.
    Action {
        request_id: u64,
        expected_revision: u64,
        action: Action,
    },
    /// Asks the host for its latest state. Normally not needed: the host's `Beat` makes a
    /// member ask by itself.
    Sync,
    ChartStatus {
        attempt_id: AttemptId,
        available: bool,
        reason: Option<ErrorCode>,
    },
    PrepareResult {
        attempt_id: AttemptId,
        ok: bool,
        error: Option<ErrorCode>,
    },
    StartResult {
        attempt_id: AttemptId,
        start_id: u64,
        ok: bool,
        error: Option<ErrorCode>,
    },
    StartFailed {
        attempt_id: AttemptId,
        error: ErrorCode,
    },
    PlayStart {
        attempt_id: AttemptId,
        start: PlayStart,
    },
    StartReady {
        attempt_id: AttemptId,
        play_id: PlayId,
    },
    PlayStarted {
        attempt_id: AttemptId,
        play_id: PlayId,
    },
    StartCancelled {
        attempt_id: AttemptId,
    },
    Judges {
        play_id: PlayId,
        events: Vec<JudgeEvent>,
    },
    Tick(Tick),
    PlayEnd {
        play_id: PlayId,
        reason: PlayEndReason,
    },
    Result(PlayResult),
}

/// From the session to the local player application.
#[derive(Debug, Clone, PartialEq)]
pub enum ArenaEvent {
    ActionResult {
        request_id: u64,
        /// The revision of the room when the input that carried this answer was done, equal to
        /// the `snapshot().revision` taken right after it. It can be used as the next
        /// `expected_revision` as it is.
        revision: u64,
        ok: bool,
        error: Option<ErrorCode>,
    },
    /// The snapshot changed. This is the only notification that may be merged.
    StateChanged,
    /// A proposal arrived: check whether the chart is owned and move the cursor to it.
    QueryChart {
        attempt_id: AttemptId,
        chart: ChartInfo,
    },
    PrepareStart {
        attempt_id: AttemptId,
        sha256: Sha256Hex,
        rules: RoomRules,
    },
    /// `hold` is always `true`.
    StartChart {
        attempt_id: AttemptId,
        start_id: u64,
        sha256: Sha256Hex,
        md5: Option<String>,
        hold: bool,
        seed: u64,
        bms_random_seed: u64,
    },
    ReleaseStart {
        attempt_id: AttemptId,
        start_id: u64,
        lead_ms: u32,
    },
    AbortStart {
        attempt_id: AttemptId,
        reason: AbortReason,
    },
    /// Once per attempt that was released, possibly after the next selection began. The whole
    /// room is told (a device that took a seat over gets it too), so `winner` is a seat number:
    /// use `participants` to tell whose round it was. This device took part in it when
    /// `participants` holds `(my_seat, my_membership_id)`.
    RoundFinished {
        attempt_id: AttemptId,
        outcome: bmz_arena_proto::Outcome,
        results: Vec<(Seat, SeatResult)>,
        /// The seats and entries of the players when the attempt's start procedure began. Empty
        /// when the host did not give them (an older host) or the attempt was never given them.
        participants: Vec<Participant>,
        /// The round and the rounds won as the host settled this attempt, whatever the room has
        /// moved on to. `None` when that is not known: the host did not give it (an older host),
        /// or the room closed and this device no longer shows the attempt.
        standing: Option<Standing>,
    },
    OpponentBegin {
        seat: Seat,
        name: String,
        total_notes: u32,
    },
    OpponentJudges {
        seat: Seat,
        start_index: u32,
        codes: Vec<u8>,
    },
    OpponentEvents {
        seat: Seat,
        events: Vec<JudgeEvent>,
    },
    OpponentGauge {
        seat: Seat,
        time_us: i64,
        gauge: f32,
        gauge_type: Option<String>,
    },
    /// The clear lamp of an opponent's result that is possible for its play (the room takes the
    /// same ones). Once per `OpponentBegin` for which the room has a valid lamp, before its
    /// `OpponentEnd`, whichever of the plays ends last and whatever cut came between: a display
    /// that was not given the result gets the room's lamp just before its end. None for a seat
    /// that forfeited.
    ///
    /// The guarantee is for a device that started its own play (answered with `PlayStarted`).
    /// A device that could not start (it was cut before `ReleaseStart`, it did not answer
    /// `PlayStarted` before the start deadline, or the start failed) lets the attempt go at that
    /// point and its display of the opponent ends there: when the room has no result by then,
    /// there is no `OpponentResult`. The lamp is in `RoundFinished.results[].clear` that comes
    /// later.
    OpponentResult {
        seat: Seat,
        clear: u8,
    },
    /// Once for every `OpponentBegin`, when the attempt is let go.
    OpponentEnd {
        seat: Seat,
    },
    Closed {
        reason: CloseReason,
    },
}

/// Something that happened outside the session.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// From the local player application.
    Command(ArenaCommand),
    /// Whatever the relay sent, as it is.
    Relay(FromRelay),
    /// This device's own connection to the relay dropped.
    LinkDown,
}

/// What the session asks its caller to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// To the local player application, in order.
    Event(ArenaEvent),
    /// To the relay: `Send` and `Leave` only.
    Relay(Box<ToRelay>),
    /// Drop the connection (state cannot be resynchronised). The integration passes
    /// `Input::LinkDown`, reconnects with `Session::resume_request` and passes the answer.
    Disconnect { reason: ErrorCode },
}

/// For display. Whether an operation is possible is decided by [`Session::handle`](crate::Session::handle).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedActions {
    pub propose: Result<(), ErrorCode>,
    pub ready: Result<(), ErrorCode>,
    pub unready: Result<(), ErrorCode>,
    pub cancel: Result<(), ErrorCode>,
    pub next_round: Result<(), ErrorCode>,
    pub set_rules: Result<(), ErrorCode>,
    pub leave: Result<(), ErrorCode>,
}

/// The state to show.
#[derive(Debug, Clone, PartialEq)]
pub struct ArenaSnapshot {
    pub room_id: RoomId,
    /// Per device; not sent to other devices.
    pub revision: u64,
    pub my_seat: Seat,
    /// This device's entry, as the relay told it in `Welcome.membership_id`. 0 when the relay did
    /// not send it (unknown): then only seat numbers can be compared. A `Resume` does not change
    /// it, except that a 0 from the first `Welcome` is filled in once by a later `Welcome` that
    /// carries the value.
    pub my_membership_id: MembershipId,
    pub is_host: bool,
    /// What the host generated from its own state; a member's last adopted `State`.
    pub room: RoomState,
    /// This seat's decision is valid: the chart and the settings are fixed.
    pub locked: bool,
    pub cancelling: bool,
    pub reconnecting: bool,
    pub leaving: bool,
    pub allowed: AllowedActions,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The devices and the relay share one 15 s: the default of `play_resume` is that value.
    #[test]
    fn the_shared_play_resume_is_15_seconds() {
        assert_eq!(bmz_arena_proto::PLAY_RESUME_MS, 15_000);
        assert_eq!(
            Timeouts::default().play_resume,
            Duration::from_millis(bmz_arena_proto::PLAY_RESUME_MS)
        );
    }
}
