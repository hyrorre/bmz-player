//! The queues between the player application and the task.

use std::time::Duration;

use bmz_arena::{Action, ArenaCommand, ArenaEvent};
use bmz_arena_proto::{CloseReason, PlayId, Tick, ToRelay};
use tokio::time::sleep;

use super::fake::*;
use crate::handle::{ArenaHandle, CommandError, EndReason, LinkStatus};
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
