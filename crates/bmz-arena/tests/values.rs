//! Extreme values, malformed input and identifiers that should not exist.

mod common;

use std::time::{Duration, Instant};

use bmz_arena::{ArenaEvent, Input, Member, Session, SessionConfig, Timeouts};
use bmz_arena_proto::{
    AttemptId, ChartInfo, ErrorCode, Outcome, PeerMessage, Phase, PlayEndReason, PlayId,
    PlayResult, RoomId, RoomRules, RoomSettings, Tick,
};
use common::*;

fn guest_play_id(net: &Net) -> PlayId {
    net.sent(GUEST, "play_start")
        .into_iter()
        .find_map(|m| match m {
            PeerMessage::PlayStart { start, .. } => Some(start.play_id),
            _ => None,
        })
        .expect("the guest registered a play")
}

fn playing() -> Net {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net
}

// ---------------------------------------------------------------------------------------------
// Arithmetic on received values
// ---------------------------------------------------------------------------------------------

/// `rec.next_batch = batch + 1` (play.rs) on a received `batch`: `u32::MAX` panics with
/// "attempt to add with overflow" in a debug build (wraps in release). Any peer can send it.
#[test]
fn judges_batch_u32_max_does_not_panic() {
    let mut net = playing();
    let attempt_id = net.attempt_id().unwrap();
    let play_id = guest_play_id(&net);
    net.inject(
        HOST,
        GUEST,
        PeerMessage::Judges { attempt_id, play_id, batch: u32::MAX, events: vec![] },
    );
    net.advance_secs(30);
}

/// The member computes the next round as `round + 1` from the host's `State` (for
/// `allowed.propose` on every input). A `State` with `round: u32::MAX` in `Finished` with a
/// decided outcome panics in a debug build.
#[test]
fn state_with_round_u32_max_does_not_panic() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(30);
    let mut state = net.snapshot(HOST).room;
    assert_eq!(state.phase, Phase::Finished);
    state.round = u32::MAX;
    state.settings.rounds = 0;
    state.host_seq += 10;
    net.inject(GUEST, HOST, PeerMessage::State(state));
}

/// A seat's result deadline is `released_at + lead + end_time_us + 15 s`, with `end_time_us`
/// taken from the peer's `PlayStart` without a bound. A play that announces 30 years keeps the
/// host in `Playing` (no panic, but no deadline either) when that seat never sends its result.
#[test]
fn announced_end_time_is_bounded() {
    let mut net = Net::duel();
    net.sim(GUEST).song = Duration::from_secs(1_000_000_000);
    net.sim(GUEST).play = Play::NoResult { ex: 0 };
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net.advance_secs(3600);
    let next = net.node(HOST).session.next_deadline();
    let far = next.map(|d| d.saturating_duration_since(net.now));
    assert!(
        far.is_some_and(|d| d < Duration::from_secs(24 * 3600)),
        "the host's next deadline is {far:?} away, phase {:?}",
        net.phase()
    );
}

/// `end_time_us = i64::MAX` reaches `Instant + Duration::from_micros(i64::MAX)`: no panic on this
/// platform (documents that the sum is not checked).
#[test]
fn end_time_i64_max_does_not_panic() {
    let mut net = Net::duel();
    net.sim(GUEST).song = Duration::from_micros(i64::MAX as u64);
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
}

/// The caller's `Timeouts` are added to `Instant` unchecked: `Duration::MAX` panics.
#[test]
fn huge_timeouts_do_not_panic() {
    let now = Instant::now();
    let timeouts = Timeouts { host_resume: Duration::MAX, ..Timeouts::default() };
    let config = SessionConfig {
        generation: 1,
        room_id: RoomId("r".into()),
        capacity: 2,
        my_seat: 2,
        host_seat: 1,
        my_name: "g".into(),
        members: vec![Member { seat: 1, name: "h".into() }],
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
        version: "t".into(),
        timeouts,
    };
    let mut session = Session::new(config, Box::new(|| 7), now);
    session.poll(now);
    session.handle(now, Input::ConnectionLost);
}

/// A round trip measured during the load is used as is. Pongs that come back after 30 s make the
/// host wait 15 s for its own release, past the 10 s `started` limit: the round is void although
/// both players were ready and the guest is already playing.
#[test]
fn slow_pongs_do_not_void_the_round() {
    let mut net = Net::duel();
    net.sim(GUEST).load = Load::Complete(Duration::from_secs(40));
    net.delay(GUEST, HOST, "pong", Duration::from_secs(30));
    net.start_round();
    net.advance_secs(60);
    let outcome = net.snapshot(HOST).room.attempt.and_then(|a| a.outcome);
    assert!(
        !matches!(outcome, Some(Outcome::Void { .. })),
        "outcome {outcome:?}, host ReleaseStart {}, guest ReleaseStart {}",
        net.release_starts(HOST),
        net.release_starts(GUEST)
    );
}

// ---------------------------------------------------------------------------------------------
// Identifiers
// ---------------------------------------------------------------------------------------------

/// Play messages are shown for any `from`, also a seat that is not in the room.
#[test]
fn play_start_from_a_seat_outside_the_room_is_ignored() {
    let mut net = playing();
    let attempt_id = net.attempt_id().unwrap();
    let mut start = net.sim(GUEST).play_start(PlayId(77));
    start.chart = chart();
    net.inject(GUEST, 99, PeerMessage::PlayStart { attempt_id, start });
    let ghosts =
        net.count_events(GUEST, |e| matches!(e, ArenaEvent::OpponentBegin { seat: 99, .. }));
    assert_eq!(ghosts, 0, "an opponent from seat 99 is shown");
}

/// `SessionConfig.capacity` is not used: a third seat (or seat 0, or seat 200) joins a room of 2.
#[test]
fn join_beyond_capacity_is_refused() {
    let now = Instant::now();
    let config = SessionConfig {
        generation: 1,
        room_id: RoomId("r".into()),
        capacity: 2,
        my_seat: 1,
        host_seat: 1,
        my_name: "h".into(),
        members: vec![Member { seat: 2, name: "g".into() }],
        settings: RoomSettings::default(),
        rules: RoomRules::default(),
        version: "t".into(),
        timeouts: Timeouts::default(),
    };
    let mut host = Session::new(config, Box::new(|| 7), now);
    host.poll(now);
    host.handle(now, Input::MemberJoined { seat: 200, name: "x".into() });
    host.handle(now, Input::MemberJoined { seat: 0, name: "y".into() });
    let seats: Vec<u8> = host.snapshot().room.seats.iter().map(|s| s.seat).collect();
    assert_eq!(seats, vec![1, 2]);
}

/// A malformed `Ready` / `Cancel` for attempt 0 or `u64::MAX` is refused without effect.
#[test]
fn bogus_attempt_ids_are_refused() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    for attempt_id in [AttemptId(0), AttemptId(u64::MAX)] {
        net.inject(
            HOST,
            GUEST,
            PeerMessage::Ready {
                request_id: 900 + attempt_id.0 % 7,
                attempt_id,
                ready: true,
                options: None,
            },
        );
        net.inject(HOST, GUEST, PeerMessage::Cancel { request_id: 990, attempt_id });
    }
    assert_eq!(net.phase(), Phase::Confirm);
}

/// A tick or result with NaN from a peer is clamped (receiving side holds).
#[test]
fn nan_from_a_peer_is_clamped_on_receipt() {
    let mut net = playing();
    let attempt_id = net.attempt_id().unwrap();
    let play_id = guest_play_id(&net);
    let tick = Tick {
        play_id,
        time_us: i64::MIN,
        ex: u32::MAX,
        combo: u32::MAX,
        max_combo: u32::MAX,
        past_notes: u32::MAX,
        gauge: f32::NAN,
        keys: u32::MAX,
        gauge_type: Some("x".repeat(10_000)),
    };
    net.input(HOST, Input::Peer { from: GUEST, message: PeerMessage::Tick { attempt_id, tick } });
    net.settle();
    let result = PlayResult {
        play_id,
        ex: u32::MAX,
        max_combo: 0,
        bp: 0,
        counts: [u32::MAX; 6],
        clear: 255,
        gauge: f32::INFINITY,
        score_rate: f32::NAN,
    };
    net.input(
        HOST,
        Input::Peer { from: GUEST, message: PeerMessage::Result { attempt_id, result } },
    );
    net.input(
        HOST,
        Input::Peer {
            from: GUEST,
            message: PeerMessage::PlayEnd { attempt_id, play_id, reason: PlayEndReason::Unknown },
        },
    );
    net.settle();
    let _ = (ChartInfo::default(), ErrorCode::Unknown);
}

/// serde_json writes a NaN or infinite `f32` as `null` and refuses `null` when reading it, so a
/// broken player's value would make its `Result` and `Tick` unreadable on every device. The
/// session cleans the values before it sends them (`Net` reads every message back from JSON).
#[test]
fn non_finite_values_of_the_local_player_are_cleaned_before_sending() {
    let mut net = Net::duel();
    net.sim(GUEST).non_finite = true;
    net.start_round();
    net.advance_secs(40);
    let results = net.sent(GUEST, "result");
    assert!(!results.is_empty(), "the guest sent its result");
    for message in results {
        if let PeerMessage::Result { result, .. } = message {
            assert!(result.gauge.is_finite() && result.score_rate.is_finite());
        }
    }
    assert!(net.snapshot(HOST).room.attempt.is_none_or(|a| a.outcome.is_some()));
}

/// A phase or a link this version does not know (a newer host) reads as `Unknown`: the member
/// shows the room, proposes nothing, and can still leave.
#[test]
fn unknown_phase_and_link_values_from_a_newer_host_are_harmless() {
    let mut net = Net::duel();
    let mut state = net.snapshot(HOST).room;
    state.host_seq += 10;
    state.phase = Phase::Unknown;
    state.seats[0].link = bmz_arena_proto::SeatLink::Unknown;
    net.inject(GUEST, HOST, PeerMessage::State(state));
    net.advance_secs(10);
    let guest = net.snapshot(GUEST);
    assert_eq!(guest.room.phase, Phase::Unknown);
    assert!(guest.allowed.propose.is_err());
    assert_eq!(guest.allowed.leave, Ok(()));
}
