//! Entering a room: making it, `Join` and the wait for the answer.

use bmz_arena::clean::clean_name;
use bmz_arena_proto::{CloseReason, FromRelay, PROTOCOL, RoomId, ToRelay, Welcome};
use futures_util::SinkExt;
use serde::Deserialize;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Error, Message};

use crate::connection::{self, Socket};
use crate::endpoint::{RelayUrl, is_room_id};
use crate::handle::{ArenaOptions, EntryError, RoomTarget};
use crate::timing::Timing;

pub(crate) struct Entered {
    pub socket: Socket,
    pub room: RoomId,
    pub welcome: Welcome,
    /// The name of this device as the relay keeps it.
    pub name: String,
}

#[derive(Deserialize)]
struct Created {
    room_id: String,
    host_ticket: String,
}

async fn create(
    relay: &RelayUrl,
    capacity: u8,
    timing: &Timing,
) -> Result<(String, String), EntryError> {
    // The relay is on this computer: a proxy of the system and a redirect would both leave it.
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timing.http)
        .build()
        .map_err(|_| EntryError::Unreachable)?;
    let response = client
        .post(relay.rooms())
        .json(&serde_json::json!({ "capacity": capacity }))
        .send()
        .await
        .map_err(|_| EntryError::Unreachable)?;
    if !response.status().is_success() {
        tracing::warn!(status = response.status().as_u16(), "the relay did not make a room");
        return Err(EntryError::BadResponse);
    }
    let created = read_created(response).await?;
    if !is_room_id(&created.room_id) {
        return Err(EntryError::BadResponse);
    }
    Ok((created.room_id, created.host_ticket))
}

/// The answer of `POST /rooms` is a room and a ticket: a longer one is not read to its end.
const MAX_CREATED_BYTES: usize = 16 * 1024;

async fn read_created(mut response: reqwest::Response) -> Result<Created, EntryError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| EntryError::BadResponse)? {
        if body.len() + chunk.len() > MAX_CREATED_BYTES {
            return Err(EntryError::BadResponse);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| EntryError::BadResponse)
}

/// `dropped` tells whether the handle is gone, and `failed` is told of an entry that failed as
/// soon as that is known. `None` when nothing was entered or the seat was given back.
pub(crate) async fn enter(
    options: &ArenaOptions,
    timing: &Timing,
    dropped: impl Fn() -> bool,
    failed: impl Fn(EntryError),
) -> Option<Entered> {
    let fail = |error| {
        failed(error);
        None
    };
    let (room, ticket) = match &options.room {
        RoomTarget::Create { capacity } => match create(&options.relay, *capacity, timing).await {
            Ok((room, ticket)) => (room, Some(ticket)),
            Err(error) => return fail(error),
        },
        RoomTarget::Join { room } => {
            let room = room.0.trim();
            if !is_room_id(room) {
                return fail(EntryError::Refused(CloseReason::NotFound));
            }
            (room.to_string(), None)
        }
    };
    if dropped() {
        return None;
    }
    let mut socket = match connection::open(&options.relay.socket(&room), timing.connect).await {
        Ok(socket) => socket,
        Err(error) => {
            return fail(match error.as_deref() {
                Some(Error::Http(response)) if response.status().as_u16() == 404 => {
                    EntryError::Refused(CloseReason::NotFound)
                }
                Some(Error::Http(_)) => EntryError::BadResponse,
                _ => EntryError::Unreachable,
            });
        }
    };
    // Before `Join` there is no seat to give back.
    if dropped() {
        return None;
    }
    let room = RoomId(room);
    let join = ToRelay::Join {
        room: room.clone(),
        name: options.name.clone(),
        protocol: PROTOCOL,
        ticket,
    };
    let Some(join) = connection::encode(&join) else { return fail(EntryError::BadResponse) };
    match timeout(timing.connect, socket.send(Message::Text(join))).await {
        Ok(Ok(())) => {}
        _ => return fail(EntryError::Unreachable),
    }
    let mut late = false;
    let reply = {
        let reply = connection::answer(&mut socket);
        tokio::pin!(reply);
        match timeout(timing.join_wait, &mut reply).await {
            Ok(reply) => reply,
            Err(_) => {
                late = true;
                failed(EntryError::NoResponse);
                timeout(timing.late_welcome, &mut reply).await.ok().flatten()
            }
        }
    };
    match reply {
        Some(FromRelay::Welcome(welcome)) => {
            if late || dropped() {
                connection::leave(socket, timing.leave_flush).await;
                return None;
            }
            let mut name = clean_name(&options.name);
            if name.is_empty() {
                name = format!("player{}", welcome.seat);
            }
            Some(Entered { socket, room, welcome, name })
        }
        _ if late => None,
        Some(FromRelay::Closed { reason }) => fail(EntryError::Refused(reason)),
        _ => fail(EntryError::BadResponse),
    }
}
