//! Message types, identifiers, room rules and judge-track storage shared by the arena
//! (head-to-head and multiplayer battle) endpoints. The state machine that uses them is in
//! `bmz-arena`; this crate has no I/O.
//!
//! All tagged enums use `#[serde(tag = "type", rename_all = "snake_case")]` and the message enum
//! carries an `Unknown` catch-all variant, so unknown message types deserialize instead of
//! failing. Unknown fields are ignored.

#![forbid(unsafe_code)]

mod chart;
mod ids;
mod peer;
mod play;
mod relay;
mod room;
mod rules;
mod track;

pub use chart::{ChartInfo, JudgeEvent, LayoutNote, branch_hash, lane_hash, layout_hash};
pub use ids::{AttemptId, Conn, MembershipId, PlayId, RoomId, Seat, SessionId};
pub use peer::{AttemptBody, PeerMessage};
pub use play::{PlayEndReason, PlayResult, PlayStart, Tick};
pub use relay::{CloseReason, FromRelay, Outage, Recipient, SeatInfo, ToRelay, Welcome};
pub use room::*;
pub use rules::{
    ConstantRule, PlayOptions, Restriction, RoomRules, RuleItem, RuleOptions, RuleViolation,
};
pub use track::PlayTrack;

/// Protocol number of the peer-to-peer messages (`Hello.protocol`).
/// 2 since `SyncDone` and `ActionResult.attempt_id`: a host that does not send them cannot be
/// answered by this version's `Sync`, so a different number is refused at `Hello`.
pub const PROTOCOL: u32 = 2;
/// Fewest seats of a room.
pub const MIN_CAPACITY: u8 = 2;
/// Most seats of a room.
pub const MAX_CAPACITY: u8 = 8;

/// Lowercase hex SHA-256 (64 digits).
pub type Sha256Hex = String;

/// Names of the capabilities a device announces in `Hello.caps`.
pub mod cap {
    /// The device runs the reserve, load, hold, release and confirm start procedure.
    pub const START_TRANSACTION: &str = "start_transaction_v1";
    /// The device understands the room options (`RoomRules`).
    pub const ROOM_OPTIONS: &str = "room_options_v1";
}
