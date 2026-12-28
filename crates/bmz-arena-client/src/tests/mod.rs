//! The task against a fake relay on a loopback port.
//!
//! The times of the task are long unless a test shortens the one it is about, waits end on what
//! happens (with a generous limit), and elapsed times are mostly checked from below only.
//!
//! Some tests do depend on the machine keeping up. Those of a lost or kept connection shorten
//! the times to seconds, and a machine that stalls for about as long can fail them. The test of
//! `localhost` allows 1.5 seconds for a connection.

mod entry;
pub(crate) mod fake;
mod link;
mod play;
mod queues;
mod review;
mod slow;
