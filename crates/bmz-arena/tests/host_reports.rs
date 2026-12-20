//! What the host's own device reports while its connection to the relay is down: it is kept and
//! given to the `Match` when the connection is back (design 4.1, step 3).

mod common;

use std::time::Duration;

use bmz_arena::ArenaEvent;
use bmz_arena_proto::{AttemptBody, Outcome, Phase, Seat};
use common::*;

fn round_outcomes(net: &Net, seat: Seat) -> Vec<Outcome> {
    net.events(seat)
        .iter()
        .filter_map(|e| match e {
            ArenaEvent::RoundFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn decided(winner: Option<Seat>, forfeits: Vec<Seat>) -> Outcome {
    Outcome::Decided { winner, forfeits }
}

/// Column A. The guest plays on while the host quits by hand during a cut and comes back 3 s
/// later.
///
/// Expected: both seats `Decided { winner: GUEST, forfeits: [HOST] }`.
#[test]
fn a_quit_made_while_the_host_was_cut_is_a_forfeit() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Quit { notes: 50 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(HOST).song = Duration::from_secs(40);
    net.sim(GUEST).song = Duration::from_secs(40);
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Playing, "precondition: both play");
    net.advance_ms(500);
    net.disconnect(HOST);
    // The host quits during the cut (the sim quits after 50 notes).
    net.advance_secs(12);
    net.resume(HOST);
    net.advance_secs(90);
    for seat in [HOST, GUEST] {
        assert_eq!(
            round_outcomes(&net, seat),
            vec![decided(Some(GUEST), vec![HOST])],
            "seat {seat}"
        );
    }
}

/// Column B. The cut comes right after the host's `ReleaseStart`; the host's `PlayStarted` comes
/// during the cut.
///
/// Expected: the round starts and is played to the end: `Decided` on both seats, no forfeit.
#[test]
fn a_start_made_while_the_host_was_cut_goes_through() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(HOST).on_release = OnRelease::Delayed(Duration::from_secs(1));
    net.start_round();
    for _ in 0..600 {
        if net.release_starts(HOST) > 0 {
            break;
        }
        net.advance_ms(50);
    }
    assert!(net.release_starts(HOST) > 0, "precondition: the host got its release");
    net.disconnect(HOST);
    net.advance_secs(3);
    net.resume(HOST);
    net.advance_secs(90);
    for seat in [HOST, GUEST] {
        assert_eq!(round_outcomes(&net, seat), vec![decided(Some(HOST), vec![])], "seat {seat}");
    }
}

/// Column C. The host is cut while it loads. Everyone is aborted, and the host's own
/// confirmation of the abort is given to the `Match` when it is back, so the room goes to `Idle`
/// without a long wait.
#[test]
fn an_abort_confirmed_while_the_host_was_cut_is_taken_when_it_is_back() {
    let mut net = Net::duel();
    net.sim(HOST).load = Load::Complete(Duration::from_secs(10));
    net.start_round();
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    net.disconnect(HOST);
    net.advance_secs(2);
    net.resume(HOST);
    net.advance_secs(2);
    assert_eq!(net.phase(), Phase::Idle, "the abort waits for the host's own confirmation");
    net.assert_quiescent();
    let aborted = net.log.iter().filter(|(_, _, m)| kind_of(m) == "aborted").count();
    assert!(aborted > 0);
    let _ = AttemptBody::Aborted;
}

/// The host's result stands when it was cut for 16 s after it was decided: the lapse does not
/// turn a result into a forfeit, and the round is decided by the EX when the guest ends.
#[test]
fn a_lapse_does_not_overwrite_the_hosts_result() {
    let mut net = Net::duel();
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.sim(HOST).song = Duration::from_secs(10);
    net.sim(GUEST).song = Duration::from_secs(50);
    net.start_round();
    net.advance_secs(16);
    let host_result =
        net.snapshot(HOST).room.seats.iter().any(|s| s.seat == HOST && s.result.is_some());
    assert!(host_result, "precondition: the host's result is known");
    assert_eq!(net.phase(), Phase::Playing);
    net.disconnect(HOST);
    net.advance_secs(16);
    net.resume(HOST);
    net.advance_secs(90);
    for seat in [HOST, GUEST] {
        assert_eq!(round_outcomes(&net, seat), vec![decided(Some(HOST), vec![])], "seat {seat}");
    }
}
