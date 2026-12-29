//! Messages between devices. The relay forwards them without reading them; the sender and the
//! addressee are in the relay's envelope ([`crate::ToRelay`], [`crate::FromRelay`]).

use crate::Sha256Hex;
use crate::chart::{ChartInfo, JudgeEvent};
use crate::ids::{AttemptId, PlayId, Seat, SessionId};
use crate::play::{PlayEndReason, PlayResult, PlayStart, Tick};
use crate::room::{AbortReason, ErrorCode, RoomState, RoundRecord, Scene, StartStage};
use crate::rules::{PlayExtras, PlayOptions};
use serde::{Deserialize, Serialize};

/// A message between two devices of a room.
///
/// Everything that belongs to one attempt is in [`PeerMessage::Attempt`]; the attempt id is unique
/// over the life of the room, so a message of it cannot be mistaken for one of another attempt or
/// match.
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
    },
    /// A member's screen and whether it can start (member -> host).
    Status {
        scene: Scene,
        can_start: bool,
        #[serde(default)]
        reason: Option<ErrorCode>,
        /// The member's settings as they are now, before anything is decided.
        #[serde(default, skip_serializing_if = "PlayExtras::is_default")]
        extras: PlayExtras,
    },
    /// The room state the host generated (host -> everyone or one seat).
    State(RoomState),
    /// Asks for the latest `State` and what the host still owes this seat (member -> host).
    /// `id` counts the member's `Sync`s; `request_id` names the request that waits for an answer.
    Sync {
        #[serde(default)]
        id: u64,
        #[serde(default)]
        request_id: Option<u64>,
    },
    /// The last message of the answer to a `Sync` (host -> that seat).
    SyncDone {
        id: u64,
        host_seq: u64,
    },
    /// Sent every few seconds: the host's latest `host_seq`. A member that is behind asks for a
    /// `State` with `Sync` (host -> members).
    Beat {
        host_seq: u64,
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
    /// The host's answer to a request (host -> the requester).
    ActionResult {
        request_id: u64,
        ok: bool,
        #[serde(default)]
        error: Option<ErrorCode>,
        host_seq: u64,
        /// The attempt an accepted `Propose` made.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt_id: Option<AttemptId>,
    },
    /// A message of one attempt.
    Attempt {
        attempt_id: AttemptId,
        body: AttemptBody,
    },
    /// How an attempt ended (host -> every seat). Kept and sent again until acknowledged.
    Settled {
        attempt_id: AttemptId,
        record: RoundRecord,
    },
    /// Receipt of a `Settled` (seat -> host).
    SettledAck {
        attempt_id: AttemptId,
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

/// The messages that belong to one attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum AttemptBody {
    /// Withdraws a proposal (picker -> host).
    Cancel { request_id: u64 },
    /// Accepts the proposal, or takes the acceptance back (member -> host).
    Ready {
        request_id: u64,
        ready: bool,
        #[serde(default)]
        options: Option<PlayOptions>,
    },
    /// Whether a seat owns the proposed chart (member -> host).
    Have {
        available: bool,
        #[serde(default)]
        reason: Option<ErrorCode>,
    },
    /// Asks every player to reserve the chart (host -> everyone).
    Prepare {
        sha256: Sha256Hex,
        rules_revision: u32,
        players: Vec<Seat>,
        seed: u64,
        bms_random_seed: u64,
    },
    /// The reservation was made (player -> host).
    Prepared,
    /// The reservation, the loading or the start failed (player -> host).
    StartFailed { stage: StartStage, error: ErrorCode },
    /// Everyone may load (host -> everyone).
    Load,
    /// The player waits for the release (player -> host).
    StartReady { play_id: PlayId },
    /// Releases the wait (host -> one seat).
    Release { lead_ms: u32 },
    /// The play clock started (player -> host).
    Started { play_id: PlayId },
    /// Aborts the attempt (host -> everyone or one seat).
    Abort { reason: AbortReason },
    /// The reservation, the loading and the wait were dropped (player -> host).
    Aborted,
    /// Registers a play with its applied values (player -> everyone).
    PlayStart(PlayStart),
    /// Judge events; `batch` counts from 0 per play (player -> everyone).
    Judges { play_id: PlayId, batch: u32, events: Vec<JudgeEvent> },
    /// Score and gauge updates (player -> everyone).
    Tick(Tick),
    /// The play ended or was quit (player -> everyone).
    PlayEnd { play_id: PlayId, reason: PlayEndReason },
    /// The final result (player -> everyone).
    Result(PlayResult),
    #[serde(other)]
    Unknown,
}
