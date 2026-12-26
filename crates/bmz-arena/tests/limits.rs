//! Limits and messages around the `Beat`.

mod common;

use std::time::{Duration, Instant};

use bmz_arena::{Input, Session, Timeouts};
use bmz_arena_proto::{Conn, FromRelay, PeerMessage};
use common::*;

fn host_with(timeouts: Timeouts, now: Instant) -> Session {
    let config = config(HOST, HOST, timeouts);
    let mut n = 1u64;
    Session::new(
        config,
        Box::new(move || {
            n += 1;
            n
        }),
        now,
    )
}

/// How many polls at the same instant a caller that follows `next_deadline()` makes before the
/// deadline moves past `now`.
fn polls_at_the_same_instant(session: &mut Session, now: Instant) -> usize {
    for polls in 0..1000 {
        match session.next_deadline() {
            Some(at) if at <= now => {
                session.poll(now);
            }
            _ => return polls,
        }
    }
    1000
}

/// `heartbeat: Duration::ZERO` (a value the caller can pass; huge values were made safe in
/// earlier, zero is clamped by `Timeouts::clamped`).
///
/// Expected: the limit is clamped or refused; a caller that polls at `next_deadline()` makes
/// progress.
/// Without the fix: every poll sets the next `Beat` to `now + 0`, so `next_deadline()` stays at `now`:
/// a caller that polls when the deadline is due spins at 100 % CPU and floods the relay with
/// `Beat`s (one per poll).
#[test]
fn zero_heartbeat_does_not_spin() {
    let now = Instant::now();
    let timeouts = Timeouts { heartbeat: Duration::ZERO, ..Timeouts::default() };
    let mut host = host_with(timeouts, now);
    host.poll(now);
    let polls = polls_at_the_same_instant(&mut host, now);
    assert!(polls < 10, "next_deadline() stayed at now for {polls} polls");
}

/// Every period is clamped to a floor, so a caller that polls at `next_deadline()` always makes
/// progress; `heartbeat` has its own, higher floor.
#[test]
fn periods_have_a_floor() {
    let zero = Duration::ZERO;
    let timeouts = Timeouts {
        action: zero,
        resync: zero,
        have: zero,
        prepare: zero,
        load: zero,
        started: zero,
        abort_confirm: zero,
        member_margin: zero,
        play_resume: zero,
        result_grace: zero,
        ping_interval: zero,
        heartbeat: zero,
        ..Timeouts::default()
    }
    .clamped();
    assert_eq!(timeouts.action, Timeouts::MIN_PERIOD);
    assert_eq!(timeouts.abort_confirm, Timeouts::MIN_PERIOD);
    assert_eq!(timeouts.heartbeat, Timeouts::MIN_HEARTBEAT);
    let mut net = Net::duel_with(NetOptions {
        timeouts: Timeouts { abort_confirm: zero, ..Timeouts::default() },
        ..NetOptions::default()
    });
    net.sim(GUEST).on_prepare = Resp::Silent;
    // `Net::settle` panics with "the network did not settle" when a session never rests.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        net.start_round();
        net.advance_secs(10);
    }));
    assert!(result.is_ok(), "the sessions never rested with abort_confirm = 0");
}

/// A `Beat` with `host_seq: u64::MAX` (a buggy or hostile host message) does not panic and does
/// not stop the member from taking later states.
#[test]
fn holds_beat_with_huge_host_seq_is_harmless() {
    let mut net = Net::duel();
    net.inject(GUEST, HOST, PeerMessage::Beat { host_seq: u64::MAX });
    net.inject(GUEST, HOST, PeerMessage::Beat { host_seq: u64::MAX });
    net.advance_secs(12);
    net.set_scene(HOST, bmz_arena_proto::Scene::Other);
    net.advance_secs(1);
    assert_eq!(net.snapshot(GUEST).room, net.snapshot(HOST).room);
}

/// A `Beat` from a seat that is not the host, and a `Beat` sent to the host, are ignored.
#[test]
fn holds_beats_from_the_wrong_seat_are_ignored() {
    let mut net = Net::duel();
    let room = net.snapshot(HOST).room;
    let beat = PeerMessage::Beat { host_seq: room.host_seq + 5 };
    let before = net.log.len();
    net.input(
        HOST,
        Input::Relay(FromRelay::Msg { from: GUEST, conn: Conn(2), body: beat.clone() }),
    );
    net.input(GUEST, Input::Relay(FromRelay::Msg { from: 3, conn: Conn(3), body: beat }));
    net.settle();
    let sent: Vec<String> = net.log[before..].iter().map(|(_, _, m)| kind_of(m)).collect();
    assert!(sent.is_empty(), "answered: {sent:?}");
}

/// Huge periods do not overflow when a device adds its margin to them.
#[test]
fn huge_periods_do_not_overflow() {
    let timeouts = Timeouts { prepare: Duration::MAX, load: Duration::MAX, ..Timeouts::default() };
    let mut net = Net::duel_with(NetOptions { timeouts, ..NetOptions::default() });
    net.start_round();
    net.advance_secs(60);
    assert_eq!(net.phase(), bmz_arena_proto::Phase::Finished);
}
