//! The seat table (every device keeps one, updated only by the relay's notices) and the one
//! check every received message goes through.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Instant;

use bmz_arena_proto::{
    AttemptBody, AttemptId, Conn, ErrorCode, MembershipId, PeerMessage, Scene, Seat, SeatLink,
};

use crate::api::PlayerStatus;
use crate::clean::clean_name;

pub(crate) type SeatSet = BTreeSet<Seat>;
pub(crate) type SeatMap<T> = BTreeMap<Seat, T>;

/// Requests of a seat kept for the removal of duplicates.
pub(crate) const REQUEST_LOG: usize = 32;

/// This device's own connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Link {
    Up { conn: Conn },
    Down { since: Instant },
}

/// The connection of one seat as the relay reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Presence {
    Up { conn: Conn },
    Down { since: Instant, last: Conn },
}

/// A request of a seat and how it was answered.
pub(crate) struct SeatReq {
    pub id: u64,
    /// `None`: the request was answered as failed by a `Sync` before it arrived (or without it
    /// ever arriving). A request of this id that comes later is not carried out.
    pub message: Option<PeerMessage>,
    pub result: (bool, Option<ErrorCode>),
    /// The attempt an accepted `Propose` made.
    pub attempt: Option<AttemptId>,
}

pub(crate) type RequestLog = VecDeque<SeatReq>;

pub(crate) struct SeatEntry {
    pub name: String,
    pub presence: Presence,
    /// The entry of the device that holds the seat (another value is another device).
    pub membership: MembershipId,
    // The rest is used by the host only.
    pub caps_ok: bool,
    pub status: PlayerStatus,
    /// An attempt whose abort this seat has not confirmed.
    pub owes: Option<(AttemptId, bmz_arena_proto::AbortReason)>,
    pub requests: RequestLog,
    /// The screen was left during this round.
    pub left_select: bool,
}

pub(crate) type Seats = BTreeMap<Seat, SeatEntry>;

impl SeatEntry {
    pub fn new(name: &str, presence: Presence, caps_ok: bool, membership: MembershipId) -> Self {
        Self {
            name: clean_name(name),
            presence,
            membership,
            caps_ok,
            status: PlayerStatus {
                scene: Scene::Other,
                can_start: false,
                reason: None,
                extras: Default::default(),
            },
            owes: None,
            requests: VecDeque::new(),
            left_select: false,
        }
    }

    pub fn is_up(&self) -> bool {
        matches!(self.presence, Presence::Up { .. })
    }

    pub fn link(&self) -> SeatLink {
        if self.owes.is_some() {
            SeatLink::Unconfirmed
        } else if self.is_up() {
            SeatLink::Connected
        } else {
            SeatLink::Disconnected
        }
    }

    /// Takes part in a proposal: connected, no unconfirmed abort, able to run the start procedure.
    pub fn eligible(&self) -> bool {
        self.link() == SeatLink::Connected && self.caps_ok
    }

    pub fn startable(&self) -> bool {
        self.eligible() && self.status.scene == Scene::Select && self.status.can_start
    }

    pub fn status_error(&self) -> ErrorCode {
        if self.status.scene != Scene::Select {
            ErrorCode::NotInSelect
        } else {
            self.status.reason.unwrap_or(ErrorCode::Busy)
        }
    }
}

pub(crate) fn eligible_seats(seats: &Seats) -> Vec<Seat> {
    seats.iter().filter(|(_, e)| e.eligible()).map(|(s, _)| *s).collect()
}

/// What a received message is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    /// A message of the room, not of an attempt.
    Room,
    /// A message of the attempt the receiver is on.
    Current,
    /// A message of an attempt that is over: changes nothing (an `Abort` is still answered).
    Past,
    Reject,
}

/// Kinds that only the host sends.
pub(crate) fn host_only(message: &PeerMessage) -> bool {
    match message {
        PeerMessage::State(_)
        | PeerMessage::Beat { .. }
        | PeerMessage::ActionResult { .. }
        | PeerMessage::SyncDone { .. }
        | PeerMessage::Settled { .. }
        | PeerMessage::Ping { .. } => true,
        PeerMessage::Attempt { body, .. } => {
            matches!(
                body,
                AttemptBody::Prepare { .. }
                    | AttemptBody::Load
                    | AttemptBody::Release { .. }
                    | AttemptBody::Abort { .. }
            )
        }
        _ => false,
    }
}

/// Kinds that are addressed to the host.
pub(crate) fn host_bound(message: &PeerMessage) -> bool {
    match message {
        PeerMessage::Status { .. }
        | PeerMessage::Sync { .. }
        | PeerMessage::Propose { .. }
        | PeerMessage::SettledAck { .. }
        | PeerMessage::Pong { .. } => true,
        PeerMessage::Attempt { body, .. } => matches!(
            body,
            AttemptBody::Cancel { .. }
                | AttemptBody::Ready { .. }
                | AttemptBody::Have { .. }
                | AttemptBody::Prepared
                | AttemptBody::StartFailed { .. }
                | AttemptBody::StartReady { .. }
                | AttemptBody::Started { .. }
                | AttemptBody::Aborted
        ),
        _ => false,
    }
}

/// Kinds of the plays of an attempt, which every device sees.
pub(crate) fn is_play(body: &AttemptBody) -> bool {
    matches!(
        body,
        AttemptBody::PlayStart(_)
            | AttemptBody::Judges { .. }
            | AttemptBody::Tick(_)
            | AttemptBody::PlayEnd { .. }
            | AttemptBody::Result(_)
    )
}

/// Kinds only a player of the attempt sends.
pub(crate) fn player_only(body: &AttemptBody) -> bool {
    is_play(body)
        || matches!(
            body,
            AttemptBody::Prepared
                | AttemptBody::StartFailed { .. }
                | AttemptBody::StartReady { .. }
                | AttemptBody::Started { .. }
        )
}
