//! Messages between devices. The relay forwards them without reading them; the sender and the
//! addressee are in the relay's envelope.

use crate::Sha256Hex;
use crate::chart::{ChartInfo, JudgeEvent};
use crate::ids::{AttemptId, PlayId, Seat, SessionId};
use crate::play::{PlayEndReason, PlayResult, PlayStart, Tick};
use crate::room::{AbortReason, ErrorCode, RoomState, Scene, StartStage};
use crate::rules::PlayOptions;
use serde::{Deserialize, Serialize};

/// A message between two devices of a room.
///
/// A message that has an `attempt_id` carries no `session_id`: the attempt id is unique over the
/// life of the room.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum PeerMessage {
    /// Exchange of the supported features (on entering and on resuming).
    Hello {
        protocol: u32,
        version: String,
        name: String,
        #[serde(default)]
        caps: Vec<String>,
        /// Identifies one start of the sender's application (0 when an old device does not send
        /// it). The host forgets what it kept of a seat when the seat comes with another one.
        #[serde(default)]
        epoch: u64,
    },
    /// A member's screen and whether it can start (member -> host).
    Status {
        scene: Scene,
        can_start: bool,
        #[serde(default)]
        reason: Option<ErrorCode>,
    },
    /// The decided room state (host -> everyone or one seat).
    State(RoomState),
    /// Asks for the latest `State` and the unconfirmed `Abort` (member -> host).
    Sync,
    /// Sent every few seconds: the host's latest `host_seq` and the session it belongs to. A
    /// member that is behind (or on another session) asks for a `State` with `Sync` (host ->
    /// members).
    Beat {
        host_seq: u64,
        session_id: SessionId,
        /// The `epoch` of the host's start (0 when an old host does not send it).
        #[serde(default)]
        epoch: u64,
    },
    /// A proposal; `ready` reserves the picker's own ready (picker -> host).
    Propose {
        request_id: u64,
        session_id: SessionId,
        round: u32,
        chart: ChartInfo,
        options: PlayOptions,
        ready: bool,
    },
    /// Withdraws a proposal (picker -> host).
    Cancel {
        request_id: u64,
        attempt_id: AttemptId,
    },
    /// Accepts the proposal, or takes the acceptance back (member -> host).
    Ready {
        request_id: u64,
        attempt_id: AttemptId,
        ready: bool,
        #[serde(default)]
        options: Option<PlayOptions>,
    },
    /// The host's answer to a request (host -> the requester).
    ActionResult {
        request_id: u64,
        ok: bool,
        #[serde(default)]
        error: Option<ErrorCode>,
        host_seq: u64,
    },
    /// Whether a seat owns the proposed chart (member -> host).
    Have {
        attempt_id: AttemptId,
        available: bool,
        #[serde(default)]
        reason: Option<ErrorCode>,
    },
    /// Asks every player to reserve the chart (host -> everyone).
    Prepare {
        attempt_id: AttemptId,
        sha256: Sha256Hex,
        rules_revision: u32,
        players: Vec<Seat>,
        seed: u64,
        bms_random_seed: u64,
    },
    /// The reservation was made (player -> host).
    Prepared {
        attempt_id: AttemptId,
    },
    /// The reservation, the loading or the start failed (player -> host).
    StartFailed {
        attempt_id: AttemptId,
        stage: StartStage,
        error: ErrorCode,
    },
    /// Everyone may load (host -> everyone).
    Load {
        attempt_id: AttemptId,
    },
    /// The player waits for the release (player -> host).
    StartReady {
        attempt_id: AttemptId,
        play_id: PlayId,
    },
    /// Releases the wait (host -> one seat).
    Release {
        attempt_id: AttemptId,
        lead_ms: u32,
    },
    /// The play clock started (player -> host).
    Started {
        attempt_id: AttemptId,
        play_id: PlayId,
    },
    /// Aborts the attempt (host -> everyone or one seat).
    Abort {
        attempt_id: AttemptId,
        reason: AbortReason,
    },
    /// The reservation, the loading and the wait were dropped (player -> host).
    Aborted {
        attempt_id: AttemptId,
    },
    /// Registers a play with its applied values (player -> everyone).
    PlayStart {
        attempt_id: AttemptId,
        #[serde(flatten)]
        start: PlayStart,
    },
    /// Judge events; `batch` counts from 0 per play (player -> everyone).
    Judges {
        attempt_id: AttemptId,
        play_id: PlayId,
        batch: u32,
        events: Vec<JudgeEvent>,
    },
    /// Score and gauge updates (player -> everyone).
    Tick {
        attempt_id: AttemptId,
        #[serde(flatten)]
        tick: Tick,
    },
    /// The play ended or was quit (player -> everyone).
    PlayEnd {
        attempt_id: AttemptId,
        play_id: PlayId,
        reason: PlayEndReason,
    },
    /// The final result (player -> everyone).
    Result {
        attempt_id: AttemptId,
        #[serde(flatten)]
        result: PlayResult,
    },
    /// Round-trip measurement.
    Ping {
        id: u32,
    },
    Pong {
        id: u32,
    },
    #[serde(other)]
    Unknown,
}
