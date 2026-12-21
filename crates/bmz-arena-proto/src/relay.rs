//! Messages between a device and the relay. The relay does not read `body`.

use crate::ids::{Conn, MembershipId, RoomId, Seat};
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
        #[serde(default)]
        membership_id: MembershipId,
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
    /// The entry of this device itself (what `Joined.membership_id` is for the other seats). A
    /// `Resume` answers with the same value as the `Join` did. 0 means the relay did not send
    /// one (it is read as 0 when the field is missing), and the device cannot tell which entry
    /// it is.
    #[serde(default)]
    pub membership_id: MembershipId,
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
    /// The entry the seat is held by. Another value than before is another device.
    #[serde(default)]
    pub membership_id: MembershipId,
    /// Milliseconds since the seat's connection dropped, when it is down.
    #[serde(default)]
    pub down_ms: Option<u64>,
    /// Of the drops of this entry (since it joined) that are over, the ones of `PLAY_RESUME_MS`
    /// or longer: the generation of the connection that was lost last. `None` when there is
    /// none. The relay keeps this one value per entry (set when a `Resume` succeeds after such a
    /// drop, cleared when the seat is joined by a new device), so it does not depend on how many
    /// shorter or older drops there were. A drop that is not over is `down_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lapsed_conn: Option<Conn>,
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
