//! The room state the host decides and distributes.

use crate::chart::ChartInfo;
use crate::ids::{AttemptId, MembershipId, PlayId, Seat, SessionId};
use crate::rules::RoomRules;
use serde::{Deserialize, Serialize};

/// How the picker of the next chart is decided. With two seats `Alternate` and `Rotate` are the
/// same.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickMode {
    #[default]
    Alternate,
    Rotate,
    Host,
    /// A value a newer version added; treated like `Alternate`.
    #[serde(other)]
    Unknown,
}

/// Room settings the host chooses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSettings {
    pub pick: PickMode,
    /// Rounds per match; 0 is unlimited.
    pub rounds: u32,
}

impl Default for RoomSettings {
    fn default() -> Self {
        Self { pick: PickMode::Alternate, rounds: 3 }
    }
}

/// Phase of the room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Idle,
    Proposed,
    Confirm,
    Starting,
    Aborting,
    Playing,
    Finished,
    /// A value a newer version added. A device that reads it shows the room but takes no
    /// action in it except leaving.
    #[serde(other)]
    Unknown,
}

/// What `Phase::Starting` is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartStage {
    Preparing,
    Loading,
    Released,
}

/// How far a seat has come in the start procedure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatStart {
    PrepareWait,
    Prepared,
    Loading,
    Held,
    Released,
    Started,
    Failed,
    /// A value a newer version added.
    #[serde(other)]
    Unknown,
}

/// Screen a player is on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scene {
    Select,
    Decide,
    Play,
    Result,
    #[default]
    /// Any other screen, also a screen a newer version added.
    #[serde(other)]
    Other,
}

/// Link state of a seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatLink {
    Connected,
    Disconnected,
    /// The seat has not confirmed that it dropped an aborted attempt.
    Unconfirmed,
    /// A value a newer version added; treated like `Disconnected`.
    #[serde(other)]
    Unknown,
}

/// Reason codes of refusals, aborts and voids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    StaleState,
    WrongSession,
    WrongAttempt,
    WrongPhase,
    NotHost,
    NotPicker,
    NotAllowed,
    NotInSelect,
    Busy,
    PeerBusy,
    PeerUnconfirmed,
    NotEnoughPlayers,
    ChartNotFound,
    RulesViolation,
    RulesChanged,
    Unsupported,
    Decided,
    AlreadyLoading,
    DuplicateRequest,
    Cancelled,
    Interrupted,
    LoadFailed,
    ChartMismatch,
    BranchMismatch,
    OptionsMismatch,
    LayoutMismatch,
    Timeout,
    Disconnected,
    HostLost,
    ResultMissing,
    Failed,
    #[serde(other)]
    Unknown,
}

/// Why an attempt did not start or did not count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbortReason {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<Seat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<StartStage>,
}

/// How an attempt ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Outcome {
    /// `winner` is `None` for a draw.
    Decided { winner: Option<Seat>, forfeits: Vec<Seat> },
    /// Nobody wins or loses.
    Void { reason: AbortReason },
}

/// Final values of a seat's play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatResult {
    pub play_id: PlayId,
    pub ex: u32,
    pub max_ex: u32,
    pub rule_mode: String,
    pub ln_policy: String,
    pub clear: Option<u8>,
    pub forfeited: bool,
}

/// One seat as the host sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatView {
    pub seat: Seat,
    pub name: String,
    pub link: SeatLink,
    pub caps_ok: bool,
    pub scene: Scene,
    pub can_start: bool,
    pub busy: Option<ErrorCode>,
    /// Whether the seat owns the proposed chart.
    pub have: Option<bool>,
    pub ready: bool,
    pub start: Option<SeatStart>,
    pub result: Option<SeatResult>,
}

/// The entry that held a seat when an attempt began: who a seat number meant for that attempt.
/// Another device that takes the seat later has another `membership_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Participant {
    pub seat: Seat,
    /// 0 means the relay did not issue one (unknown).
    #[serde(default)]
    pub membership_id: MembershipId,
}

/// The current attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptView {
    pub attempt_id: AttemptId,
    pub chart: ChartInfo,
    pub rules_revision: u32,
    pub stage: Option<StartStage>,
    /// The seats that play now. After the attempt finished this is the player still in the room:
    /// a seat that left or was taken over is no longer in it (see `participants`).
    pub players: Vec<Seat>,
    pub outcome: Option<Outcome>,
    /// The players of the attempt and their entries, as they were when the start procedure
    /// began. Empty while the attempt is proposed or confirmed. It does not change during the
    /// attempt, whatever happens to the seats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub participants: Vec<Participant>,
    /// The seat whose proposal this attempt is. It does not change during the attempt, also when
    /// that seat is left or taken by another device (`RoomState.picker` goes to the host then).
    /// After a decided round the picker of the next one is the seat after this one. `None`: the
    /// host did not send it; `RoomState.picker` is used in its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picker: Option<Seat>,
}

/// Rounds won by a seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Score {
    pub seat: Seat,
    pub wins: u32,
}

/// A finished round of the match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundRecord {
    /// The attempt this round was.
    #[serde(default)]
    pub attempt_id: AttemptId,
    pub round: u32,
    pub chart: ChartInfo,
    pub outcome: Outcome,
    pub results: Vec<(Seat, SeatResult)>,
    /// Who played the round: the seats and entries when its start procedure began.
    #[serde(default)]
    pub participants: Vec<Participant>,
}

/// How the latest attempt that settled ended, decided or void. A void attempt is not in the
/// history, so this is how a device that missed the `Settled` of an attempt (it was cut, or the
/// host went away) learns the outcome from a `State` even after the room moved on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettledRecord {
    pub attempt_id: AttemptId,
    pub outcome: Outcome,
    pub results: Vec<(Seat, SeatResult)>,
    /// Who played the attempt: the seats and entries when its start procedure began.
    #[serde(default)]
    pub participants: Vec<Participant>,
}

/// The state of the room, decided by the host and sent to everyone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomState {
    pub session_id: SessionId,
    /// Counts the host's changes; a member adopts only a newer one.
    pub host_seq: u64,
    pub host: Seat,
    pub settings: RoomSettings,
    pub rules: RoomRules,
    pub round: u32,
    pub picker: Seat,
    pub phase: Phase,
    pub attempt: Option<AttemptView>,
    pub seats: Vec<SeatView>,
    pub scores: Vec<Score>,
    pub draws: u32,
    pub history: Vec<RoundRecord>,
    /// The latest attempt that settled (decided or void), kept until the next one settles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_settled: Option<SettledRecord>,
    /// Why the previous attempt was withdrawn, aborted or void; cleared when the next proposal is
    /// accepted.
    pub notice: Option<AbortReason>,
}
