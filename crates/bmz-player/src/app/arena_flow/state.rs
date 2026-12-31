//! What the application keeps while it is in an arena room, and the decisions about it that do
//! not need the window or the screen.

use std::ffi::OsString;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;

use bmz_arena::clean::{NAME_MAX_CHARS, clean_name};
use bmz_arena::{ArenaCommand, ArenaSnapshot, PlayerStatus};
use bmz_arena_client::{
    ArenaHandle, ArenaOptions, ArenaStatus, ClientEvent, CommandError, EntryError, LinkStatus,
    RelayUrl, RelayUrlError, RoomTarget,
};
use bmz_arena_proto::{CloseReason, ErrorCode, PlayExtras, RoomId, RoomRules, RoomSettings, Scene};

use super::battle::Battle;
use crate::app::pending_state::{AppSceneKind, ResultExitAction};

/// The name shown to the others when the profile has none.
const DEFAULT_PLAYER_NAME: &str = "Player";

/// What is needed to enter `room`. The name is cut here as the relay cuts it (32 Unicode
/// scalar values): a very long one makes `Join` larger than the relay reads.
pub(in crate::app) fn arena_options(
    relay: RelayUrl,
    room: RoomTarget,
    display_name: &str,
    settings: RoomSettings,
) -> ArenaOptions {
    let mut name = clean_name(display_name);
    if name.is_empty() {
        name = DEFAULT_PLAYER_NAME.to_string();
    }
    ArenaOptions {
        relay,
        room,
        name,
        version: env!("CARGO_PKG_VERSION").to_string(),
        settings,
        rules: RoomRules::default(),
    }
}

/// A text that came from another device, as it is shown: a line break or a change of the writing
/// direction becomes a space, and a long one is cut.
pub(in crate::app) fn display_text(text: &str, max_chars: usize) -> String {
    text.chars()
        .take(max_chars)
        .map(|c| match c {
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' => ' ',
            '\u{2066}'..='\u{2069}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// The most seats a room has (`bmz-arena`).
const MAX_SEATS: usize = 8;

/// `snapshot` as it is kept for showing. The relay and the host limit what they take, but a
/// changed host can put anything in the state it sends.
fn shown_snapshot(snapshot: &ArenaSnapshot) -> Arc<ArenaSnapshot> {
    let mut shown = snapshot.clone();
    shown.room.seats.truncate(MAX_SEATS);
    for seat in &mut shown.room.seats {
        seat.name = display_text(&seat.name, NAME_MAX_CHARS);
    }
    Arc::new(shown)
}

/// The environment variable that shows the arena page. Development only.
pub(in crate::app) const RELAY_URL_ENV: &str = "BMZ_ARENA_RELAY_URL";

/// The task is taken as stopped when its loop did not run for this long while the application
/// was running.
const STALL_LIMIT: Duration = Duration::from_secs(5);

/// A longer time between two frames means the application was not running (the computer slept,
/// a long load): the task could not run either, so its age is counted anew.
const POLL_GAP: Duration = Duration::from_secs(2);

/// A changed `Status` waits this long after the one before: the host answers every one with a
/// `State`.
const STATUS_INTERVAL: Duration = Duration::from_millis(250);

/// How long the network task tries to take the seat back (`bmz-arena-client`).
const RESUME_LIMIT: Duration = Duration::from_secs(35);

/// The relay the development build was told to use.
#[derive(Debug, Clone)]
pub(in crate::app) struct ArenaRelay {
    /// The address as given, to show and to ask for its health.
    pub text: String,
    pub url: Result<RelayUrl, RelayUrlError>,
}

impl ArenaRelay {
    /// `None` when the variable is not set or empty: the arena stays hidden.
    pub fn from_env(value: Option<OsString>) -> Option<Self> {
        let text = value?.to_string_lossy().trim().to_string();
        if text.is_empty() {
            return None;
        }
        let url = RelayUrl::parse(&text);
        Some(Self { text, url })
    }
}

/// The network task as the application sees it. [`ArenaHandle`], or a fake one in the tests.
pub(in crate::app) trait ArenaPort {
    fn command(&self, command: ArenaCommand) -> Result<(), CommandError>;
    fn try_event(&mut self) -> Option<ClientEvent>;
    /// The opponent's play is not shown yet: its events are taken and dropped.
    fn discard_display_events(&self);
    fn snapshot(&self) -> Option<Arc<ArenaSnapshot>>;
    fn status(&self) -> ArenaStatus;
    /// False once the task ended, also by a panic, which leaves `status` as it was.
    fn is_running(&self) -> bool;
    /// How long ago the task last went through its loop.
    fn stalled_for(&self) -> Duration;
    /// Gives the seat back and waits for the task, at most for `limit`.
    fn shutdown(self: Box<Self>, limit: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>>;
}

impl ArenaPort for ArenaHandle {
    fn command(&self, command: ArenaCommand) -> Result<(), CommandError> {
        ArenaHandle::command(self, command)
    }

    fn try_event(&mut self) -> Option<ClientEvent> {
        ArenaHandle::try_event(self)
    }

    fn discard_display_events(&self) {
        let _ = self.take_display_events();
    }

    fn snapshot(&self) -> Option<Arc<ArenaSnapshot>> {
        ArenaHandle::snapshot(self)
    }

    fn status(&self) -> ArenaStatus {
        ArenaHandle::status(self)
    }

    fn is_running(&self) -> bool {
        ArenaHandle::is_running(self)
    }

    fn stalled_for(&self) -> Duration {
        ArenaHandle::stalled_for(self)
    }

    fn shutdown(self: Box<Self>, limit: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(ArenaHandle::shutdown(*self, limit))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ArenaPhase {
    /// Waiting for the answer to the entry.
    Entering,
    Joined,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct LeaveRequest {
    pub request_id: u64,
    pub retried: bool,
}

/// One entry into one room. While there is one, ordinary play is not started.
pub(in crate::app) struct ArenaRuntime {
    pub port: Box<dyn ArenaPort>,
    pub link_generation: u64,
    pub phase: ArenaPhase,
    /// The latest state, with the texts of the others made fit to show.
    pub snapshot: Option<Arc<ArenaSnapshot>>,
    /// The one of the task that `snapshot` was made from.
    taken_snapshot: Option<Arc<ArenaSnapshot>>,
    pub sent_status: Option<(PlayerStatus, Instant)>,
    pub next_request_id: u64,
    pub leaving: Option<LeaveRequest>,
    pub battle: Battle,
    pub reconnecting_since: Option<Instant>,
    /// Since when the frames follow each other, and the last of them.
    watched_since: Option<Instant>,
    last_poll: Option<Instant>,
}

impl ArenaRuntime {
    pub fn new(port: Box<dyn ArenaPort>, link_generation: u64) -> Self {
        Self {
            port,
            link_generation,
            phase: ArenaPhase::Entering,
            snapshot: None,
            taken_snapshot: None,
            sent_status: None,
            next_request_id: 1,
            leaving: None,
            battle: Battle::default(),
            reconnecting_since: None,
            watched_since: None,
            last_poll: None,
        }
    }

    /// Asked once a frame. Whether the task ended, or did not move for long while the
    /// application was running.
    pub fn stopped(&mut self, now: Instant) -> bool {
        if !self.port.is_running() {
            return true;
        }
        let gap = self.last_poll.is_none_or(|last| now.duration_since(last) > POLL_GAP);
        self.last_poll = Some(now);
        let since = *self.watched_since.get_or_insert(now);
        if gap {
            self.watched_since = Some(now);
            return false;
        }
        now.duration_since(since) >= STALL_LIMIT && self.port.stalled_for() >= STALL_LIMIT
    }

    /// Takes the latest state of the task, when it is another one than the last.
    pub fn take_snapshot(&mut self) {
        let latest = self.port.snapshot();
        let same = match (&latest, &self.taken_snapshot) {
            (Some(latest), Some(taken)) => Arc::ptr_eq(latest, taken),
            (latest, taken) => latest.is_none() && taken.is_none(),
        };
        if !same {
            self.snapshot = latest.as_deref().map(shown_snapshot);
            if let Some(snapshot) = &self.snapshot {
                self.battle.observe_attempt(snapshot);
            }
            self.taken_snapshot = latest;
        }
    }

    pub fn is_reconnecting(&self) -> bool {
        self.reconnecting_since.is_some()
    }

    /// Follows the link and the snapshot to know since when the connection is lost.
    pub fn observe_link(&mut self, link: LinkStatus, now: Instant) {
        let lost = link == LinkStatus::Reconnecting
            || self.snapshot.as_ref().is_some_and(|snapshot| snapshot.reconnecting);
        if !lost {
            self.reconnecting_since = None;
        } else if self.reconnecting_since.is_none() {
            self.reconnecting_since = Some(now);
        }
    }

    pub fn reconnect_seconds_left(&self, now: Instant) -> Option<u64> {
        self.reconnecting_since
            .map(|since| RESUME_LIMIT.saturating_sub(now.duration_since(since)).as_secs())
    }
}

/// The arena part of the application's state.
#[derive(Default)]
pub(in crate::app) struct ArenaState {
    pub relay: Option<ArenaRelay>,
    pub session: Option<ArenaRuntime>,
    pub last_link_generation: u64,
    /// The i18n key of why the last entry or room ended, until the page's notice is closed.
    pub notice: Option<&'static str>,
    /// The Escape that left the room must not also count for closing the application.
    pub escape_guard: bool,
    /// A play was about to start in a room and was refused at the lowest level.
    pub refused_start: bool,
    /// The tasks that are still giving their seat back: the end of the application waits for
    /// them.
    pub closing: Vec<JoinHandle<()>>,
    pub health: super::health::HealthProbe,
    /// The last number given to a play. It does not start over in another room.
    pub last_play_id: u64,
    /// The cursor move to a proposed chart. It outlives the room, to be taken back.
    pub cursor: Option<super::select::ProposalCursor>,
}

impl ArenaState {
    pub fn new(relay: Option<ArenaRelay>) -> Self {
        Self { relay, ..Default::default() }
    }
}

/// The room to join for what was typed. The relay gives IDs in capitals; one typed by hand may
/// not be.
pub(in crate::app) fn room_id_from_input(input: &str) -> Option<RoomId> {
    let id = input.trim().to_ascii_uppercase();
    (!id.is_empty()).then_some(RoomId(id))
}

/// Whether the Escape that left a room is still to be ignored. Released once: over.
pub(in crate::app) fn escape_guard_holds(guard: &mut bool, escape_held: bool) -> bool {
    *guard &= escape_held;
    *guard
}

/// FREQ after a change made in a room: it does not go below 0, and a negative value the player
/// entered with only moves up.
pub(in crate::app) fn arena_freq_after(before: i8, requested: i8) -> i8 {
    requested.max(before.min(0))
}

pub(in crate::app) fn player_status(
    scene: AppSceneKind,
    busy: bool,
    extras: PlayExtras,
) -> PlayerStatus {
    let scene = match scene {
        AppSceneKind::Select => Scene::Select,
        AppSceneKind::Decide => Scene::Decide,
        AppSceneKind::Play => Scene::Play,
        AppSceneKind::Result => Scene::Result,
    };
    let reason = if scene != Scene::Select {
        Some(ErrorCode::NotInSelect)
    } else {
        busy.then_some(ErrorCode::Busy)
    };
    PlayerStatus { scene, can_start: reason.is_none(), reason, extras }
}

/// Whether `current` is to be sent now: it differs from what was sent, and not too soon after.
/// A change that has to wait is asked about again in a later frame.
pub(in crate::app) fn status_due(
    sent: Option<&(PlayerStatus, Instant)>,
    current: PlayerStatus,
    now: Instant,
) -> bool {
    sent.is_none_or(|(sent, at)| *sent != current && now.duration_since(*at) >= STATUS_INTERVAL)
}

/// Why the room cannot be left now, as an i18n key.
pub(in crate::app) fn leave_block(
    snapshot: Option<&ArenaSnapshot>,
    leaving: bool,
) -> Option<&'static str> {
    if leaving || snapshot.is_some_and(|snapshot| snapshot.leaving) {
        Some("arena-leaving")
    } else if snapshot.is_none_or(|snapshot| snapshot.allowed.leave.is_err()) {
        Some("arena-leave-refused")
    } else {
        None
    }
}

/// A result screen in a room only leaves: a single retry would break the round. KEY5 / KEY7
/// held would otherwise turn leaving into a retry.
pub(in crate::app) fn without_retry(action: ResultExitAction) -> ResultExitAction {
    match action {
        ResultExitAction::Retry(_)
        | ResultExitAction::HeldLanes
        | ResultExitAction::HeldCourseLanes
        | ResultExitAction::RetryCourseSameArrange => ResultExitAction::Leave,
        action @ (ResultExitAction::Leave
        | ResultExitAction::AdvanceCourse
        | ResultExitAction::FinishCourse) => action,
    }
}

pub(in crate::app) fn close_reason_key(reason: CloseReason) -> &'static str {
    match reason {
        CloseReason::Left => "arena-end-left",
        CloseReason::HostLeft => "arena-end-host-left",
        CloseReason::HostLost => "arena-end-host-lost",
        CloseReason::Kicked => "arena-end-kicked",
        CloseReason::ResumeRefused => "arena-end-resume-refused",
        CloseReason::Full => "arena-end-full",
        CloseReason::NotFound => "arena-end-not-found",
        CloseReason::VersionMismatch => "arena-end-version-mismatch",
        CloseReason::RelayError => "arena-end-relay-error",
        CloseReason::Unknown => "arena-end-unknown",
    }
}

pub(in crate::app) fn entry_error_key(error: EntryError) -> &'static str {
    match error {
        EntryError::Unreachable => "arena-end-unreachable",
        EntryError::Refused(reason) => close_reason_key(reason),
        EntryError::NoResponse => "arena-end-no-response",
        EntryError::BadResponse => "arena-end-bad-response",
    }
}
