//! Messages between a device and the relay. The relay does not read `body`.

use crate::ids::{Conn, RoomId, Seat};
use crate::peer::PeerMessage;
use serde::{Deserialize, Serialize};

/// Who a message goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recipient {
    All,
    Seat(Seat),
}

/// Device -> relay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum ToRelay {
    Join {
        room: RoomId,
        name: String,
        protocol: u32,
        #[serde(default)]
        ticket: Option<String>,
    },
    Resume {
        room: RoomId,
        seat: Seat,
        token: String,
    },
    Send {
        to: Recipient,
        body: PeerMessage,
    },
    Leave,
    #[serde(other)]
    Unknown,
}

/// Relay -> device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum FromRelay {
    /// The answer to `Join` and `Resume`.
    Welcome(Welcome),
    Joined {
        seat: Seat,
        name: String,
        conn: Conn,
    },
    Left {
        seat: Seat,
    },
    Down {
        seat: Seat,
    },
    Up {
        seat: Seat,
        conn: Conn,
    },
    Msg {
        from: Seat,
        conn: Conn,
        body: PeerMessage,
    },
    Closed {
        reason: CloseReason,
    },
    #[serde(other)]
    Unknown,
}

/// What the relay tells a device that entered or resumed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Welcome {
    pub seat: Seat,
    pub conn: Conn,
    pub token: String,
    pub host: Seat,
    pub capacity: u8,
    pub resumed: bool,
    /// The seats other than the device's own.
    pub seats: Vec<SeatInfo>,
}

/// One other seat at the time of a `Welcome`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatInfo {
    pub seat: Seat,
    pub name: String,
    /// The latest generation of the seat's connection.
    pub conn: Conn,
    /// Milliseconds since the seat's connection dropped, when it is down.
    #[serde(default)]
    pub down_ms: Option<u64>,
}

/// Why the room is closed for a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    /// The device's own leaving (made by the session).
    Left,
    HostLeft,
    /// The host did not come back in time.
    HostLost,
    Kicked,
    /// The seat is no longer kept, or the token is wrong.
    ResumeRefused,
    Full,
    NotFound,
    VersionMismatch,
    RelayError,
    #[serde(other)]
    Unknown,
}
