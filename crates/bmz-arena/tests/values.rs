//! Extreme values, malformed input and identifiers that should not exist.

mod common;

use std::time::{Duration, Instant};

use bmz_arena::{ArenaEvent, Input, Session, Timeouts};
use bmz_arena_proto::{
    AttemptBody, AttemptId, ChartInfo, Conn, ErrorCode, FromRelay, Outcome, PeerMessage, Phase,
    PlayEndReason, PlayId, PlayResult, Tick,
};
use common::*;

fn guest_play_id(net: &Net) -> PlayId {
    net.sent(GUEST, "play_start")
        .into_iter()
        .find_map(|m| match m {
            PeerMessage::Attempt { body: AttemptBody::PlayStart(start), .. } => Some(start.play_id),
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
        att(attempt_id, AttemptBody::Judges { play_id, batch: u32::MAX, events: vec![] }),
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
    let timeouts = Timeouts {
        action: Duration::MAX,
        resync: Duration::MAX,
        play_resume: Duration::MAX,
        heartbeat: Duration::MAX,
        ..Timeouts::default()
    };
    let mut session = Session::new(config(2, 1, timeouts), Box::new(|| 7), now);
    session.poll(now);
    session.handle(now, Input::LinkDown);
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
    net.inject_stale(GUEST, 99, Conn(99), att(attempt_id, AttemptBody::PlayStart(start)));
    let ghosts =
        net.count_events(GUEST, |e| matches!(e, ArenaEvent::OpponentBegin { seat: 99, .. }));
    assert_eq!(ghosts, 0, "an opponent from seat 99 is shown");
}

/// A `Joined` notice beyond the capacity (seat 0, or seat 200 in a room of 2) is not taken in.
#[test]
fn join_beyond_capacity_is_refused() {
    let now = Instant::now();
    let mut host = Session::new(config(1, 1, Timeouts::default()), Box::new(|| 7), now);
    host.poll(now);
    host.handle(
        now,
        Input::Relay(FromRelay::Joined {
            seat: 200,
            name: "x".into(),
            conn: Conn(200),
            membership_id: Default::default(),
        }),
    );
    host.handle(
        now,
        Input::Relay(FromRelay::Joined {
            seat: 0,
            name: "y".into(),
            conn: Conn(201),
            membership_id: Default::default(),
        }),
    );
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
            att(
                attempt_id,
                AttemptBody::Ready {
                    request_id: 900 + attempt_id.0 % 7,
                    ready: true,
                    options: None,
                },
            ),
        );
        net.inject(HOST, GUEST, att(attempt_id, AttemptBody::Cancel { request_id: 990 }));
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
    net.inject(HOST, GUEST, att(attempt_id, AttemptBody::Tick(tick)));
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
    net.inject(HOST, GUEST, att(attempt_id, AttemptBody::Result(result)));
    net.inject(
        HOST,
        GUEST,
        att(attempt_id, AttemptBody::PlayEnd { play_id, reason: PlayEndReason::Unknown }),
    );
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
        if let PeerMessage::Attempt { body: AttemptBody::Result(result), .. } = message {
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

// ---------------------------------------------------------------------------------------------
// Review 3, point 6: a result is checked as it arrived, before any correction
// ---------------------------------------------------------------------------------------------

/// A play whose guest shows no result of its own (its judge track is complete, EX 400) and a host
/// that finishes with EX 300, 200 notes each.
fn guest_without_result() -> Net {
    let mut net = Net::duel();
    net.sim(GUEST).play = Play::NoResult { ex: 400 };
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing);
    net
}

fn guest_result(clear: u8, play_id: PlayId) -> PlayResult {
    PlayResult {
        play_id,
        ex: 400,
        max_combo: 200,
        bp: 0,
        counts: [200, 0, 0, 0, 0, 0],
        clear,
        gauge: 80.0,
        score_rate: 100.0,
    }
}

fn guest_clear_at_host(net: &Net) -> Option<Option<u8>> {
    net.snapshot(HOST)
        .room
        .seats
        .iter()
        .find(|s| s.seat == GUEST)
        .and_then(|s| s.result.as_ref().map(|r| r.clear))
}

fn opponent_results(net: &Net, seat: u8) -> Vec<u8> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::OpponentResult { clear, .. } => Some(*clear),
            _ => None,
        })
        .collect()
}

/// A clear lamp of 255 is out of range. It used to be cut to 10 before the check, which then
/// passed it (and the guest's `Some(10)` was shown); now it is a result that did not arrive: the
/// round is decided by the judge track after the result deadline.
#[test]
fn a_result_with_clear_255_is_taken_as_not_arrived() {
    let mut net = guest_without_result();
    let attempt_id = net.attempt_id().expect("attempt");
    let play_id = guest_play_id(&net);
    net.inject(HOST, GUEST, att(attempt_id, AttemptBody::Result(guest_result(255, play_id))));
    assert_eq!(guest_clear_at_host(&net), None, "no result is shown for the guest");
    assert_eq!(net.phase(), Phase::Playing);
    net.advance_secs(60);
    assert_eq!(
        net.snapshot(HOST).room.attempt.and_then(|a| a.outcome),
        Some(Outcome::Decided { winner: Some(GUEST), forfeits: vec![] })
    );
    let shown = net.snapshot(HOST).room.history[0]
        .results
        .iter()
        .find(|(seat, _)| *seat == GUEST)
        .map(|(_, r)| (r.clear, r.ex))
        .expect("the guest's result");
    assert_eq!(shown, (None, 400), "no clear lamp of 10 was made up");
    assert!(opponent_results(&net, HOST).is_empty(), "the host's player saw no clear of 10");
}

/// An invalid result does not fix the seat's end: a valid one that follows is taken.
#[test]
fn a_valid_result_after_an_invalid_one_is_taken() {
    let mut net = guest_without_result();
    let attempt_id = net.attempt_id().expect("attempt");
    let play_id = guest_play_id(&net);
    net.inject(HOST, GUEST, att(attempt_id, AttemptBody::Result(guest_result(255, play_id))));
    net.inject(HOST, GUEST, att(attempt_id, AttemptBody::Result(guest_result(5, play_id))));
    assert_eq!(guest_clear_at_host(&net), Some(Some(5)));
    assert_eq!(opponent_results(&net, HOST), vec![5]);
}

/// The local player's `clear` goes out as it is: the receivers check it. The sender does not hide
/// a broken value by cutting it to a valid one.
#[test]
fn the_local_players_clear_is_sent_as_it_is() {
    let mut net = Net::duel();
    net.sim(GUEST).play = Play::Finish { ex: 400 };
    net.sim(GUEST).clear = 255;
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.start_round();
    net.advance_secs(60);
    let sent: Vec<u8> = net
        .sent(GUEST, "result")
        .into_iter()
        .filter_map(|m| match m {
            PeerMessage::Attempt { body: AttemptBody::Result(r), .. } => Some(r.clear),
            _ => None,
        })
        .collect();
    assert!(!sent.is_empty() && sent.iter().all(|c| *c == 255), "{sent:?}");
    // The host does not take it; the round is decided by the judge track.
    assert_eq!(
        net.round_outcomes(HOST),
        vec![Outcome::Decided { winner: Some(GUEST), forfeits: vec![] }]
    );
    assert!(opponent_results(&net, HOST).is_empty());
    // The guest's own `RoundFinished` is the host's.
    assert_eq!(net.round_outcomes(GUEST), net.round_outcomes(HOST));
    let results = |seat| match net.events(seat).iter().find_map(|e| match e {
        ArenaEvent::RoundFinished { results, .. } => Some(results.clone()),
        _ => None,
    }) {
        Some(results) => results,
        None => panic!("seat {seat} was given no round"),
    };
    assert_eq!(results(GUEST), results(HOST));
}

/// A result the host can never take (its `clear` is out of range) is sent once. The `Beat`
/// does not ask for it again until the result deadline, nor does it resend the start and the end
/// that went with it.
#[test]
fn a_result_the_host_cannot_take_is_not_resent_by_the_beat() {
    let mut net = Net::duel();
    net.sim(GUEST).play = Play::Finish { ex: 400 };
    net.sim(GUEST).clear = 255;
    net.sim(GUEST).song = Duration::from_secs(40);
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(HOST).song = Duration::from_secs(40);
    net.start_round();
    net.advance_secs(45);
    assert_eq!(net.phase(), Phase::Playing, "precondition: the result deadline is not here yet");
    let sent =
        |net: &Net| ["started", "play_end", "result"].map(|kind| net.sent(GUEST, kind).len());
    let after_result = sent(&net);
    assert_eq!(after_result[2], 1, "the result was sent once");
    net.advance_secs(10);
    assert_eq!(net.phase(), Phase::Playing, "precondition: the result deadline is not here yet");
    assert_eq!(sent(&net), after_result, "the beats sent nothing of the play again");
}

// ---------------------------------------------------------------------------------------------
// Review 4, point 6: the room and the display take the same results
// ---------------------------------------------------------------------------------------------

/// A guest of 200 notes whose result is held back; the result is then injected to the host.
fn guest_of_200_notes() -> (Net, AttemptId, PlayId) {
    let net = guest_without_result();
    assert_eq!(net.snapshot(HOST).room.seats.len(), 2);
    let attempt_id = net.attempt_id().expect("attempt");
    let play_id = guest_play_id(&net);
    (net, attempt_id, play_id)
}

fn send_result(net: &mut Net, attempt_id: AttemptId, result: PlayResult) {
    net.inject(HOST, GUEST, att(attempt_id, AttemptBody::Result(result)));
}

/// Review 4, point 6: 200 notes, EX 401 (the most is 400) with clear 10, then the same play's
/// right result (EX 400, clear 5). The first is neither in the room nor shown; the second is both.
#[test]
fn f6_a_result_with_ex_over_the_maximum_is_not_shown() {
    let (mut net, attempt_id, play_id) = guest_of_200_notes();
    let wrong = PlayResult { ex: 401, max_combo: 200, ..guest_result(10, play_id) };
    send_result(&mut net, attempt_id, wrong);
    assert_eq!(guest_clear_at_host(&net), None);
    assert!(opponent_results(&net, HOST).is_empty(), "nothing is shown");
    let right = PlayResult { ex: 400, max_combo: 200, ..guest_result(5, play_id) };
    send_result(&mut net, attempt_id, right);
    assert_eq!(opponent_results(&net, HOST), vec![5]);
    assert_eq!(guest_clear_at_host(&net), Some(Some(5)));
}

/// The same with a combo of 201 over 200 notes.
#[test]
fn f6_a_result_with_a_combo_over_the_notes_is_not_shown() {
    let (mut net, attempt_id, play_id) = guest_of_200_notes();
    let wrong = PlayResult { ex: 400, max_combo: 201, ..guest_result(10, play_id) };
    send_result(&mut net, attempt_id, wrong);
    assert_eq!(guest_clear_at_host(&net), None);
    assert!(opponent_results(&net, HOST).is_empty(), "nothing is shown");
    let right = PlayResult { ex: 400, max_combo: 200, ..guest_result(5, play_id) };
    send_result(&mut net, attempt_id, right);
    assert_eq!(opponent_results(&net, HOST), vec![5]);
    assert_eq!(guest_clear_at_host(&net), Some(Some(5)));
}

/// The first right result is the one shown, once: the room fixes the seat's end the same way.
#[test]
fn f6_a_second_valid_result_is_not_shown_again() {
    let (mut net, attempt_id, play_id) = guest_of_200_notes();
    send_result(&mut net, attempt_id, guest_result(5, play_id));
    send_result(&mut net, attempt_id, guest_result(7, play_id));
    assert_eq!(opponent_results(&net, HOST), vec![5]);
    assert_eq!(guest_clear_at_host(&net), Some(Some(5)));
}

// ---------------------------------------------------------------------------------------------
// Review 4, point 6 (follow-up): the display takes a result only while the room would
// ---------------------------------------------------------------------------------------------

/// The guest quits its play (a forfeit, no lamp) while the host is still playing; a valid result
/// of the guest's play (clear 9) is then injected to the host. The room has it as discarded
/// (forfeited, no lamp), so the host is not shown it either.
#[test]
fn f6_a_result_after_the_play_was_quit_is_not_shown() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(HOST).song = Duration::from_secs(60);
    net.sim(GUEST).play = Play::Quit { notes: 20 };
    net.sim(GUEST).song = Duration::from_secs(60);
    net.start_round();
    net.advance_secs(10);
    assert_eq!(net.phase(), Phase::Playing, "precondition: the host is still playing");
    let attempt_id = net.attempt_id().expect("attempt");
    let play_id = guest_play_id(&net);
    let seat = |net: &Net| {
        net.snapshot(HOST).room.seats.into_iter().find(|s| s.seat == GUEST).expect("seat")
    };
    let before = seat(&net).result.expect("a forfeit is shown");
    assert!(before.forfeited && before.clear.is_none(), "precondition: {before:?}");
    net.inject(HOST, GUEST, att(attempt_id, AttemptBody::Result(guest_result(9, play_id))));
    let after = seat(&net).result.expect("the forfeit stays");
    assert!(after.forfeited && after.clear.is_none(), "the room discards it: {after:?}");
    assert!(opponent_results(&net, HOST).is_empty(), "nor is it shown");
}
