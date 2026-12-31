//! The room state a host shows and sends, generated from its `Match`, its seat table and its
//! round state every time. Nothing here is stored.

use bmz_arena_proto::{
    AttemptView, Participant, Phase, RoomState, Seat, SeatPlay, SeatResult, SeatStart, SeatView,
    StartStage,
};

use super::decide::{SeatFacts, seat_play};
use super::match_::{Agg, Match, live_results};
use super::seats::Seats;

/// The phase a stage is shown as.
pub(crate) fn phase_of(m: &Match) -> Phase {
    match m {
        Match::Idle => Phase::Idle,
        Match::Proposed { .. } => Phase::Proposed,
        Match::Confirming { .. } => Phase::Confirm,
        Match::Preparing { .. } | Match::Loading { .. } | Match::Released { .. } => Phase::Starting,
        Match::Playing { .. } => Phase::Playing,
        Match::Aborting { .. } => Phase::Aborting,
        Match::Finished { .. } => Phase::Finished,
    }
}

pub(crate) fn stage_of(m: &Match) -> Option<StartStage> {
    match m {
        Match::Preparing { .. } => Some(StartStage::Preparing),
        Match::Loading { .. } => Some(StartStage::Loading),
        Match::Released { .. } => Some(StartStage::Released),
        _ => None,
    }
}

fn players_of(m: &Match) -> Vec<Seat> {
    match m {
        Match::Preparing { attempt, .. }
        | Match::Loading { attempt, .. }
        | Match::Released { attempt, .. }
        | Match::Playing { attempt, .. } => attempt.players.clone(),
        Match::Aborting { waiting, .. } => waiting.iter().copied().collect(),
        Match::Finished { players, .. } => players.clone(),
        _ => Vec::new(),
    }
}

/// The players of the attempt with their entries as they were when its start procedure began.
/// Empty while it is only proposed or confirmed.
fn participants_of(m: &Match) -> Vec<Participant> {
    match m {
        Match::Preparing { attempt, .. }
        | Match::Loading { attempt, .. }
        | Match::Released { attempt, .. }
        | Match::Playing { attempt, .. } => attempt.participants.clone(),
        Match::Aborting { participants, .. } | Match::Finished { participants, .. } => {
            participants.clone()
        }
        _ => Vec::new(),
    }
}

fn seat_start(m: &Match, seat: Seat) -> Option<SeatStart> {
    match m {
        Match::Preparing { attempt, prepared, .. } => attempt.players.contains(&seat).then(|| {
            if prepared.contains(&seat) { SeatStart::Prepared } else { SeatStart::PrepareWait }
        }),
        Match::Loading { attempt, held, .. } => attempt
            .players
            .contains(&seat)
            .then(|| if held.contains(&seat) { SeatStart::Held } else { SeatStart::Loading }),
        Match::Released { plan, facts, .. } => facts.seats.get(&seat).map(|f: &SeatFacts| {
            if f.started {
                SeatStart::Started
            } else if f.start_failed.is_some() {
                SeatStart::Failed
            } else if plan.contains_key(&seat) {
                SeatStart::Held
            } else {
                SeatStart::Released
            }
        }),
        Match::Playing { facts, .. } => facts.seats.get(&seat).map(|_| SeatStart::Started),
        // A decided round was played by every player.
        Match::Finished { players, outcome, .. } => (players.contains(&seat)
            && matches!(outcome, bmz_arena_proto::Outcome::Decided { .. }))
        .then_some(SeatStart::Started),
        _ => None,
    }
}

fn seat_result(m: &Match, live: &[(Seat, SeatResult)], seat: Seat) -> Option<SeatResult> {
    match m {
        // A seat that is not one of the round's players (another device took the seat over
        // after the round) has no result of it.
        Match::Finished { results, players, .. } => players
            .contains(&seat)
            .then(|| results.iter().find(|(s, _)| *s == seat).map(|(_, r)| r.clone()))
            .flatten(),
        _ => live.iter().find(|(s, _)| *s == seat).map(|(_, r)| r.clone()),
    }
}

/// What the seat's registered play applied, once it has one.
fn applied_play(m: &Match, live: &[(Seat, SeatResult)], seat: Seat) -> Option<SeatPlay> {
    match m {
        Match::Loading { plays, .. } => plays.get(&seat).map(|p| seat_play(plays.values(), p)),
        Match::Released { facts, .. } | Match::Playing { facts, .. } => facts
            .seats
            .get(&seat)
            .map(|f| seat_play(facts.seats.values().map(|f| &f.play), &f.play)),
        Match::Finished { .. } => seat_result(m, live, seat).map(|r| r.play),
        _ => None,
    }
}

/// Whether the seat is ready as the room shows it.
fn seat_ready(m: &Match, seat: Seat) -> bool {
    match m {
        Match::Proposed { proposal, .. } | Match::Confirming { proposal } => {
            proposal.ready.contains_key(&seat)
        }
        Match::Preparing { .. }
        | Match::Loading { .. }
        | Match::Released { .. }
        | Match::Playing { .. }
        | Match::Aborting { .. } => players_of(m).contains(&seat),
        _ => false,
    }
}

fn seat_have(m: &Match, seat: Seat) -> Option<bool> {
    match m {
        Match::Proposed { have, .. } => have.get(&seat).copied().flatten(),
        Match::Confirming { proposal } => proposal.invited.contains(&seat).then_some(true),
        Match::Preparing { .. }
        | Match::Loading { .. }
        | Match::Released { .. }
        | Match::Playing { .. }
        | Match::Aborting { .. } => players_of(m).contains(&seat).then_some(true),
        _ => None,
    }
}

pub(crate) fn room_state(m: &Match, agg: &Agg, seats: &Seats, host_seq: u64) -> RoomState {
    let live = live_results(m);
    let attempt = m.attempt_id().map(|attempt_id| AttemptView {
        attempt_id,
        chart: m.chart().cloned().unwrap_or_default(),
        rules_revision: match m.attempt() {
            Some(a) => a.rules_revision,
            None => match m {
                Match::Proposed { proposal, .. } | Match::Confirming { proposal } => {
                    proposal.rules_revision
                }
                _ => agg.rules.rules_revision,
            },
        },
        stage: stage_of(m),
        players: players_of(m),
        outcome: match m {
            Match::Finished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        },
        participants: participants_of(m),
        picker: Some(agg.attempt_picker),
    });
    // The device in a seat that was taken over has no part in the attempt.
    let views = seats
        .iter()
        .map(|(seat, entry)| {
            let theirs = !agg.taken_over.contains(seat);
            SeatView {
                seat: *seat,
                name: entry.name.clone(),
                link: entry.link(),
                caps_ok: entry.caps_ok,
                scene: entry.status.scene,
                can_start: entry.status.can_start,
                busy: entry.status.reason,
                extras: entry.status.extras,
                play: applied_play(m, &live, *seat).filter(|_| theirs),
                have: seat_have(m, *seat).filter(|_| theirs),
                ready: theirs && seat_ready(m, *seat),
                start: seat_start(m, *seat).filter(|_| theirs),
                result: seat_result(m, &live, *seat).filter(|_| theirs),
            }
        })
        .collect();
    RoomState {
        session_id: agg.session_id.clone(),
        host_seq,
        host: agg.host,
        settings: agg.settings,
        rules: agg.rules.clone(),
        round: agg.round,
        picker: agg.picker,
        phase: phase_of(m),
        attempt,
        seats: views,
        scores: agg.scores.clone(),
        draws: agg.draws,
        history: agg.history.clone(),
        last_settled: agg.last_settled.clone(),
        notice: agg.notice,
    }
}
