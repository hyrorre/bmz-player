//! Comparison rules follow the primary's delivered inputs and chosen chart.
//! Each judge advances on its own clock and can close before the primary.

use super::frame::{
    clear_silent_effects, result_scoring_deadline, result_settled_after_scoring, score_passage,
};
use super::*;

pub(super) fn after_primary_settlement(
    session: &mut GameSession,
    now: TimeUs,
    cutoff: Option<TimeUs>,
) {
    super::input::replay_post_settlement_inputs(session, now);
    // After the last LR2 poll, presentation frames no longer have a
    // recorded scoring position. Keep passive misses on whole milliseconds
    // so a fractional wake cannot split the misses that empty a gauge.
    let passive_tick = (session.judge.is_legacy() && cutoff.is_none_or(|end| now < end))
        .then(|| TimeUs(now.0.div_euclid(1000).saturating_mul(1000)));
    for comparison in &mut session.comparisons {
        let through = if let Some(tick) = passive_tick {
            let end = comparison_input_end(comparison, tick).min(now);
            if comparison.inputs.is_empty()
                && comparison.session.conditional.processed_time.is_some_and(|t| t >= end)
            {
                continue;
            }
            end
        } else {
            now
        };
        advance_queued_comparison(comparison, through, cutoff);
    }
}

pub(super) fn finish_frame(session: &mut GameSession, audio_now: TimeUs) {
    let delay = session.input_scoring_delay_us();
    let passive = TimeUs(audio_now.0.saturating_sub(delay));
    let recorder = &mut session.replay_recorder;
    let accepted_through = recorder.previous_passive.map_or(passive, |t| t.max(passive));
    recorder.previous_passive = Some(accepted_through);
    recorder.previous_input_delayed = delay > 0;
    // A long update can run well past the poll that actually closed play.
    // Decide whether the other rule had settled at that boundary.
    let comparison_now = if session.state == PlayState::Failed {
        session.scoring_closed_at.unwrap_or(audio_now)
    } else {
        audio_now
    };
    for comparison in &mut session.comparisons {
        if session.state == PlayState::Finished && comparison.session.scoring_closed_at.is_none() {
            settle_comparison_after_finish(comparison, audio_now);
        } else if session.manually_stopped
            && let Some(through) = session.conditional.processed_time
        {
            // A stop requested between updates bypasses normal scoring.
            // Only finish the prefix the primary actually delivered.
            advance_comparison_prefix(comparison, through, true);
        }
        let other = &mut comparison.session;
        for event in comparison.frame_judgements.iter().filter(|e| e.affects_score) {
            other.hit_error_ring.push_at(event.judge, event.delta.0, event.time.0);
        }
        if other.scoring_closed_at.is_some() {
            continue;
        }
        // An integer poll can lag behind the input window by a fraction
        // of a millisecond. If the offset changes in that gap, keep the
        // same window boundary as the recorded delivery allowance.
        let input_closed = session.state == PlayState::Failed
            || (session.replay_player.is_none()
                && accepted_through > passive
                && accepted_through.0 > result_scoring_deadline(other));
        // The primary cursor may already have delivered a graced edge
        // whose comparison tick is still pending. Keep the normal replay
        // cadence until that tick or an explicit exit.
        let awaiting_input = session.state == PlayState::Playing
            && session.replay_player.as_ref().filter(|p| !p.input_grace.is_empty()).is_some_and(
                |p| {
                    let deadline = result_scoring_deadline(other);
                    p.awaiting_input(deadline, true)
                        || comparison
                            .inputs
                            .iter()
                            .any(|edge| edge.passive_before.is_some_and(|at| at.0 <= deadline))
                },
            );
        if other.state == PlayState::Failed
            || (!awaiting_input && result_settled_after_scoring(other, audio_now, input_closed))
        {
            other.scoring_closed_at = Some(comparison_now);
        } else if session.state == PlayState::Failed {
            comparison.interrupted = true;
            other.state = PlayState::Failed;
            other.scoring_closed_at = Some(comparison_now);
        }
    }
}

/// Replay can deliver a completed update and its later repoll together.
/// Settle the earlier prefix first if its last input window already closed.
pub(super) fn settle_before_repoll(
    comparison: &mut RuleComparison,
    through: TimeUs,
    passive: Option<TimeUs>,
) {
    let other = &comparison.session;
    let completed = if other.judge.is_legacy() {
        // An unfinished millisecond cannot close the previous frame. In
        // particular, never split simultaneous strokes into separate polls.
        TimeUs(through.0.saturating_sub(999).div_euclid(1000).saturating_mul(1000))
    } else {
        through
    };
    let at = passive.map_or(completed, |t| t.min(completed));
    if at.0 <= result_scoring_deadline(other) {
        return;
    }
    advance_comparison_prefix(comparison, through, false);
    let other = &mut comparison.session;
    if natural_result_settled(other, at) {
        other.scoring_closed_at.get_or_insert(at);
    }
}

pub(super) fn score(
    session: &mut GameSession,
    now: TimeUs,
    step: &super::conditional::ScoringStep,
    lr2_primary: bool,
    playback: bool,
) {
    let until = session.scoring_closed_at.unwrap_or(now).min(now);
    super::input::replay_post_settlement_inputs(session, until);
    // A conventional gauge can close on an earlier mine or judgement
    // while the live update itself spans several more milliseconds.
    let lr2_limit = if session.state == PlayState::Failed && !lr2_primary {
        // Replay detects a missed note on a fixed 1 ms tick. The original
        // update can have ended later, after another LR2 miss became due.
        let recorded = session
            .replay_player
            .as_ref()
            .and_then(|player| player.kaleid.as_ref())
            .filter(|end| !end.manually_stopped && !end.finished_early)
            .and_then(|end| end.scored_through.filter(|&at| at <= end.ended_at))
            .filter(|&at| {
                super::conditional::next_evaluation(session).is_none_or(|next| at < next)
            });
        recorded.unwrap_or_else(|| {
            session.gauge.current().death_point.map_or(until, |point| point.time.min(until))
        })
    } else {
        until
    };
    let stopped = session.state == PlayState::Failed
        || (!step.end_held
            && session
                .recorded_replay_end()
                .is_some_and(|end| until >= end.scored_through.unwrap_or(end.ended_at)));
    for comparison in &mut session.comparisons {
        if comparison.session.judge.is_legacy() {
            // Deliver the entire replay batch before skipping any quiet gap.
            // Cutting a pending poll at a mine can put a fractional release
            // after the mine even though both belong to that same poll.
            let through = comparison_input_end(comparison, lr2_limit.min(now));
            score_legacy_comparison(comparison, through, step.branch, stopped);
            if lr2_limit > through && comparison.session.scoring_closed_at.is_none() {
                poll_legacy_tail(comparison, lr2_limit);
            }
        } else if lr2_primary {
            // A hold tick can empty the gauge between integer polls. LR2
            // still completes the closing poll, including its earlier edges.
            if let Some(poll) = session.conditional.processed_time {
                advance_comparison_prefix(comparison, poll, stopped);
            }
        } else {
            score_comparison_at(comparison, until);
        }
        if !playback {
            comparison.frame_judgements.clear();
        }
    }
}

fn comparison_input_end(comparison: &RuleComparison, through: TimeUs) -> TimeUs {
    comparison
        .inputs
        .iter()
        .map(|edge| edge.delivery_time())
        .chain(comparison.session.conditional.processed_time)
        .fold(through, TimeUs::max)
}

/// An LR2 poll includes every stroke through the last fraction it saw.
/// A conventional comparison can settle at that exact fraction. Only a
/// stop forces an unfinished LR2 comparison poll to run early.
fn advance_comparison_prefix(comparison: &mut RuleComparison, through: TimeUs, stopped: bool) {
    let other = &comparison.session;
    if other.scoring_closed_at.is_some()
        || (comparison.inputs.is_empty()
            && other.conditional.processed_time.is_some_and(|t| t >= through))
    {
        return;
    }
    let end = comparison_input_end(comparison, through);
    let flush = stopped || !other.judge.is_legacy();
    advance_queued_comparison(comparison, end, flush.then_some(end));
}

/// Deliver a batch from the LR2 clock or the already settled primary's
/// presentation clock on the comparison's own scoring cadence.
fn advance_queued_comparison(comparison: &mut RuleComparison, now: TimeUs, cutoff: Option<TimeUs>) {
    if comparison.session.scoring_closed_at.is_some() {
        return;
    }
    let replay = comparison.session.replay_player.as_ref();
    let until = if replay.is_some() {
        // Presentation may have drained edges beyond the recorded stop.
        if let Some(end) = cutoff {
            comparison.inputs.retain(|edge| edge.delivery_time() <= end);
        }
        now
    } else {
        comparison_input_end(comparison, now)
    };
    if comparison.session.judge.is_legacy() {
        return score_legacy_comparison(
            comparison,
            until,
            None,
            cutoff.is_some_and(|end| until >= end),
        );
    }
    if let Some(player) = replay.filter(|_| !super::input::uses_ordered_inputs(&comparison.session))
    {
        return score_comparison_ticks(
            comparison,
            player.scoring_times_through(until, cutoff),
            false,
        );
    }
    // A batch from LR2 can span a miss followed by a potion or mine. Keep
    // the same millisecond cadence even on ordered charts. The final
    // fraction belongs to the current branch and must be scored here.
    let first = comparison
        .session
        .conditional
        .processed_time
        .map_or(0, |last| (last.0.div_euclid(1000) + 1).saturating_mul(1000).max(0));
    let ticks = (first..until.0).step_by(1000).map(TimeUs).chain(std::iter::once(until));
    score_comparison_ticks(comparison, ticks, false);
}

fn score_comparison_ticks(
    comparison: &mut RuleComparison,
    ticks: impl Iterator<Item = TimeUs>,
    finishing: bool,
) {
    // A batch can lead the next replay tick. Keep later edges for that tick.
    comparison.inputs.sort_by_key(crate::replay::TimedInput::order);
    let mut pending = std::mem::take(&mut comparison.inputs).into_iter().peekable();
    for tick in ticks {
        // A frame may end at a fractional stroke. Finish passage at that
        // instant even when a later potion is already due in this batch.
        loop {
            let mut at = pending.peek().map_or(tick, |edge| edge.delivery_time().min(tick));
            if finishing {
                at = next_tail_tick(&mut comparison.session, at);
            }
            while let Some(edge) = pending.next_if(|edge| edge.delivery_time() <= at) {
                comparison.inputs.push(edge);
            }
            score_comparison_at(comparison, at);
            if comparison.session.scoring_closed_at.is_some() {
                return;
            }
            if at == tick {
                break;
            }
        }
    }
    comparison.inputs.extend(pending);
}

/// On early exit the gap to the next discrete event may span a long STOP.
/// Score one hold period at a time until the entire cycle repeats.
fn next_tail_tick(other: &mut GameSession, next: TimeUs) -> TimeUs {
    use crate::judge::hold::INTERVAL_US;
    let Some(from) = other.last_hcn_gauge_at else { return next };
    let before = TimeUs(next.0.saturating_sub(1000));
    if other.conditional.processed_time != Some(from)
        || before.0.saturating_sub(from.0) < 2 * INTERVAL_US
    {
        return next;
    }
    if super::hcn::skip_repeating_holds(other, from, before) {
        other.conditional.processed_time = other.last_hcn_gauge_at;
        next
    } else {
        TimeUs(from.0.div_euclid(1000) * 1000 + INTERVAL_US)
    }
}

fn score_legacy_comparison(
    comparison: &mut RuleComparison,
    now: TimeUs,
    branch: Option<TimeUs>,
    final_poll: bool,
) {
    use super::legacy_poll::{legacy_replay_now, process_legacy_timed_inputs};
    let other = &mut comparison.session;
    if other.scoring_closed_at.is_some() || other.state == PlayState::Failed || now.0 < 0 {
        return;
    }
    // The primary owns the replay cursor and the stop boundary. A branch
    // or stop finishes the current poll even when it falls between ticks.
    other.conditional.legacy_poll_through = branch.is_some() || final_poll;
    other.conditional.legacy_poll_branch = branch;
    // A live update inside a millisecond is not recorded by the primary.
    // Wait for the same complete poll in live play and in the replay.
    let through = legacy_replay_now(other, now, usize::MAX);
    let inputs = comparison.inputs.extract_if(.., |edge| edge.delivery_time() <= through).collect();
    // Empty polls matter for mines, misses, held notes and gauge failure.
    comparison.frame_judgements.extend(process_legacy_timed_inputs(other, inputs, now));
    other.conditional.legacy_poll_through = false;
    other.conditional.legacy_poll_branch = None;
    clear_silent_effects(other);
}

fn score_comparison_at(comparison: &mut RuleComparison, now: TimeUs) {
    let other = &mut comparison.session;
    if other.scoring_closed_at.is_some() || other.state == PlayState::Failed {
        return;
    }
    let inputs = std::mem::take(&mut comparison.inputs);
    let events = super::input::apply_timed_inputs(other, inputs, now);
    comparison.frame_judgements.extend(events);
    if other.state == PlayState::Playing {
        score_passage(other, now, false, &mut |events| comparison.frame_judgements.extend(events));
    }
    if let Some(player) = &mut other.replay_player {
        // A fractional stroke can advance processed_time and settle the
        // comparison without shifting subsequent whole replay ticks.
        let tick = now.0.div_euclid(1000).saturating_mul(1000);
        player.complete_scoring_tick(TimeUs(tick));
    }
    if other.state == PlayState::Failed {
        // A branch later in this same update must not replace the chart
        // and denominator of a comparison whose gauge already ran out.
        other.scoring_closed_at.get_or_insert(now);
    }
    clear_silent_effects(other);
}

/// A lane can settle at most one expired head or inline mine per poll.
fn legacy_progress(session: &GameSession) -> (usize, [usize; LANE_COUNT]) {
    (
        session.judge.core.judged_notes.len(),
        session.judge.core.lanes.each_ref().map(|lane| lane.next_mine_index),
    )
}

/// After an early exit a held CN can still be active on LR2 alone. A
/// reflection can also leave a head unreachable. Neither requires polling
/// an entire STOP. Poll a full late window after each chart event and keep
/// polling while backlogged heads, mines or hold timers can still advance.
fn poll_legacy_tail(comparison: &mut RuleComparison, until: TimeUs) {
    let other = &comparison.session;
    let mut at = other.conditional.processed_time.unwrap_or_default();
    let windows = other.judge.core.window_set;
    let margin = windows
        .result_settle_margin_us()
        .max(windows.long_note_release_margin_us)
        .max(windows.long_scratch_release_margin_us)
        .saturating_add(1000);
    let chart = &other.chart;
    let mut points = chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|note| note.kind != NoteKind::Invisible)
        .map(|note| note.time)
        .chain(chart.long_notes.iter().map(|pair| pair.end_time))
        .chain(chart.metadata.free_zones.iter().map(|zone| zone.end_time))
        .chain(other.timing_map.bpm_reflections().iter().map(|p| p.time))
        .chain(comparison.inputs.iter().map(|edge| edge.delivery_time()))
        .filter(|&time| time > at && time <= until)
        .collect::<Vec<_>>();
    points.sort_unstable();
    let mut points = points.into_iter().peekable();
    let mut quiet = false;
    loop {
        let other = &mut comparison.session;
        let before = legacy_progress(other);
        let next = if quiet {
            // A drain can close play before the next note. Keep polling each
            // crossing until the gauges repeat a complete cycle.
            let mut due = points.peek().copied().unwrap_or(until);
            let before_event = TimeUs(due.0.div_euclid(1000) * 1000 - 1000);
            if !super::hcn::skip_repeating_holds(other, at, before_event) {
                due = super::hcn::next_legacy_hold_boundary(other, at, due);
            }
            // The event can take effect in its own millisecond or the next.
            let tick = (due.0.div_euclid(1000) * 1000).max(at.0.saturating_add(1000));
            other.conditional.processed_time = Some(TimeUs(tick - 1000));
            TimeUs(tick).min(until)
        } else {
            TimeUs(at.0.saturating_add(margin)).min(until)
        };
        score_legacy_comparison(comparison, next, None, true);
        let other = &comparison.session;
        if next >= until || other.state == PlayState::Failed {
            return;
        }
        at = other.conditional.processed_time.unwrap_or(next);
        quiet = legacy_progress(other) == before;
        while points.next_if(|&point| point <= at).is_some() {
            quiet = false;
        }
    }
}

pub(super) fn has_pending_mines(session: &GameSession) -> bool {
    session.comparison_only
        && session.judge.is_legacy()
        && session.judge.has_mines(&session.chart)
        && session.judge.next_legacy_mine_time(&session.chart).is_some()
}

fn settle_comparison_after_finish(comparison: &mut RuleComparison, audio_now: TimeUs) {
    // An explicit exit between ticks must include already delivered
    // inputs, even after the primary's own scoring window closed.
    if !comparison.inputs.is_empty() {
        let through = comparison.session.conditional.processed_time.unwrap_or_default();
        advance_comparison_prefix(comparison, through, true);
    }
    let other = &mut comparison.session;
    if other.state == PlayState::Failed || natural_result_settled(other, audio_now) {
        return;
    }
    // No further input can arrive. Resolve remaining misses and held tails on
    // the chosen branch, using this rule's windows at the end of the chart.
    super::conditional::finalize_defaults(&other.chart, &mut other.conditional, audio_now);
    let mut until = other
        .conditional
        .processed_time
        .unwrap_or_default()
        .max(other.judge.result_end_time(&other.chart));
    loop {
        sync_judge_windows(other, until);
        let deadline = TimeUs(result_scoring_deadline(other).saturating_add(1));
        if until >= deadline {
            break;
        }
        until = deadline;
    }
    if other.judge.is_legacy() {
        // A fractional deadline needs the first integer poll past it.
        until = TimeUs(until.0.saturating_add(999).div_euclid(1000) * 1000);
        poll_legacy_tail(comparison, until);
        // Only one expired head per lane passes on each poll. A mine
        // advances its cursor without adding a judgement. Require progress
        // so a reflected clock or a capped lane cannot loop forever.
        while comparison.session.state != PlayState::Failed
            && (!comparison.session.judge.is_exhausted(&comparison.session.chart)
                || has_pending_mines(&comparison.session))
        {
            let before = legacy_progress(&comparison.session);
            until = TimeUs(until.0.saturating_add(1000));
            score_legacy_comparison(comparison, until, None, true);
            if legacy_progress(&comparison.session) == before {
                break;
            }
        }
    } else {
        // Poll the ticks containing a miss, hold boundary, mine or potion.
        // A single jump could apply a later recovery before an earlier miss.
        let start = other.conditional.processed_time.unwrap_or(TimeUs(-1));
        let mut ticks = Vec::new();
        other.judge.append_passage_boundaries(&other.chart, start, until, &mut ticks);
        ticks.extend(
            other.chart.long_notes.iter().flat_map(|pair| [pair.start_time, pair.end_time]),
        );
        ticks.extend(other.timing_map.bpm_reflections().iter().map(|p| p.time));
        for tick in &mut ticks {
            tick.0 = tick.0.saturating_add(999).div_euclid(1000) * 1000;
        }
        // Mines run before the HLN body on the same tick. Finish all body
        // ticks through the preceding millisecond first, as in normal play.
        if other.judge.has_hln_after(&other.chart, start) {
            for i in 0..ticks.len() {
                ticks.push(TimeUs(ticks[i].0.saturating_sub(1000)));
            }
        }
        ticks.retain(|t| *t > start && *t < until);
        ticks.sort_unstable();
        ticks.dedup();
        ticks.push(until);
        score_comparison_ticks(comparison, ticks.into_iter(), true);
    }
    let other = &mut comparison.session;
    if other.state != PlayState::Failed {
        other.state = if !other.judge.is_exhausted(&other.chart) {
            // A reflected clock can leave a head unreachable on either rule.
            // A partial score must never qualify for a full combo or MAX.
            other.gauge.set_initial_value(0.0);
            PlayState::Failed
        } else {
            PlayState::Finished
        };
    }
    other.scoring_closed_at.get_or_insert(
        audio_now.max(TimeUs(until.0.saturating_add(other.input_scoring_delay_us()))),
    );
}
