//! The queues between the player application and the task.

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent};
use bmz_arena_proto::{CloseReason, PlayId, Tick, ToRelay};
use tokio::time::sleep;

use super::fake::*;
use crate::handle::{ArenaHandle, CommandError, EndReason, EntryError, LinkStatus};
use crate::timing::Timing;

/// An operation that is refused at once, with an `ActionResult`.
fn stale(request_id: u64) -> ArenaCommand {
    ArenaCommand::Action { request_id, expected_revision: 1000, action: Action::NextRound }
}

#[tokio::test]
async fn a_full_command_queue_does_not_wait() {
    let relay = FakeRelay::new().await;
    let handle = ArenaHandle::spawn_timed(GENERATION, options(&relay.url, join()), ids(), timing());
    // Nothing is taken before the room is entered.
    for _ in 0..256 {
        handle.command(ArenaCommand::Sync).unwrap();
    }
    assert_eq!(handle.command(ArenaCommand::Sync), Err(CommandError::Full));
    // A `Tick` replaces the one before.
    for i in 0..1000 {
        let tick = Tick {
            play_id: PlayId(1),
            time_us: i,
            ex: 0,
            combo: 0,
            max_combo: 0,
            past_notes: 0,
            gauge: 0.0,
            keys: 0,
            gauge_type: None,
        };
        handle.command(ArenaCommand::Tick(tick)).unwrap();
    }
}

#[tokio::test]
async fn events_that_are_not_taken_end_the_entry() {
    let (_relay, mut handle, mut socket) = entered(2, timing()).await;
    let relay_side = async {
        socket.expect_leave().await;
    };
    let commands = async {
        for i in 0..300 {
            // Fails once the task has ended.
            let _ = handle.command(stale(i));
            if i % 50 == 49 {
                sleep(Duration::from_millis(5)).await;
            }
        }
    };
    tokio::join!(relay_side, commands);
    ended(&handle, EndReason::EventQueueFull).await;
    // Every event up to the limit, in order, and then the end.
    for i in 0..256 {
        let event = next_event(&mut handle).await;
        assert!(
            matches!(event, ArenaEvent::ActionResult { request_id, .. } if request_id == i),
            "{i}: {event:?}"
        );
    }
    assert_eq!(
        next_event(&mut handle).await,
        ArenaEvent::Closed { reason: CloseReason::RelayError }
    );
    assert!(handle.try_event().is_none());
}

#[tokio::test]
async fn events_that_are_taken_do_not_end_the_entry() {
    let (_relay, mut handle, _socket) = entered(2, timing()).await;
    for i in 0..600 {
        handle.command(stale(i)).unwrap();
        next_event(&mut handle).await;
    }
    assert!(handle.is_running());
}

#[tokio::test]
async fn an_idle_task_shows_that_it_is_alive() {
    let timing = Timing { beat: Duration::from_millis(50), ..timing() };
    let (_relay, handle, mut socket) = entered(2, timing).await;
    assert!(matches!(socket.receive().await, ToRelay::Send { .. }));
    sleep(Duration::from_secs(2)).await;
    assert!(handle.stalled_for() < Duration::from_millis(1500), "{:?}", handle.stalled_for());
}

/// The events are not taken while the connection is lost: once the queue is full, the entry still
/// resumes to give the seat back.
#[tokio::test]
async fn a_full_event_queue_while_disconnected_still_gives_the_seat_back() {
    let (relay, handle, socket) = entered(2, timing()).await;
    drop(socket);
    link_is(&handle, LinkStatus::Reconnecting).await;
    for i in 0..300 {
        // Fails once the task has ended.
        let _ = handle.command(stale(i));
        if i % 50 == 49 {
            sleep(Duration::from_millis(5)).await;
        }
    }
    link_is(&handle, LinkStatus::Ended(EndReason::EventQueueFull)).await;
    let mut socket = relay.resume(2).await;
    socket.expect_leave().await;
    ended(&handle, EndReason::EventQueueFull).await;
}

fn a_tick() -> ArenaCommand {
    ArenaCommand::Tick(Tick {
        play_id: PlayId(1),
        time_us: 0,
        ex: 0,
        combo: 0,
        max_combo: 0,
        past_notes: 0,
        gauge: 0.0,
        keys: 0,
        gauge_type: None,
    })
}

fn refused_as_stopped(handle: &ArenaHandle, command: ArenaCommand) {
    assert_eq!(handle.command(command), Err(CommandError::Stopped));
}

fn leave_of(handle: &ArenaHandle, request_id: u64) -> ArenaCommand {
    let expected_revision = handle.snapshot().unwrap().revision;
    ArenaCommand::Action { request_id, expected_revision, action: Action::Leave }
}

/// The relay does not answer the `Leave`: the task stays for a while after the end is told.
#[tokio::test]
async fn no_command_is_taken_once_the_close_is_told() {
    let timing = Timing { leave_flush: Duration::from_millis(500), ..timing() };
    let (relay, mut handle, _dead) = entered(2, timing).await;
    handle.command(leave_of(&handle, 1)).unwrap();
    closed(&mut handle, CloseReason::Left).await;
    refused_as_stopped(&handle, leave_of(&handle, 2));
    refused_as_stopped(&handle, a_tick());
    link_is(&handle, LinkStatus::Ended(EndReason::Closed(CloseReason::Left))).await;
    assert!(handle.is_running());
    refused_as_stopped(&handle, leave_of(&handle, 2));
    refused_as_stopped(&handle, a_tick());
    let mut socket = relay.resume(2).await;
    socket.expect_leave().await;
    ended(&handle, EndReason::Closed(CloseReason::Left)).await;
    let answers: Vec<_> = std::iter::from_fn(|| handle.try_event()).map(|e| e.event).collect();
    assert!(
        matches!(answers[..], [ArenaEvent::ActionResult { request_id: 1, ok: true, .. }]),
        "{answers:?}"
    );
}

#[tokio::test]
async fn no_command_is_taken_once_the_entry_failed() {
    let relay = FakeRelay::new().await;
    let timing = Timing { join_wait: Duration::from_millis(100), ..timing() };
    let handle = ArenaHandle::spawn_timed(GENERATION, options(&relay.url, join()), ids(), timing);
    let mut socket = relay.accept().await;
    socket.receive().await;
    link_is(&handle, LinkStatus::Ended(EndReason::Entry(EntryError::NoResponse))).await;
    assert!(handle.is_running());
    refused_as_stopped(&handle, ArenaCommand::Sync);
    refused_as_stopped(&handle, a_tick());
}

#[tokio::test]
async fn no_command_is_taken_once_the_events_overflowed() {
    let (_relay, handle, _dead) = entered(2, timing()).await;
    for i in 0..300 {
        // Fails once the task is ending.
        let _ = handle.command(stale(i));
        if i % 50 == 49 {
            sleep(Duration::from_millis(5)).await;
        }
    }
    link_is(&handle, LinkStatus::Ended(EndReason::EventQueueFull)).await;
    assert!(handle.is_running());
    refused_as_stopped(&handle, ArenaCommand::Sync);
    refused_as_stopped(&handle, a_tick());
}

/// A guard: a task that goes on takes every command.
#[tokio::test]
async fn a_connected_task_takes_commands_and_ticks() {
    let (_relay, handle, _socket) = entered(2, timing()).await;
    assert_eq!(handle.command(ArenaCommand::Sync), Ok(()));
    assert_eq!(handle.command(a_tick()), Ok(()));
}
