//! The network task of an arena: it connects to the relay, owns the [`bmz_arena::Session`], keeps
//! its deadlines, reconnects and passes what happened to the player application through queues.
//!
//! [`ArenaHandle`] is one entry into one room. None of its methods waits for the network, so the
//! window thread can call them every frame. Dropping the handle gives the seat back.
//!
//! Only a relay on this computer is accepted ([`RelayUrl`]): the relay checks no entry tickets yet.

#![forbid(unsafe_code)]

mod connection;
mod endpoint;
mod entry;
mod handle;
mod meter;
mod task;
mod timing;

#[cfg(test)]
mod tests;

pub use endpoint::{RelayUrl, RelayUrlError};
pub use handle::{
    ArenaHandle, ArenaOptions, ArenaStatus, ClientEvent, CommandError, EndReason, EntryError,
    LinkStatus, RoomTarget,
};
