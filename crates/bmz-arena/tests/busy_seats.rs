//! A seat that is not on the select screen (design document section 12, state transition tests).
//!
//! 2 pickers x 2 busy seats x 3 screens x 2 (the host knows or not) = 24 cases.

mod common;

use std::time::Duration;

use bmz_arena_proto::{ErrorCode, Phase, Scene};
use common::*;

fn screens() -> [Scene; 3] {
    [Scene::Play, Scene::Result, Scene::Decide]
}

fn run(picker: u8, busy: u8, scene: Scene, known: bool) {
    let name = format!("picker {picker} busy {busy} scene {scene:?} known {known}");
    let mut net = Net::duel();
    // Make the picker of round 1 the requested seat: round 1 is the host's, so the guest picks
    // after a finished round.
    if picker == GUEST {
        net.sim(HOST).play = Play::Finish { ex: 100 };
        net.sim(GUEST).play = Play::Finish { ex: 100 };
        net.start_round();
        net.advance_secs(30);
        net.next_round().expect("next round");
        assert_eq!(net.snapshot(HOST).room.picker, GUEST, "{name}");
    }
    let scores = net.snapshot(HOST).room.scores.clone();
    let round = net.snapshot(HOST).room.round;
    let releases = net.release_starts(HOST) + net.release_starts(GUEST);
    let sent_before = net.log.len();
    {
        let sim = net.sim(busy);
        sim.scene = scene;
        sim.can_start = false;
        sim.report_status = known;
        sim.on_prepare = Resp::Reject(ErrorCode::NotInSelect);
    }
    if known {
        let command = net.node(busy).sim.status_command();
        net.input(busy, bmz_arena::Input::Command(command));
        net.settle();
    }
    let picker_other = if picker == HOST { GUEST } else { HOST };
    if known && busy == picker {
        let sent = net.log.len();
        assert_eq!(net.propose(picker, true), Err(ErrorCode::NotInSelect), "{name}");
        assert_eq!(net.log.len(), sent, "{name}: nothing is sent");
        assert!(net.snapshot(picker).room.attempt.is_none() || net.phase() == Phase::Idle);
    } else if known {
        assert_eq!(busy, picker_other);
        assert_eq!(net.propose(picker, true), Err(ErrorCode::PeerBusy), "{name}");
        assert!(net.snapshot(HOST).room.attempt.is_none(), "{name}: no attempt");
        assert_eq!(net.phase(), Phase::Idle, "{name}");
    } else {
        net.decide(picker).expect("propose");
        net.decide(other_of(picker)).expect("accept");
    }
    net.advance(Duration::from_secs(60));
    let _ = sent_before;
    if picker == GUEST {
        // Round 2 started at the guest's pick: the finished round is not touched.
        net.assert_quiescent_in(Phase::Idle);
    } else {
        net.assert_quiescent();
    }
    let room = net.snapshot(HOST).room;
    assert_eq!(room.scores, scores, "{name}");
    assert_eq!(room.round, round, "{name}");
    let after = net.release_starts(HOST) + net.release_starts(GUEST);
    assert_eq!(after, releases, "{name}: no ReleaseStart");
}

fn other_of(seat: u8) -> u8 {
    if seat == HOST { GUEST } else { HOST }
}

#[test]
fn busy_seat_table_of_24_cases() {
    let mut count = 0;
    for picker in [HOST, GUEST] {
        for busy in [HOST, GUEST] {
            for scene in screens() {
                for known in [true, false] {
                    run(picker, busy, scene, known);
                    count += 1;
                }
            }
        }
    }
    assert_eq!(count, 24);
}

#[test]
fn ready_is_taken_back_when_the_seat_leaves_select() {
    let mut net = Net::duel();
    // The first round is the host's pick, so finish it to make the guest the picker.
    net.start_round();
    net.advance_secs(30);
    net.next_round().expect("next round");
    assert_eq!(net.snapshot(HOST).room.picker, GUEST);
    net.propose(GUEST, false).expect("propose");
    net.decide(HOST).expect("accept");
    let attempt = net.attempt_id().expect("attempt");
    // Hold the guest's acceptance so the room does not start: the guest never readies.
    assert_eq!(net.phase(), Phase::Confirm);
    net.set_scene(HOST, Scene::Other);
    let room = net.snapshot(HOST).room;
    assert!(!room.seats.iter().find(|s| s.seat == HOST).expect("host").ready);
    assert!(!net.snapshot(HOST).locked);
    assert_eq!(room.attempt.expect("the proposal stays").attempt_id, attempt);
    assert_eq!(room.phase, Phase::Confirm);
}

#[test]
fn proposal_is_withdrawn_when_the_picker_leaves_select() {
    for phase_ready in [false, true] {
        let mut net = Net::duel();
        net.propose(HOST, false).expect("propose");
        if phase_ready {
            net.decide(GUEST).expect("accept the proposal before the host is ready");
        }
        net.set_scene(HOST, Scene::Other);
        let room = net.snapshot(HOST).room;
        assert_eq!(room.phase, Phase::Idle);
        assert!(room.attempt.is_none());
        assert_eq!(room.notice.map(|n| n.code), Some(ErrorCode::NotInSelect));
    }
}

#[test]
fn picker_alternates_between_host_and_guest() {
    let mut net = Net::duel();
    let first_session = net.snapshot(HOST).room.session_id;
    let mut pickers = Vec::new();
    for _ in 0..3 {
        pickers.push(net.snapshot(HOST).room.picker);
        net.start_round();
        net.advance_secs(30);
        assert_eq!(net.phase(), Phase::Finished);
        net.next_round().expect("next round");
    }
    assert_eq!(pickers, vec![HOST, GUEST, HOST]);
    let room = net.snapshot(HOST).room;
    assert_ne!(room.session_id, first_session);
    assert_eq!(room.round, 1);
    assert!(room.scores.iter().all(|s| s.wins == 0));
}
