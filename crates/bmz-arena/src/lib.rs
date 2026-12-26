//! The arena session: a state machine with no I/O.
//!
//! A [`Session`] is fed the inputs of one device (commands from the local player application,
//! messages of other devices, connection changes) together with the current time, and returns
//! the outputs to perform (events for the player application, messages for other devices).
//! Time and random numbers come from the caller, so every behaviour can be reproduced in a
//! test without sleeping.
//!
//! The host's session decides everything about the room; a member's session mirrors the host's
//! decided state. Both run the same start procedure with their own player application.

#![forbid(unsafe_code)]

mod api;
pub mod clean;
mod session;

pub use api::*;
pub use session::Session;
pub use session::release::{Pings, ReleasePlan, next_after, release_plan};
