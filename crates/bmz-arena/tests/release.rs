//! The release time and the order of the other seat's judge data.

mod common;

use std::time::Duration;

use bmz_arena::{ArenaEvent, Recipient};
use bmz_arena_proto::{AttemptBody, AttemptId, JudgeEvent, PeerMessage, Phase, PlayId};
use common::*;

fn judge(seq: u64, judge: u8) -> JudgeEvent {
    JudgeEvent {
        seq,
        time_us: 1_000_000 + i64::try_from(seq).unwrap_or(0) * 1000,
        lane: 1,
        judge,
        side: 0,
        delta_us: 0,
        advances: true,
        note_id: None,
    }
}

#[test]
fn host_release_time_is_the_next_deadline() {
    let mut net = Net::duel();
    net.delay(GUEST, HOST, "pong", Duration::from_millis(60));
    net.start_round();
    let mut steps = 0;
    while net.count_sent("release") == 0 {
        net.advance_ms(10);
        steps += 1;
        assert!(steps < 1000, "the release was never decided");
    }
    let index = net
        .log
        .iter()
        .position(|(_, _, m)| {
            matches!(m, PeerMessage::Attempt { body: AttemptBody::Release { .. }, .. })
        })
        .expect("Release");
    let decided = net.log_at[index];
    // The guest's one-way time is 30 ms; the host waits that long after sending the Release.
    assert_eq!(net.node(HOST).session.next_deadline(), Some(decided + Duration::from_millis(30)));
    assert_eq!(net.release_starts(HOST), 0);
    let wait = decided + Duration::from_millis(30) - net.now;
    net.advance(wait);
    assert_eq!(net.release_starts(HOST), 1);
    net.advance_secs(10);
    assert_eq!(net.release_starts(HOST), 1);
    assert_eq!(net.release_starts(GUEST), 1);
}

#[test]
fn duplicate_release_is_not_replayed() {
    let mut net = Net::duel();
    net.start_round();
    net.advance_secs(3);
    assert_eq!(net.release_starts(GUEST), 1);
    let (attempt_id, lead_ms) = net
        .log
        .iter()
        .find_map(|(_, to, m)| match m {
            PeerMessage::Attempt { attempt_id, body: AttemptBody::Release { lead_ms } }
                if *to == Recipient::Seat(GUEST) =>
            {
                Some((*attempt_id, *lead_ms))
            }
            _ => None,
        })
        .expect("Release");
    net.inject(GUEST, HOST, att(attempt_id, AttemptBody::Release { lead_ms }));
    net.inject(GUEST, HOST, att(attempt_id, AttemptBody::Release { lead_ms }));
    assert_eq!(net.release_starts(GUEST), 1);
}

#[test]
fn judges_before_started_are_held_in_order() {
    let mut net = Net::duel();
    net.propose(HOST, true).expect("propose");
    net.hold_between(GUEST, HOST, "start_ready");
    net.decide(GUEST).expect("accept");
    net.advance_secs(1);
    assert_eq!(net.phase(), Phase::Starting);
    let attempt_id: AttemptId = net.attempt_id().expect("attempt");
    let play_id: PlayId = net
        .log
        .iter()
        .find_map(|(from, _, m)| match m {
            PeerMessage::Attempt { body: AttemptBody::PlayStart(start), .. } if *from == HOST => {
                Some(start.play_id)
            }
            _ => None,
        })
        .expect("the host's PlayStart");
    // The host has not started yet, so its judges are kept back.
    net.inject(
        GUEST,
        HOST,
        att(
            attempt_id,
            AttemptBody::Judges {
                play_id,
                batch: 0,
                events: vec![judge(0, 0), judge(1, 1), judge(2, 0)],
            },
        ),
    );
    net.inject(
        GUEST,
        HOST,
        att(
            attempt_id,
            AttemptBody::Judges { play_id, batch: 1, events: vec![judge(3, 2), judge(4, 0)] },
        ),
    );
    let shown = |net: &Net| -> Vec<(u32, Vec<u8>)> {
        net.events(GUEST)
            .iter()
            .filter_map(|e| match e {
                ArenaEvent::OpponentJudges { seat, start_index, codes } if *seat == HOST => {
                    Some((*start_index, codes.clone()))
                }
                _ => None,
            })
            .collect()
    };
    assert!(shown(&net).is_empty(), "nothing is shown before the host started");
    net.release_held();
    net.advance_secs(2);
    let all: Vec<u8> = shown(&net).into_iter().flat_map(|(_, c)| c).collect();
    assert!(all.starts_with(&[0, 1, 0, 2, 0]), "in arrival order: {all:?}");
    let indexes: Vec<u32> = shown(&net).into_iter().map(|(i, _)| i).collect();
    assert!(indexes.windows(2).all(|w| w[0] < w[1]));
}
