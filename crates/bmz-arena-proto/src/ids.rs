//! Identifiers.

use serde::{Deserialize, Serialize};

/// Seat number, `1..=capacity`.
pub type Seat = u8;

/// Identifier of a room, assigned by whoever creates the room (the relay).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomId(pub String);

/// Identifier of a match (a run of rounds). The host reissues it when a new match starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(pub String);

impl SessionId {
    /// 16 lowercase hex digits of `v`.
    pub fn from_u64(v: u64) -> Self {
        Self(format!("{v:016x}"))
    }

    /// Whether this is 16 lowercase hex digits.
    pub fn is_valid(&self) -> bool {
        self.0.len() == 16 && self.0.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }
}

/// One attempt to play one chart. At least 1 and increasing over the life of the room, so a
/// message that carries it cannot be mistaken for one of another attempt or match.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct AttemptId(pub u64);

/// One play, numbered by the player application.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct PlayId(pub u64);

/// Generation of one connection of a seat to the relay, issued by the relay and increasing
/// within a room. A message carries the generation of the connection it was sent over, so a
/// message of an older connection of the same seat can be told apart.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Conn(pub u64);

/// One entry of a device into a seat, issued by the relay at each `Join` and increasing within a
/// room. A `Resume` does not change it, so a different value at the same seat is a different
/// device. 0 means the relay did not send one.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct MembershipId(pub u64);
