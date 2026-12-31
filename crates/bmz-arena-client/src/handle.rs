//! What the player application holds: [`ArenaHandle`] and the types that pass through it.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bmz_arena::{ArenaCommand, ArenaEvent, ArenaSnapshot, IdSource};
use bmz_arena_proto::{CloseReason, RoomId, RoomRules, RoomSettings, Tick};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use crate::endpoint::RelayUrl;
use crate::task::{self, Channels};
use crate::timing::Timing;

/// Which room to enter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomTarget {
    /// Makes a room of `capacity` seats and enters it as its host.
    Create {
        capacity: u8,
    },
    Join {
        room: RoomId,
    },
}

/// What is needed to enter a room.
#[derive(Debug, Clone)]
pub struct ArenaOptions {
    pub relay: RelayUrl,
    pub room: RoomTarget,
    /// The name shown to the others.
    pub name: String,
    /// The version of the application.
    pub version: String,
    /// Used when this device is the host.
    pub settings: RoomSettings,
    /// Used when this device is the host.
    pub rules: RoomRules,
}

/// An event of the session, marked with the entry it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientEvent {
    pub link_generation: u64,
    pub event: ArenaEvent,
}

/// Why a room could not be entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryError {
    /// The relay could not be reached.
    Unreachable,
    /// The relay refused the entry (`not_found`, `full`, `version_mismatch` ...).
    Refused(CloseReason),
    /// No answer to `Join` in time. A seat that is given later is given back.
    NoResponse,
    /// The relay answered something else than expected (a closed relay, for one).
    BadResponse,
}

/// Why the task ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// The room was not entered. No event is given for this.
    Entry(EntryError),
    /// The session closed; the same reason as `ArenaEvent::Closed`.
    Closed(CloseReason),
    /// The player application did not take the events. The last one is
    /// `ArenaEvent::Closed { reason: RelayError }`.
    EventQueueFull,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkStatus {
    /// Entering the room.
    Connecting,
    Connected,
    /// The connection was lost and the task is resuming the seat.
    Reconnecting,
    Ended(EndReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArenaStatus {
    pub link: LinkStatus,
    /// Known once the room is entered.
    pub room_id: Option<RoomId>,
}

/// Why a command was not taken. Either way the task can no longer be relied on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandError {
    /// The task does not take the commands.
    Full,
    /// The task has ended, or is ending: `Closed`, or the failure of the entry, is the last word
    /// for what is still waiting for an answer.
    Stopped,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Full => "the arena command queue is full",
            Self::Stopped => "the arena task has ended",
        })
    }
}

impl std::error::Error for CommandError {}

/// The time the task last went through its loop, in milliseconds since `since`.
pub(crate) struct Alive {
    since: Instant,
    at_ms: AtomicU64,
}

impl Alive {
    pub(crate) fn now() -> Self {
        Self { since: Instant::now(), at_ms: AtomicU64::new(0) }
    }

    pub(crate) fn beat(&self) {
        let now = u64::try_from(self.since.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.at_ms.store(now, Ordering::Relaxed);
    }

    fn age(&self) -> Duration {
        let at = Duration::from_millis(self.at_ms.load(Ordering::Relaxed));
        self.since.elapsed().saturating_sub(at)
    }
}

/// One entry into one room. Nothing here waits for the network.
///
/// Dropping the handle makes the task give the seat back (`Leave`) and end, also when the answer
/// to the entry has not arrived yet.
pub struct ArenaHandle {
    link_generation: u64,
    commands: mpsc::Sender<ArenaCommand>,
    tick: watch::Sender<Option<Tick>>,
    events: mpsc::Receiver<ClientEvent>,
    display: Arc<Mutex<VecDeque<ClientEvent>>>,
    snapshot: watch::Receiver<Option<Arc<ArenaSnapshot>>>,
    status: watch::Receiver<ArenaStatus>,
    alive: Arc<Alive>,
    task: JoinHandle<()>,
}

impl ArenaHandle {
    /// Starts the task that enters the room. `link_generation` is put on every event.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime.
    pub fn spawn(link_generation: u64, options: ArenaOptions) -> Self {
        let ids: IdSource = Box::new(|| {
            let mut bytes = [0; 8];
            getrandom::getrandom(&mut bytes).expect("the system gives random numbers");
            u64::from_le_bytes(bytes)
        });
        Self::spawn_with_ids(link_generation, options, ids)
    }

    /// [`spawn`](Self::spawn) with the source of the session's numbers, for tests.
    pub fn spawn_with_ids(link_generation: u64, options: ArenaOptions, ids: IdSource) -> Self {
        Self::spawn_timed(link_generation, options, ids, Timing::default())
    }

    pub(crate) fn spawn_timed(
        link_generation: u64,
        options: ArenaOptions,
        ids: IdSource,
        timing: Timing,
    ) -> Self {
        let (command_tx, command_rx) = mpsc::channel(timing.command_queue);
        let (tick_tx, tick_rx) = watch::channel(None);
        // Two places more: for the `Closed` that ends an entry and the answer to the request to
        // leave that follows it, also when the queue is full.
        let (event_tx, event_rx) = mpsc::channel(timing.progress_queue + 2);
        let display = Arc::new(Mutex::new(VecDeque::new()));
        let (snapshot_tx, snapshot_rx) = watch::channel(None);
        let (status_tx, status_rx) =
            watch::channel(ArenaStatus { link: LinkStatus::Connecting, room_id: None });
        let alive = Arc::new(Alive::now());
        let channels = Channels {
            link_generation,
            commands: command_rx,
            tick: tick_rx,
            events: event_tx,
            display: display.clone(),
            snapshot: snapshot_tx,
            status: status_tx,
            alive: alive.clone(),
        };
        let task = tokio::spawn(task::run(channels, options, ids, timing));
        Self {
            link_generation,
            commands: command_tx,
            tick: tick_tx,
            events: event_rx,
            display,
            snapshot: snapshot_rx,
            status: status_rx,
            alive,
            task,
        }
    }

    pub fn link_generation(&self) -> u64 {
        self.link_generation
    }

    /// Queues a command. A `Tick` is not queued: the latest one replaces the one before.
    pub fn command(&self, command: ArenaCommand) -> Result<(), CommandError> {
        if let ArenaCommand::Tick(tick) = command {
            if self.commands.is_closed() {
                return Err(CommandError::Stopped);
            }
            return self.tick.send(Some(tick)).map_err(|_| CommandError::Stopped);
        }
        self.commands.try_send(command).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => CommandError::Full,
            mpsc::error::TrySendError::Closed(_) => CommandError::Stopped,
        })
    }

    /// The next event of the progress of the room, in order. None of them is dropped.
    pub fn try_event(&mut self) -> Option<ClientEvent> {
        self.events.try_recv().ok()
    }

    /// The `Opponent*` events since the last call. The oldest are dropped when too many wait.
    /// Empty also while the task is adding one.
    pub fn take_display_events(&self) -> Vec<ClientEvent> {
        match self.display.try_lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// The latest state to show; `None` until the room is entered. It is at least as new as every
    /// event that has been given. Use `allowed` and `revision` from the same snapshot when
    /// submitting an action.
    pub fn snapshot(&self) -> Option<Arc<ArenaSnapshot>> {
        self.snapshot.borrow().clone()
    }

    /// The task publishes the corresponding [snapshot](Self::snapshot) before it reports
    /// [Connected](LinkStatus::Connected) or [Reconnecting](LinkStatus::Reconnecting).
    /// The two reads are separate, so the snapshot can already reflect the next transition.
    pub fn status(&self) -> ArenaStatus {
        self.status.borrow().clone()
    }

    /// How long ago the task last went through its loop (it does at least once a second).
    pub fn stalled_for(&self) -> Duration {
        self.alive.age()
    }

    /// Whether the task still runs. After it ended, the events that wait can still be taken.
    pub fn is_running(&self) -> bool {
        !self.task.is_finished()
    }

    /// Drops the handle and waits up to `limit` for the seat to be given back. For the end of the
    /// application.
    pub async fn shutdown(self, limit: Duration) {
        let Self { commands, tick, mut task, .. } = self;
        drop((commands, tick));
        if tokio::time::timeout(limit, &mut task).await.is_err() {
            task.abort();
        }
    }
}

impl fmt::Debug for ArenaHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArenaHandle")
            .field("link_generation", &self.link_generation)
            .field("status", &*self.status.borrow())
            .finish_non_exhaustive()
    }
}
