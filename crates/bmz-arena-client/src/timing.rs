//! The times and queue limits of the task. Only the tests of this crate use other values than
//! [`Timing::default`].

use std::time::Duration;

use bmz_arena::Timeouts;

const BACKOFF: &[Duration] =
    &[Duration::from_millis(500), Duration::from_secs(1), Duration::from_secs(2)];

#[derive(Debug, Clone)]
pub(crate) struct Timing {
    /// `POST /rooms`.
    pub http: Duration,
    /// Opening a WebSocket.
    pub connect: Duration,
    /// The answer to `Join` and `Resume`.
    pub join_wait: Duration,
    /// How much longer than `join_wait` a late `Welcome` is waited for, to give the seat back.
    pub late_welcome: Duration,
    /// Interval of the text `ping` the relay's runtime answers.
    pub ping: Duration,
    /// A connection on which no byte arrived for this long, and whose socket took no byte of a
    /// large frame, is taken as lost.
    pub idle: Duration,
    /// Longest time one message may take to arrive, so that bytes trickling in do not keep a
    /// connection that delivers nothing.
    ///
    /// The relay's largest frame is 1 MiB. 22 seconds are what it takes at 48 KiB/s, about half
    /// of the slowest upload the relay itself allows for a `PlayStart` (about 100 kB/s, by its 8
    /// seconds without a frame), and less than the 30 seconds it keeps a seat.
    pub frame_receive: Duration,
    /// A task that runs this much later than it planned to was stopped (a suspended computer, a
    /// debugger): the `pong`s it missed say nothing about the connection.
    pub stall: Duration,
    /// Waits before the attempts to resume; the last one repeats.
    pub backoff: &'static [Duration],
    /// How long after the loss of the connection resuming is given up.
    pub give_up: Duration,
    /// Writing out what is left, `Leave` included, before the socket is closed.
    pub leave_flush: Duration,
    /// Shortest time between two `Tick`s (at most 30 a second).
    pub tick_interval: Duration,
    /// How often an idle task shows that it is alive.
    pub beat: Duration,
    pub command_queue: usize,
    pub progress_queue: usize,
    pub display_queue: usize,
    pub write_frames: usize,
    pub write_bytes: usize,
    pub session: Timeouts,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            http: Duration::from_secs(5),
            connect: Duration::from_secs(5),
            join_wait: Duration::from_secs(10),
            late_welcome: Duration::from_secs(30),
            ping: Duration::from_secs(2),
            idle: Duration::from_secs(4),
            frame_receive: Duration::from_secs(22),
            stall: Duration::from_millis(500),
            backoff: BACKOFF,
            give_up: Duration::from_secs(35),
            leave_flush: Duration::from_secs(2),
            tick_interval: Duration::from_millis(34),
            beat: Duration::from_secs(1),
            command_queue: 256,
            progress_queue: 256,
            display_queue: 4096,
            write_frames: 512,
            write_bytes: 4 * 1024 * 1024,
            session: Timeouts::default(),
        }
    }
}
