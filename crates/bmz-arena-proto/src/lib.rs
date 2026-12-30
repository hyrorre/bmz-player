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
pub use relay::{CloseReason, FromRelay, Recipient, SeatInfo, ToRelay, Welcome};
pub use room::*;
pub use rules::{
    ConstantRule, FREQ_MAX, FREQ_MIN, KeyConversion, PlayExtras, PlayOptions, PlayedLn,
    Restriction, RoomRules, RuleItem, RuleOptions, RuleViolation, assist,
};
pub use track::PlayTrack;

/// Protocol number of the peer-to-peer messages (`Hello.protocol`).
/// 2 since `SyncDone` and `ActionResult.attempt_id`: a host that does not send them cannot be
/// answered by this version's `Sync`, so a different number is refused at `Hello`.
/// It stays 2 although `RoundRecord.attempt_id` and `RoomState.last_settled` were added later
/// (Review 4), and `Participant`, the `participants` of `AttemptView`, `RoundRecord` and
/// `SettledRecord`, and `Welcome.membership_id` after that (Review 5): 2 has not been released,
/// the fields are all read with a default, and an older reader skips the fields it does not know.
/// The same holds for `PlayExtras` (in `Status`, `PlayOptions`, `PlayStart`, `SeatView`) and
/// `SeatPlay` (in `SeatView`, `SeatResult`), added after that.
/// `sides` (in `PlayOptions`, `PlayStart`), added later still, is read with a default too, and
/// so are `RoundRecord.scores` and `SettledRecord.standing`.
pub const PROTOCOL: u32 = 2;
/// How long a seat that dropped during a play may take to come back, in milliseconds. A drop of
/// this length or more is a forfeit. The relay and the devices use this one value: the relay
/// records such a drop in `SeatInfo::lapsed_conn`, and a host that was away learns of it there.
pub const PLAY_RESUME_MS: u64 = 15_000;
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
