//! The stall of the trial version (design document section 4): a refusal was not passed to the
//! other side, and 34 seconds later both tools were still `playing`.
//!
//! Every test feeds the same stimulus to the state machine and checks that, 34 seconds after the
//! refusal, no reservation, hold wait or result wait is left on any device.

mod common;

use std::time::Duration;

use bmz_arena::ArenaEvent;
use bmz_arena_proto::{AbortReason, AttemptBody, ErrorCode, PeerMessage, Phase, StartStage};
use common::*;

/// The seat `busy` is in a play, the host has not been told, and its player refuses to reserve.
/// Section 4, "the host picks, the guest accepts, the host's BMZ refuses".
fn setup_refusal(picker: u8, refuser: u8) -> Net {
    let mut net = Net::duel();
    if picker == GUEST {
        net.start_round();
        net.advance_secs(30);
        net.next_round().expect("next round");
    }
    net.sim(HOST).processed_notes = 0;
    net.sim(GUEST).processed_notes = 0;
    let room = net.snapshot(HOST).room;
    net.baseline = Some((room.round, room.scores.clone(), room.draws));
    net.counts = [
        net.count_sent("load"),
        net.count_sent("release"),
        net.start_charts(HOST),
        net.start_charts(GUEST),
        net.release_starts(HOST),
        net.release_starts(GUEST),
        net.aborts().len(),
    ];
    let other = if refuser == HOST { GUEST } else { HOST };
    {
        let sim = net.sim(refuser);
        sim.report_status = false;
        sim.scene = bmz_arena_proto::Scene::Play;
        sim.can_start = false;
        sim.on_prepare = Resp::Reject(ErrorCode::NotInSelect);
    }
    net.decide(picker).expect("propose");
    net.decide(if picker == HOST { GUEST } else { HOST }).expect("accept");
    let _ = other;
    net
}

fn check_aborted_in_preparing(net: &mut Net, refuser: u8) {
    let aborts = net.aborts().split_off(net.counts[6]);
    assert!(!aborts.is_empty(), "the host sent no Abort");
    for (from, _, reason) in &aborts {
        assert_eq!(*from, HOST);
        assert_eq!(
            *reason,
            AbortReason {
                code: ErrorCode::NotInSelect,
                seat: Some(refuser),
                stage: Some(StartStage::Preparing)
            }
        );
    }
    let c = net.counts;
    assert_eq!(net.start_charts(HOST), c[2], "no StartChart");
    assert_eq!(net.start_charts(GUEST), c[3], "no StartChart");
    assert_eq!(net.release_starts(HOST), c[4], "no ReleaseStart");
    assert_eq!(net.release_starts(GUEST), c[5], "no ReleaseStart");
    assert_eq!(net.count_sent("load"), c[0]);
    assert_eq!(net.count_sent("release"), c[1]);
    net.advance(Duration::from_secs(34));
    net.assert_quiescent();
    let room = net.snapshot(HOST).room;
    let (round, scores, draws) = net.baseline.clone().expect("baseline");
    assert_eq!(room.round, round);
    assert_eq!(room.scores, scores);
    assert_eq!(room.draws, draws);
    assert!(room.seats.iter().all(|s| !s.ready));
    assert_eq!(room.notice.map(|n| n.code), Some(ErrorCode::NotInSelect));
}

// Section 4: the host's BMZ refuses while playing.
#[test]
fn host_refuses_reservation_while_playing() {
    let mut net = setup_refusal(HOST, HOST);
    assert_eq!(net.phase(), Phase::Idle);
    check_aborted_in_preparing(&mut net, HOST);
    assert!(net.sim(GUEST).history.iter().any(|e| matches!(e, ArenaEvent::AbortStart { .. })));
}

// Section 4: the guest's BMZ refuses while playing.
#[test]
fn guest_refuses_reservation_while_playing() {
    let mut net = setup_refusal(HOST, GUEST);
    // The guest reported the failure, the host aborted everyone.
    assert!(net.sent(GUEST, "start_failed").len() == 1);
    check_aborted_in_preparing(&mut net, GUEST);
    // The healthy side's player does not play alone.
    assert_eq!(net.sim(HOST).processed_notes, 0);
}

// Section 4, the guest picks (not tried in the trial).
#[test]
fn guest_picks_and_host_refuses() {
    let mut net = setup_refusal(GUEST, HOST);
    check_aborted_in_preparing(&mut net, HOST);
}

#[test]
fn guest_picks_and_guest_refuses() {
    let mut net = setup_refusal(GUEST, GUEST);
    check_aborted_in_preparing(&mut net, GUEST);
    assert_eq!(net.sim(HOST).processed_notes, 0);
}

// Section 4: the reservation was made, then the start of the chart is refused.
fn start_chart_refusal(refuser: u8) {
    let mut net = Net::duel();
    {
        let sim = net.sim(refuser);
        sim.on_start_chart = Resp::Reject(ErrorCode::NotInSelect);
    }
    net.start_round();
    let aborts = net.aborts();
    assert!(!aborts.is_empty());
    assert!(aborts.iter().all(|(_, _, r)| r.stage == Some(StartStage::Loading)));
    for seat in [HOST, GUEST] {
        assert_eq!(net.release_starts(seat), 0);
    }
    net.advance(Duration::from_secs(34));
    net.assert_quiescent();
    assert_eq!(net.sim(HOST).processed_notes, 0);
    assert_eq!(net.sim(GUEST).processed_notes, 0);
}

#[test]
fn host_refuses_start_chart_after_reserving() {
    start_chart_refusal(HOST);
}

#[test]
fn guest_refuses_start_chart_after_reserving() {
    start_chart_refusal(GUEST);
}

// Section 4, "the actual operation": the picker's own player is in a play.
#[test]
fn proposal_while_own_player_is_in_play_is_rejected() {
    let mut net = Net::duel();
    net.set_scene(HOST, bmz_arena_proto::Scene::Play);
    let before = net.log.len();
    assert_eq!(net.propose(HOST, true), Err(ErrorCode::NotInSelect));
    assert_eq!(net.log.len(), before, "nothing was sent");
    assert_eq!(net.phase(), Phase::Idle);
}

// Section 4: the same chart is proposed again after the abort.
#[test]
fn reproposal_after_abort_uses_a_new_attempt() {
    let mut net = setup_refusal(HOST, GUEST);
    let first = net.log.iter().find_map(|(_, _, m)| match m {
        PeerMessage::Propose { .. } => Some(()),
        _ => None,
    });
    let _ = first;
    let old = net
        .log
        .iter()
        .find_map(|(_, _, m)| match m {
            PeerMessage::Attempt { attempt_id, body: AttemptBody::Prepare { .. } } => {
                Some(*attempt_id)
            }
            _ => None,
        })
        .expect("a Prepare");
    net.advance(Duration::from_secs(34));
    net.assert_quiescent();
    // The guest's player is healthy again.
    {
        let sim = net.sim(GUEST);
        sim.scene = bmz_arena_proto::Scene::Select;
        sim.can_start = true;
        sim.on_prepare = Resp::Accept;
    }
    net.set_scene(GUEST, bmz_arena_proto::Scene::Select);
    net.sim(HOST).play = Play::Finish { ex: 300 };
    net.sim(GUEST).play = Play::Finish { ex: 200 };
    net.start_round();
    net.advance(Duration::from_secs(30));
    assert_eq!(net.phase(), Phase::Finished);
    let new = net.snapshot(HOST).room.attempt.expect("attempt").attempt_id;
    assert!(new > old);
    // Late messages of the old attempt are ignored.
    let before = net.snapshot(HOST).room.clone();
    for from in [HOST, GUEST] {
        for message in [
            att(old, AttemptBody::Prepared),
            att(old, AttemptBody::Started { play_id: bmz_arena_proto::PlayId(1) }),
            att(old, AttemptBody::StartReady { play_id: bmz_arena_proto::PlayId(1) }),
        ] {
            net.inject(HOST, from, message);
        }
    }
    let after = net.snapshot(HOST).room;
    assert_eq!(before.scores, after.scores);
    assert_eq!(before.phase, after.phase);
    assert_eq!(after.scores.iter().map(|s| s.wins).sum::<u32>(), 1);
    assert_eq!(after.round, 1);
}
