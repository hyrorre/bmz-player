use std::collections::VecDeque;
use std::ffi::OsString;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bmz_arena::{Action, AllowedActions, ArenaCommand, ArenaEvent, ArenaSnapshot};
use bmz_arena_client::RoomTarget;
use bmz_arena_client::{
    ArenaStatus, ClientEvent, CommandError, EndReason, EntryError, LinkStatus, RelayUrlError,
};
use bmz_arena_proto::{
    AbortReason, AttemptId, CloseReason, ErrorCode, MembershipId, Phase, RoomId, RoomRules,
    RoomSettings, RoomState, Scene, SeatLink, SeatView, SessionId,
};
use bmz_arena_proto::{KeyConversion, PlayExtras, assist};

use super::battle::StartRun;
use super::lines::{ArenaLineInput, arena_lines};
use super::session::{ArenaEffect, ExitPress, PollInput};
use super::state::*;
use crate::app::pending_state::{AppSceneKind, ResultExitAction, ResultRetryMode};
use crate::i18n::{AppLocale, Localizer};

/// A room of the host with `names` in it, seen from seat 1.
pub(in crate::app) fn room_snapshot(names: &[&str]) -> ArenaSnapshot {
    let allowed = Err(ErrorCode::Unsupported);
    ArenaSnapshot {
        room_id: RoomId("ABCD2345".into()),
        revision: 7,
        my_seat: 1,
        my_membership_id: MembershipId(1),
        is_host: true,
        room: RoomState {
            session_id: SessionId::from_u64(1),
            host_seq: 1,
            host: 1,
            settings: RoomSettings::default(),
            rules: RoomRules::default(),
            round: 1,
            picker: 2,
            phase: Phase::Idle,
            attempt: None,
            seats: names
                .iter()
                .zip(1..)
                .map(|(name, seat)| SeatView {
                    extras: Default::default(),
                    play: None,
                    seat,
                    name: name.to_string(),
                    link: SeatLink::Connected,
                    caps_ok: true,
                    scene: Scene::Select,
                    can_start: true,
                    busy: None,
                    have: None,
                    ready: false,
                    start: None,
                    result: None,
                })
                .collect(),
            scores: Vec::new(),
            draws: 0,
            history: Vec::new(),
            last_settled: None,
            notice: None,
        },
        locked: false,
        cancelling: false,
        reconnecting: false,
        leaving: false,
        allowed: AllowedActions {
            propose: allowed,
            ready: allowed,
            unready: allowed,
            cancel: allowed,
            next_round: allowed,
            set_rules: allowed,
            leave: Ok(()),
        },
    }
}

struct Fake {
    commands: Vec<ArenaCommand>,
    events: VecDeque<ClientEvent>,
    snapshot: Option<Arc<ArenaSnapshot>>,
    link: LinkStatus,
    running: bool,
    stalled: Duration,
    /// The seat was given back to the end.
    released: bool,
    /// The task is ending: it takes no command any more.
    closing: bool,
}

/// The network task of the tests. A clone keeps looking at the same one.
#[derive(Clone)]
pub(in crate::app) struct FakePort(Arc<Mutex<Fake>>);

impl Default for FakePort {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Fake {
            commands: Vec::new(),
            events: VecDeque::new(),
            snapshot: Some(Arc::new(room_snapshot(&["me", "friend"]))),
            link: LinkStatus::Connected,
            running: true,
            stalled: Duration::ZERO,
            released: false,
            closing: false,
        })))
    }
}

// Some of these are only used by the tests of the whole application, which are Windows only.
#[cfg_attr(not(windows), allow(dead_code))]
impl FakePort {
    pub fn push(&self, link_generation: u64, event: ArenaEvent) {
        self.0.lock().unwrap().events.push_back(ClientEvent { link_generation, event });
    }

    /// Every command since the last call.
    pub fn all_commands(&self) -> Vec<ArenaCommand> {
        std::mem::take(&mut self.0.lock().unwrap().commands)
    }

    /// The commands since the last call, without the `Status` ones.
    pub fn commands(&self) -> Vec<ArenaCommand> {
        self.all_commands()
            .into_iter()
            .filter(|command| !matches!(command, ArenaCommand::Status(_)))
            .collect()
    }

    pub fn stop(&self) {
        self.0.lock().unwrap().running = false;
    }

    pub fn set_snapshot(&self, snapshot: ArenaSnapshot) {
        self.0.lock().unwrap().snapshot = Some(Arc::new(snapshot));
    }

    pub fn close_commands(&self) {
        self.0.lock().unwrap().closing = true;
    }

    pub fn set_link(&self, link: LinkStatus) {
        self.0.lock().unwrap().link = link;
    }

    pub fn set_stalled(&self, stalled: Duration) {
        self.0.lock().unwrap().stalled = stalled;
    }

    pub fn released(&self) -> bool {
        self.0.lock().unwrap().released
    }
}

impl ArenaPort for FakePort {
    fn command(&self, command: ArenaCommand) -> Result<(), CommandError> {
        let mut fake = self.0.lock().unwrap();
        if fake.closing {
            return Err(CommandError::Stopped);
        }
        fake.commands.push(command);
        Ok(())
    }

    fn try_event(&mut self) -> Option<ClientEvent> {
        self.0.lock().unwrap().events.pop_front()
    }

    fn discard_display_events(&self) {}

    fn snapshot(&self) -> Option<Arc<ArenaSnapshot>> {
        self.0.lock().unwrap().snapshot.clone()
    }

    fn status(&self) -> ArenaStatus {
        ArenaStatus { link: self.0.lock().unwrap().link, room_id: Some(RoomId("ABCD2345".into())) }
    }

    fn is_running(&self) -> bool {
        self.0.lock().unwrap().running
    }

    fn stalled_for(&self) -> Duration {
        self.0.lock().unwrap().stalled
    }

    fn shutdown(self: Box<Self>, _: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            // Takes a few turns of the runtime, like a message to the relay.
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            self.0.lock().unwrap().released = true;
        })
    }
}

/// An entry that is in `phase` with the first generation.
fn state_in(phase: ArenaPhase) -> (ArenaState, FakePort) {
    let port = FakePort::default();
    let mut session = ArenaRuntime::new(Box::new(port.clone()), 1);
    session.phase = phase;
    session.snapshot = port.snapshot();
    let mut state = ArenaState::new(None);
    state.session = Some(session);
    (state, port)
}

#[derive(Default)]
struct Press {
    escape_held: bool,
    requested: bool,
    started_at: Option<Instant>,
}

impl Press {
    fn exit(&mut self) -> ExitPress<'_> {
        ExitPress {
            escape_held: self.escape_held,
            requested: &mut self.requested,
            started_at: &mut self.started_at,
        }
    }
}

fn poll_at(
    state: &mut ArenaState,
    press: &mut Press,
    now: Instant,
    can_enter: bool,
    scene: AppSceneKind,
) -> Vec<ArenaEffect> {
    let input =
        PollInput { now, can_enter, status: player_status(scene, false, Default::default()) };
    state.poll(input, press.exit())
}

fn poll(state: &mut ArenaState, press: &mut Press) -> Vec<ArenaEffect> {
    poll_at(state, press, Instant::now(), true, AppSceneKind::Select)
}

#[test]
fn an_entry_is_confirmed_only_on_the_song_select() {
    let (mut state, _) = state_in(ArenaPhase::Entering);
    assert_eq!(poll(&mut state, &mut Press::default()), [ArenaEffect::Joined]);
    assert_eq!(state.session.as_ref().unwrap().phase, ArenaPhase::Joined);

    let (mut state, _) = state_in(ArenaPhase::Entering);
    let effects =
        poll_at(&mut state, &mut Press::default(), Instant::now(), false, AppSceneKind::Play);
    assert_eq!(effects, [ArenaEffect::Toast("arena-end-not-in-select")]);
    assert!(state.session.is_none());
}

#[test]
fn a_refused_entry_ends_with_its_reason() {
    let (mut state, port) = state_in(ArenaPhase::Entering);
    port.set_link(LinkStatus::Ended(EndReason::Entry(EntryError::Refused(CloseReason::NotFound))));
    port.0.lock().unwrap().snapshot = None;
    // As the real task, which ends after it said so.
    port.stop();
    assert_eq!(
        poll(&mut state, &mut Press::default()),
        [ArenaEffect::Toast("arena-end-not-found")]
    );
    assert!(state.session.is_none());
    assert_eq!(state.notice, Some("arena-end-not-found"));
}

#[test]
fn the_events_of_a_battle_are_handed_on_in_order_and_the_opponents_dropped() {
    let (mut state, port) = state_in(ArenaPhase::Joined);
    let attempt_id = Default::default();
    let events = [
        ArenaEvent::QueryChart { attempt_id, chart: Default::default() },
        ArenaEvent::ReleaseStart { attempt_id, start_id: 9, lead_ms: 0 },
        ArenaEvent::AbortStart {
            attempt_id,
            reason: AbortReason { code: ErrorCode::Busy, seat: None, stage: None },
        },
    ];
    for event in &events {
        port.push(1, event.clone());
        port.push(1, ArenaEvent::StateChanged);
    }
    // Of an earlier entry.
    port.push(0, events[0].clone());
    let effects = poll(&mut state, &mut Press::default());
    let expected = events.map(|event| ArenaEffect::Event(Box::new(event)));
    assert_eq!(effects, expected);
    assert!(port.commands().is_empty(), "the application answers");
}

#[test]
fn a_room_that_goes_says_whether_a_start_was_under_way() {
    for starting in [false, true] {
        let (mut state, port) = state_in(ArenaPhase::Joined);
        if starting {
            state.session.as_mut().unwrap().battle.start = Some(StartRun::new(AttemptId(1), 1, 1));
        }
        port.push(1, ArenaEvent::Closed { reason: CloseReason::HostLeft });
        let effects = poll(&mut state, &mut Press::default());
        assert_eq!(effects.contains(&ArenaEffect::StartLost), starting, "{effects:?}");
    }
    // A task that no longer takes commands ends the room the same way.
    let (mut state, port) = state_in(ArenaPhase::Joined);
    state.session.as_mut().unwrap().battle.start = Some(StartRun::new(AttemptId(1), 1, 1));
    port.stop();
    let effects = poll(&mut state, &mut Press::default());
    assert!(effects.contains(&ArenaEffect::StartLost), "{effects:?}");
}

#[test]
fn the_status_is_sent_when_joined_and_when_it_changes() {
    let (mut state, port) = state_in(ArenaPhase::Entering);
    let press = &mut Press::default();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let sent = |scene| vec![ArenaCommand::Status(player_status(scene, false, Default::default()))];
    // Confirmed in this frame, and told in the same one.
    poll_at(&mut state, press, at(0), true, AppSceneKind::Select);
    assert_eq!(port.all_commands(), sent(AppSceneKind::Select));
    poll_at(&mut state, press, at(1000), true, AppSceneKind::Select);
    assert!(port.all_commands().is_empty());
    poll_at(&mut state, press, at(1016), true, AppSceneKind::Play);
    assert_eq!(port.all_commands(), sent(AppSceneKind::Play));
    poll_at(&mut state, press, at(1032), true, AppSceneKind::Result);
    assert!(port.all_commands().is_empty(), "too soon");
    poll_at(&mut state, press, at(1300), true, AppSceneKind::Result);
    assert_eq!(port.all_commands(), sent(AppSceneKind::Result));
}

#[test]
fn a_task_is_stopped_only_after_it_stayed_still_while_the_app_ran() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let port = FakePort::default();
    let mut session = ArenaRuntime::new(Box::new(port.clone()), 1);
    assert!(!session.stopped(at(0)));
    // The computer slept: the task looks old at the first frame after it.
    port.set_stalled(Duration::from_secs(600));
    let woke = 600_000;
    assert!(!session.stopped(at(woke)));
    assert!(!session.stopped(at(woke + 16)));
    // It moves again: nothing happens however long the app runs.
    port.set_stalled(Duration::from_millis(500));
    for ms in (woke..woke + 10_000).step_by(1000) {
        assert!(!session.stopped(at(ms + 1000)));
    }
    // It stops for good: taken as stopped after five seconds of frames, not before.
    let still = woke + 11_000;
    let mut session = ArenaRuntime::new(Box::new(port.clone()), 1);
    port.set_stalled(Duration::from_secs(600));
    for ms in (0..5000).step_by(1000) {
        assert!(!session.stopped(at(still + ms)), "{ms}");
    }
    assert!(session.stopped(at(still + 5000)));
    // A task that ended is stopped at once.
    let mut session = ArenaRuntime::new(Box::new(port.clone()), 1);
    port.set_stalled(Duration::ZERO);
    port.stop();
    assert!(session.stopped(at(0)));
}

#[test]
fn a_press_that_began_in_a_room_does_not_close_the_app_after_it() {
    // A long press that is running, or a request already made (`exit_hold_ms` 0, also when
    // the key is up again), for a room that closes and for an entry that fails.
    for (phase, escape_held, requested) in [
        (ArenaPhase::Joined, true, false),
        (ArenaPhase::Joined, true, true),
        (ArenaPhase::Joined, false, true),
        (ArenaPhase::Entering, true, false),
    ] {
        let (mut state, port) = state_in(phase);
        if phase == ArenaPhase::Joined {
            port.push(1, ArenaEvent::Closed { reason: CloseReason::HostLeft });
        } else {
            port.set_link(LinkStatus::Ended(EndReason::Entry(EntryError::Unreachable)));
        }
        let mut press =
            Press { escape_held, requested, started_at: escape_held.then(Instant::now) };
        poll(&mut state, &mut press);
        assert!(state.session.is_none());
        assert!(!press.requested && press.started_at.is_none(), "{phase:?} {escape_held}");
        if escape_held {
            // Held on: still swallowed.
            press.requested = true;
            assert!(state.swallows_exit(press.exit()));
            assert!(!press.requested);
        }
        // Released: the next press closes the app as usual.
        press.escape_held = false;
        assert!(!state.swallows_exit(press.exit()));
        press = Press { escape_held: true, requested: true, started_at: Some(Instant::now()) };
        assert!(!state.swallows_exit(press.exit()));
        assert!(press.requested);
    }
    // Without a press nothing is guarded.
    let (mut state, port) = state_in(ArenaPhase::Joined);
    port.push(1, ArenaEvent::Closed { reason: CloseReason::HostLeft });
    poll(&mut state, &mut Press::default());
    assert!(!state.escape_guard);
}

#[test]
fn a_stale_leave_is_asked_once_more() {
    let (mut state, port) = state_in(ArenaPhase::Joined);
    let press = &mut Press::default();
    assert!(state.request_leave(press.exit()).is_empty());
    assert!(matches!(
        port.commands().as_slice(),
        [ArenaCommand::Action { request_id: 1, expected_revision: 7, action: Action::Leave }]
    ));
    assert_eq!(state.request_leave(press.exit()), [ArenaEffect::Toast("arena-leaving")]);
    let stale = |request_id| ArenaEvent::ActionResult {
        request_id,
        revision: 7,
        ok: false,
        error: Some(ErrorCode::StaleState),
    };
    port.push(1, stale(1));
    poll(&mut state, press);
    assert_eq!(port.commands().len(), 1);
    port.push(1, stale(2));
    assert_eq!(poll(&mut state, press), [ArenaEffect::Toast("arena-leave-refused")]);
    assert!(port.commands().is_empty());
    // An event of an earlier entry is not of this room.
    port.push(0, ArenaEvent::Closed { reason: CloseReason::HostLeft });
    poll(&mut state, press);
    assert!(state.session.is_some());
}

/// Every way a room can be gone, then the end of the application right after it.
#[tokio::test]
async fn the_end_of_the_app_waits_for_the_seats_to_be_given_back() {
    let limit = Duration::from_secs(1);
    // Still in the room.
    let (mut state, port) = state_in(ArenaPhase::Joined);
    state.shutdown(limit).await;
    assert!(port.released());
    // The entry was cancelled.
    let (mut state, port) = state_in(ArenaPhase::Entering);
    state.request_leave(Press::default().exit());
    assert!(state.session.is_none());
    assert!(!port.released(), "not waited for here");
    state.shutdown(limit).await;
    assert!(port.released());
    // The room closed (also the answer to leaving it).
    let (mut state, port) = state_in(ArenaPhase::Joined);
    port.push(1, ArenaEvent::Closed { reason: CloseReason::Left });
    poll(&mut state, &mut Press::default());
    assert!(state.session.is_none());
    state.shutdown(limit).await;
    assert!(port.released());
}

#[test]
fn a_room_id_typed_by_hand_is_sent_in_capitals() {
    assert_eq!(room_id_from_input(" abcd2345 "), Some(RoomId("ABCD2345".into())));
    assert_eq!(room_id_from_input("ABCD2345"), Some(RoomId("ABCD2345".into())));
    assert_eq!(room_id_from_input("  "), None);
}

#[test]
fn the_arena_is_hidden_without_the_variable() {
    assert!(ArenaRelay::from_env(None).is_none());
    assert!(ArenaRelay::from_env(Some(OsString::from("  "))).is_none());
    let relay = ArenaRelay::from_env(Some(OsString::from("http://127.0.0.1:8787"))).unwrap();
    assert!(relay.url.is_ok());
    let relay = ArenaRelay::from_env(Some(OsString::from("http://example.com"))).unwrap();
    assert_eq!(relay.url.unwrap_err(), RelayUrlError::NotLoopback);
}

#[test]
fn status_is_sent_on_changes_only_and_not_too_often() {
    let select = player_status(AppSceneKind::Select, false, Default::default());
    let busy = player_status(AppSceneKind::Select, true, Default::default());
    let play = player_status(AppSceneKind::Play, true, Default::default());
    assert!(select.can_start && select.reason.is_none());
    assert_eq!(busy.reason, Some(ErrorCode::Busy));
    assert_eq!(play.reason, Some(ErrorCode::NotInSelect));
    let start = Instant::now();
    assert!(status_due(None, select, start));
    let sent = (select, start);
    assert!(!status_due(Some(&sent), select, start + Duration::from_secs(60)));
    assert!(!status_due(Some(&sent), busy, start + Duration::from_millis(100)));
    assert!(status_due(Some(&sent), busy, start + Duration::from_millis(250)));
}

#[test]
fn the_escape_that_left_counts_until_released() {
    let mut guard = true;
    assert!(escape_guard_holds(&mut guard, true));
    assert!(escape_guard_holds(&mut guard, true));
    assert!(!escape_guard_holds(&mut guard, false));
    assert!(!escape_guard_holds(&mut guard, true), "a new press is not guarded");
}

#[test]
fn a_result_in_a_room_is_only_left() {
    let mode = ResultRetryMode::SameArrange;
    for action in [
        ResultExitAction::Retry(mode),
        ResultExitAction::HeldLanes,
        ResultExitAction::HeldCourseLanes,
        ResultExitAction::RetryCourseSameArrange,
        ResultExitAction::Leave,
    ] {
        assert_eq!(without_retry(action), ResultExitAction::Leave);
    }
    for action in [ResultExitAction::AdvanceCourse, ResultExitAction::FinishCourse] {
        assert_eq!(without_retry(action.clone()), action);
    }
}

#[test]
fn leaving_waits_while_the_room_cannot_take_it() {
    let mut snapshot = room_snapshot(&["host"]);
    assert_eq!(leave_block(Some(&snapshot), false), None);
    assert_eq!(leave_block(Some(&snapshot), true), Some("arena-leaving"));
    assert_eq!(leave_block(None, false), Some("arena-leave-refused"));
    snapshot.allowed.leave = Err(ErrorCode::Busy);
    assert_eq!(leave_block(Some(&snapshot), false), Some("arena-leave-refused"));
}

/// A lost connection alone does not keep the player in the room.
#[test]
fn leaving_is_asked_once_while_reconnecting_and_only_when_the_room_allows_it() {
    for allowed in [true, false] {
        let (mut state, port) = state_in(ArenaPhase::Joined);
        let mut snapshot = room_snapshot(&["host", "me"]);
        snapshot.reconnecting = true;
        if !allowed {
            snapshot.allowed.leave = Err(ErrorCode::Decided);
        }
        port.set_snapshot(snapshot);
        port.set_link(LinkStatus::Reconnecting);
        let press = &mut Press::default();
        poll(&mut state, press);
        port.all_commands();
        assert!(state.session.as_ref().unwrap().is_reconnecting());
        let first = state.request_leave(press.exit());
        let second = state.request_leave(press.exit());
        if !allowed {
            let refused = [ArenaEffect::Toast("arena-leave-refused")];
            assert_eq!(first, refused);
            assert_eq!(second, refused);
            assert!(port.commands().is_empty());
            continue;
        }
        assert!(first.is_empty(), "{first:?}");
        assert_eq!(second, [ArenaEffect::Toast("arena-leaving")]);
        assert!(matches!(
            port.commands().as_slice(),
            [ArenaCommand::Action { action: Action::Leave, .. }]
        ));
        // The task answers at once and goes on to give the seat back.
        port.push(1, ArenaEvent::Closed { reason: CloseReason::Left });
        poll(&mut state, press);
        assert!(state.session.is_none());
        assert_eq!(state.notice, Some("arena-end-left"));
    }
}

#[test]
fn reconnecting_is_counted_from_the_first_frame_that_saw_it() {
    let now = Instant::now();
    let mut runtime = ArenaRuntime::new(Box::new(FakePort::default()), 1);
    runtime.observe_link(LinkStatus::Reconnecting, now);
    runtime.observe_link(LinkStatus::Reconnecting, now + Duration::from_secs(5));
    assert_eq!(runtime.reconnect_seconds_left(now + Duration::from_secs(5)), Some(30));
    runtime.observe_link(LinkStatus::Connected, now + Duration::from_secs(6));
    assert!(!runtime.is_reconnecting());
}

#[test]
fn the_lines_show_the_room_and_stay_short_outside_the_select() {
    let text = Localizer::new(AppLocale::En);
    let lines = |snapshot: Option<&ArenaSnapshot>, scene, leave_progress| {
        arena_lines(
            text,
            &ArenaLineInput {
                battle: None,
                snapshot,
                scene,
                reconnecting: false,
                leaving: false,
                leave_progress,
                own_freq: 0,
            },
        )
    };
    assert!(lines(None, Scene::Select, None).is_empty());
    assert_eq!(lines(None, Scene::Select, Some(0.5)).len(), 1);
    let snapshot = room_snapshot(&["me", "friend"]);
    let select = lines(Some(&snapshot), Scene::Select, None);
    assert_eq!(select.len(), 3, "{select:?}");
    assert!(select[0].contains("ABCD2345"), "{select:?}");
    let me = text.text("arena-seat-you");
    let members = format!("Players {me} / friend");
    assert!(select[1].starts_with("Picker friend"), "{select:?}");
    assert!(select[1].replace(['\u{2068}', '\u{2069}'], "").ends_with(&members), "{select:?}");
    assert!(select[2].replace(['\u{2068}', '\u{2069}'], "").contains("friend"), "{select:?}");
    let play = lines(Some(&snapshot), Scene::Play, None);
    assert_eq!(play.len(), 1, "{play:?}");
    assert!(!play[0].contains("ABCD2345"), "the room ID is not shown over a play: {play:?}");
    let alone = lines(Some(&room_snapshot(&["me"])), Scene::Select, None);
    assert_eq!(alone.last(), Some(&text.text("arena-line-waiting-peer")));
    let plain = |line: &str| line.replace(['\u{2068}', '\u{2069}'], "");
    assert!(plain(&select[0]).contains("2/2 players"), "{select:?}");
    // A room joined by ID can have more seats than one made here.
    let mut joined = room_snapshot(&["host", "me", "third"]);
    joined.is_host = false;
    joined.my_seat = 2;
    let joined = lines(Some(&joined), Scene::Select, None);
    assert!(plain(&joined[0]).contains("Players: 3"), "{joined:?}");
    assert!(!joined[0].contains('/'), "{joined:?}");
}

/// `Stopped` says that the task is ending: its `Closed` is what says why.
#[test]
fn a_task_that_is_ending_is_left_for_the_reason_it_gives() {
    let (mut state, port) = state_in(ArenaPhase::Joined);
    let press = &mut Press::default();
    let now = Instant::now();
    port.close_commands();
    // The status of this frame is not taken.
    assert!(poll_at(&mut state, press, now, true, AppSceneKind::Select).is_empty());
    assert!(state.session.is_some());
    port.push(1, ArenaEvent::Closed { reason: CloseReason::HostLeft });
    poll_at(&mut state, press, now, true, AppSceneKind::Select);
    assert!(state.session.is_none());
    assert_eq!(state.notice, Some("arena-end-host-left"));
}

#[test]
fn the_name_is_cut_as_the_relay_cuts_it_before_it_is_sent() {
    let sent = |display_name: &str| {
        let relay = bmz_arena_client::RelayUrl::parse("http://127.0.0.1:1").unwrap();
        let room = RoomTarget::Join { room: RoomId("ABCD2345".into()) };
        arena_options(relay, room, display_name, RoomSettings::default()).name
    };
    // 32 Unicode scalar values, whatever their length in bytes or UTF-16 units.
    for c in ['a', 'あ', '𠮷'] {
        assert_eq!(sent(&c.to_string().repeat(5000)), c.to_string().repeat(32), "{c}");
    }
    // The relay trims before it cuts.
    let name = format!("  {}𠮷y  ", "x".repeat(31));
    assert_eq!(sent(&name), format!("{}𠮷", "x".repeat(31)));
    assert_eq!(sent("  me  "), "me");
    assert_eq!(sent("   "), "Player");
}

#[test]
fn freq_does_not_go_below_zero_in_a_room() {
    for (before, requested, after) in [(0, -1, 0), (2, -5, 0), (-3, -4, -3), (-3, -2, -2)] {
        assert_eq!(arena_freq_after(before, requested), after, "{before} -> {requested}");
    }
    assert_eq!(arena_freq_after(0, 12), 12);
    assert_eq!(arena_freq_after(5, 4), 4);
}

#[test]
fn the_lines_tell_the_settings_that_are_not_the_default() {
    let text = Localizer::new(AppLocale::En);
    let lines = |snapshot: &ArenaSnapshot, scene, own_freq| {
        let input = ArenaLineInput {
            snapshot: Some(snapshot),
            scene,
            battle: None,
            reconnecting: false,
            leaving: false,
            leave_progress: None,
            own_freq,
        };
        arena_lines(text, &input)
            .into_iter()
            .map(|line| line.replace(['\u{2068}', '\u{2069}'], ""))
            .collect::<Vec<_>>()
    };
    let mut snapshot = room_snapshot(&["me", "friend"]);
    let plain = lines(&snapshot, Scene::Select, 0);
    assert_eq!(plain.len(), 3, "{plain:?}");

    snapshot.room.seats[1].extras = PlayExtras {
        freq: 3,
        assists: assist::EXPAND_JUDGE | assist::BPM_GUIDE | assist::EXTRA_NOTE,
        key_mode_conversion: KeyConversion::SevenToNine,
    };
    let one = lines(&snapshot, Scene::Select, 0);
    assert_eq!(one.len(), 4, "{one:?}");
    assert_eq!(one[2], "Options  friend: FREQ +3, 7K TO 9K, EXPAND JUDGE, BPM GUIDE +1");

    snapshot.room.seats[0].extras.freq = -3;
    let both = lines(&snapshot, Scene::Select, -3);
    assert_eq!(both.len(), 5, "{both:?}");
    let you = text.text("arena-seat-you");
    assert!(both[2].starts_with(&format!("Options  {you}: FREQ -3   friend: ")), "{both:?}");
    assert!(both[4].contains("-3"), "{both:?}");
    // Neither line is shown over a play.
    assert_eq!(lines(&snapshot, Scene::Play, -3).len(), 1);
}

/// A changed host can send any name: it must not split the lines or fill the screen.
#[test]
fn the_names_of_the_others_are_made_fit_to_show() {
    let (mut state, port) = state_in(ArenaPhase::Joined);
    let hostile = format!("a\nb\r\u{202e}c\u{2028}d\u{2066}{}", "x".repeat(100_000));
    port.set_snapshot(room_snapshot(&["me", &hostile]));
    let press = &mut Press::default();
    poll_at(&mut state, press, Instant::now(), true, AppSceneKind::Select);
    let session = state.session.as_ref().unwrap();
    let shown = session.snapshot.clone().unwrap();
    let name = &shown.room.seats[1].name;
    assert_eq!(*name, format!("a b  c d {}", "x".repeat(23)));
    assert_eq!(name.chars().count(), 32);
    let text = Localizer::new(AppLocale::En);
    let input = ArenaLineInput {
        snapshot: Some(&shown),
        scene: Scene::Select,
        battle: None,
        reconnecting: false,
        leaving: false,
        leave_progress: None,
        own_freq: 0,
    };
    for line in arena_lines(text, &input) {
        assert!(!line.contains(['\n', '\r', '\u{2028}', '\u{202e}']), "{line:?}");
        assert!(line.chars().count() < 200, "{}", line.chars().count());
    }
    // The same state is not made again.
    poll_at(&mut state, press, Instant::now(), true, AppSceneKind::Select);
    assert!(Arc::ptr_eq(&shown, state.session.as_ref().unwrap().snapshot.as_ref().unwrap()));
}
