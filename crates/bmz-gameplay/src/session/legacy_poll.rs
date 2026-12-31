//! LR2 on OpenLR2's polling clock: the millisecond poll loop, shared by the
//! primary session, comparison rules and the G-BATTLE opponent.

use super::frame::{
    apply_battle_opponent_outcome, opponent_gauge_failed, opponent_reflected_time,
    sync_opponent_judge_windows,
};
use super::hcn::{
    apply_legacy_battle_opponent_hcn_gauge, apply_legacy_battle_opponent_hcn_gauge_lane,
    apply_legacy_hcn_gauge, apply_legacy_hcn_gauge_lane, settle_legacy_lane_integration,
    stamp_new_legacy_timer, update_battle_opponent_hcn,
};
use super::input::{
    evaluate_session_input, project_replay_input_in, record_human_edge, update_recent_inputs,
};
use super::judgement::push_skin_runtime_event;
use super::*;
use crate::replay::TimedInput;

#[cfg(test)]
std::thread_local! {
    pub(super) static LEGACY_POLL_COUNT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A player that LR2 polls on OpenLR2's millisecond clock: the primary
/// session and the G-BATTLE opponent judge the same edges the same way.
pub(super) trait LegacyPolling {
    type Event;
    fn conditional(&self) -> &super::conditional::ConditionalRuntime;
    fn conditional_mut(&mut self) -> &mut super::conditional::ConditionalRuntime;
    /// Whether the next millisecond is still polled.
    fn legacy_playing(&self) -> bool;
    /// The key mode of the chart being polled.
    fn legacy_key_mode(&self) -> LayoutKeyMode;
    /// The earliest branch evaluation not made yet.
    fn next_legacy_evaluation(&self) -> Option<TimeUs>;
    /// Whether the input stream has to be grouped into complete milliseconds.
    fn wait_for_poll_edges(&self) -> bool;
    /// A comparison already received each stroke in the primary's delivery order.
    fn follows_primary(&self) -> bool {
        false
    }
    /// The time a stopped or explicitly finished replay was scored through.
    fn legacy_replay_end(&self) -> Option<TimeUs>;
    fn start_legacy_polls(&mut self);
    fn sync_legacy_windows(&mut self, time: TimeUs);
    fn lane_held(&self, lane: Lane) -> bool;
    /// When the lane's key went down, if it is down.
    fn lane_keyon(&self, lane: Lane) -> Option<TimeUs>;
    /// Updates the lane's HCN timer at an input's time, with the key state that input leaves.
    fn update_legacy_lane_timer(&mut self, lane: Lane, time: TimeUs, keyon: Option<TimeUs>);
    /// Projects the replay edges of a poll onto the chart's lanes (7to9), in order, before any lane is
    /// judged. The projection sees the judge as the poll starts.
    fn project_legacy_edges(&mut self, group: &[TimedInput]) -> Vec<TimedInput> {
        group.to_vec()
    }
    /// Updates the key state with an edge of this poll.
    fn take_legacy_edge(&mut self, timed: TimedInput, now: TimeUs) -> InputEvent;
    /// Presents an edge the poll does not judge.
    fn present_legacy_edge(&mut self, input: InputEvent);
    /// Lets an edge the poll does not judge move the hold state of the long notes.
    fn hold_legacy_edge(&mut self, input: InputEvent) -> Vec<Self::Event>;
    /// Judges an edge. An AUTO edge names the note it plays.
    fn judge_legacy_edge(
        &mut self,
        input: InputEvent,
        auto_note: Option<NoteId>,
    ) -> Vec<Self::Event>;
    fn poll_legacy_lane(&mut self, lane: Lane, time: TimeUs) -> Vec<Self::Event>;
    /// Integrates the holds up to `time`: HCN's gauge and HLN's progress.
    fn integrate_legacy_holds(&mut self, time: TimeUs) -> Vec<Self::Event>;
    /// Integrates the holds up to the time of an edge, before it is judged.
    fn integrate_legacy_edge(&mut self, input: InputEvent) -> Vec<Self::Event>;
    /// Passes the lane's potions with the key state after this poll's inputs.
    fn pass_legacy_potions(&mut self, lane: Lane, time: TimeUs) -> Vec<Self::Event>;
    /// Ends the FREE ZONEs and updates the HCN timers at the end of a poll.
    fn settle_legacy_poll(&mut self, time: TimeUs) -> Vec<Self::Event>;
    /// Ends the poll of `time`: play closes at the poll that empties a gauge, whatever emptied it.
    fn finish_legacy_poll(&mut self, time: TimeUs);
}

/// Number successive late batches without moving them into the next millisecond.
pub(super) fn next_repoll_boundary(polled: TimeUs, previous: Option<TimeUs>) -> TimeUs {
    let Some(last) = previous.filter(|last| last.0.div_euclid(1000) == polled.0.div_euclid(1000))
    else {
        return polled;
    };
    TimeUs(last.0.saturating_add(1).min(polled.0.saturating_add(999)))
}

/// LR2 on OpenLR2's polling clock: every lane is polled each integer
/// millisecond, scratch first, and each lane's judgements and mines reach the
/// gauge in that order. Mines share the lane cursor with notes.
///
/// An edge is polled at its own millisecond. One that arrives after that
/// millisecond was already polled is polled again at the last processed
/// millisecond, as OpenLR2 does on its next loop. Each update that does this
/// is a poll of its own, and `applied_after` records its boundary: a time in
/// that millisecond that counts its repolls, the same for every edge of the
/// update. A replay keeps
/// the recorded boundaries and polls a millisecond only once all its edges
/// are due, so it judges the same way however its updates are split.
///
/// AUTO is not an input that arrives late: it presses a note at the first
/// poll at or after the note's time (`legacy_auto_until`), never repolls,
/// so it judges the same way however the updates are split too.
pub(super) fn process_legacy_timed_inputs<P: LegacyPolling>(
    player: &mut P,
    mut inputs: Vec<TimedInput>,
    now: TimeUs,
) -> Vec<P::Event> {
    let ms_of = |time: TimeUs| time.0.div_euclid(1000) * 1000;
    let through = player.conditional().legacy_poll_through;
    // The last polled millisecond. A viewer seek leaves the processed time
    // just before the seek position (999.999 ms for 1000 ms, 1000.499 ms for
    // 1000.5 ms). The polls stay on integer milliseconds and start at the
    // millisecond of the seek position, so the one before it counts as polled.
    let previous = player
        .conditional()
        .processed_time
        .filter(|at| at.0 >= 0)
        .map(|at| if at.0 % 1000 == 0 { at } else { TimeUs(ms_of(TimeUs(at.0 + 1)) - 1000) });
    if let Some(at) = previous {
        // The boundaries of a millisecond count its repolls: the first update
        // that repolls it records the millisecond itself, each later one the
        // next microsecond. The update's own time is not used, since the
        // scoring time can stay at or reach the end of the millisecond over
        // several updates (a negative input offset holds it there).
        let boundary = next_repoll_boundary(at, player.conditional().legacy_last_boundary);
        // The latest branch evaluation in the polled millisecond. A replay edge at or after
        // it, with no recorded boundary, is polled again here: the replay was recorded without
        // the repoll boundary, or comes from elsewhere, and nothing else polls it.
        let evaluated_at = player
            .conditional()
            .decisions
            .iter()
            .map(|decision| decision.time)
            .filter(|time| ms_of(*time) == at.0)
            .max();
        let mut recorded = false;
        for timed in &mut inputs {
            // AUTO never arrives late, except in the step before a branch
            // evaluation: its notes up to the evaluation belong to the
            // millisecond that may already be polled, so that millisecond is
            // polled again for them. An update split anywhere then judges them
            // as one that is not.
            let repolled = match timed.input.source {
                // A comparison already has the primary's delivery boundary.
                InputSource::Human
                    if player.wait_for_poll_edges() && timed.applied_after.is_some() =>
                {
                    false
                }
                InputSource::Replay => {
                    timed.applied_after.is_none()
                        && evaluated_at.is_some_and(|time| timed.input.time >= time)
                }
                InputSource::Auto => through,
                _ => true,
            };
            if repolled && ms_of(timed.poll_due) <= at.0 {
                timed.applied_after = Some(boundary);
                recorded = true;
            }
        }
        if recorded {
            player.conditional_mut().legacy_last_boundary = Some(boundary);
        }
    }
    // Translating a late stroke to a still-open poll can remove its
    // applied_after. Sorting it again could overtake an earlier delivery.
    if !player.follows_primary() {
        inputs.sort_by_key(TimedInput::order);
    }
    let last_tick = legacy_last_tick(player, now);
    let last_ms = ms_of(TimeUs(last_tick));
    let repoll_previous = previous.is_some_and(|at| {
        inputs.iter().any(|timed| timed.applied_after.is_some_and(|b| ms_of(b) == at.0))
    });
    let mut tick = match previous {
        Some(at) if repoll_previous => at.0,
        Some(at) => match at.0.checked_add(1000) {
            Some(next) => next,
            None => return Vec::new(),
        },
        None => 0,
    };
    let mut pending: std::collections::VecDeque<_> = inputs.into();
    let mut events = Vec::new();
    player.start_legacy_polls();
    // The potions of the evaluation's millisecond that waited for the branch pass before a later
    // millisecond is polled, whether or not another lane repolls it. A step that ends before the
    // next evaluation passes them only when that evaluation is in a later millisecond: one in the
    // same millisecond still takes this millisecond's inputs after it.
    let next_branch_later = through
        && player.conditional().legacy_poll_branch.is_some_and(|branch| {
            player
                .conditional()
                .legacy_potion_settle
                .is_some_and(|settle| ms_of(branch) != settle.0)
        });
    if let Some(settle) = player.conditional().legacy_potion_settle
        && previous.is_some_and(|at| at.0 >= settle.0)
        && !repoll_previous
        && (tick <= last_tick || next_branch_later)
        && player.legacy_playing()
    {
        player.sync_legacy_windows(settle);
        settle_branch_potions(player, settle, &mut events);
        player.conditional_mut().legacy_potion_settle = None;
    }
    while tick <= last_tick && player.legacy_playing() {
        #[cfg(test)]
        LEGACY_POLL_COUNT.set(LEGACY_POLL_COUNT.get() + 1);
        let time = TimeUs(tick);
        player.sync_legacy_windows(time);
        if previous.is_none_or(|at| tick > at.0) {
            let group = take_legacy_poll(&mut pending, |timed| {
                timed.applied_after.is_none()
                    && if timed.input.source == InputSource::Auto {
                        timed.poll_due.0 <= tick
                            || (through && tick == last_ms && timed.poll_due <= now)
                    } else {
                        ms_of(timed.poll_due) <= tick
                    }
            });
            legacy_poll(player, &group, time, now, &mut events);
        }
        // Each recorded boundary of this millisecond is one more poll, unless
        // the poll before it closed play.
        while player.legacy_playing()
            && let Some((boundary, batch)) = pending
                .iter()
                .filter_map(|timed| timed.applied_after.map(|b| (b, timed.late_batch)))
                .filter(|&(b, _)| ms_of(b) <= tick)
                .min()
        {
            let group = take_legacy_poll(&mut pending, |timed| {
                timed.applied_after == Some(boundary) && timed.late_batch == batch
            });
            if player.follows_primary() {
                player.conditional_mut().legacy_last_boundary = Some(boundary);
            }
            legacy_poll(player, &group, time, now, &mut events);
        }
        player.conditional_mut().processed_time = Some(time);
        let Some(next) = tick.checked_add(1000) else { break };
        tick = next;
    }
    events
}

/// The time up to which an LR2 replay delivers its edges in this update:
/// the edges of the milliseconds it polls now.
///
/// A replay without a recorded position (`input_limit` is `usize::MAX`) stops before the branch
/// evaluation, as the main session and a G-BATTLE opponent both do.
pub(super) fn legacy_replay_now<P: LegacyPolling>(
    player: &P,
    now: TimeUs,
    input_limit: usize,
) -> TimeUs {
    match legacy_last_tick(player, now) {
        tick if tick < 0 => TimeUs(i64::MIN),
        // A replay without a recorded position stops before the evaluation.
        tick if through_branch(player) && input_limit == usize::MAX => {
            TimeUs(tick.saturating_add(999)).min(now)
        }
        // At the recorded end the replay holds every edge of the last
        // millisecond, its repolls included.
        tick if legacy_replay_end_reached(player, now) || through_branch(player) => {
            TimeUs(tick.saturating_add(999))
        }
        tick => TimeUs(tick.saturating_add(999)).min(now),
    }
}

/// The time up to which AUTO presses in an LR2 update: the last
/// millisecond it polls. A note between two whole milliseconds is pressed at
/// the next one, so which update reaches it does not matter.
pub(super) fn legacy_auto_until<P: LegacyPolling>(player: &P, now: TimeUs) -> TimeUs {
    // Before a branch evaluation AUTO presses the notes up to it at the last
    // poll, the millisecond that holds the evaluation.
    if through_branch(player) {
        return now;
    }
    TimeUs(legacy_last_tick(player, now).div_euclid(1000) * 1000)
}

/// Whether an LR2 update comes before the first poll (0 ms). Nothing is
/// taken from the inputs then: the edges that arrive with a negative scoring
/// time stay pending and are polled at 0 ms, the way OpenLR2's first loop
/// reads the key state at that point.
pub(super) fn legacy_before_first_poll<P: LegacyPolling>(player: &P, now: TimeUs) -> bool {
    legacy_last_tick(player, now) < 0
}

/// The last millisecond an LR2 update polls. A full replay or comparison polls a
/// millisecond only once every edge recorded in it is due, or once it reaches
/// the recorded end, where every edge of that millisecond was recorded.
fn legacy_last_tick<P: LegacyPolling>(player: &P, now: TimeUs) -> i64 {
    if player.wait_for_poll_edges() {
        if legacy_replay_end_reached(player, now) || through_branch(player) {
            now.0.div_euclid(1000) * 1000
        } else {
            (now.0 - 999).div_euclid(1000) * 1000
        }
    } else {
        now.0
    }
}

/// Whether this update is the step before a branch evaluation, which polls
/// through the millisecond of the evaluation.
fn through_branch<P: LegacyPolling>(player: &P) -> bool {
    player.conditional().legacy_poll_through
}

/// Whether a stopped or explicitly finished replay has reached the time it
/// was scored through.
fn legacy_replay_end_reached<P: LegacyPolling>(player: &P, now: TimeUs) -> bool {
    !player.conditional().legacy_end_held
        && player.legacy_replay_end().is_some_and(|end| now >= end)
}

/// Removes the edges of one poll from `pending`, in order.
fn take_legacy_poll(
    pending: &mut std::collections::VecDeque<TimedInput>,
    mut take: impl FnMut(&TimedInput) -> bool,
) -> Vec<TimedInput> {
    let mut group = Vec::new();
    pending.retain(|timed| {
        let taken = take(timed);
        if taken {
            group.push(*timed);
        }
        !taken
    });
    group
}

/// The potions of millisecond `time` that waited for a branch evaluation, on every lane in the
/// poll's order, with the keys as they are: no input is applied.
fn settle_branch_potions<P: LegacyPolling>(
    player: &mut P,
    time: TimeUs,
    events: &mut Vec<P::Event>,
) {
    let extra = player.legacy_key_mode().legacy_extra_lanes();
    for lane in crate::judge::engine::LEGACY_LANE_ORDER.iter().chain(extra).copied() {
        events.extend(player.pass_legacy_potions(lane, time));
    }
}

/// One OpenLR2 loop over all lanes at `time` with the edges of this poll.
fn legacy_poll<P: LegacyPolling>(
    player: &mut P,
    group: &[TimedInput],
    time: TimeUs,
    now: TimeUs,
    events: &mut Vec<P::Event>,
) {
    // Another evaluation of this millisecond has not been made yet, in this update or a later
    // one: a re-poll before it takes its inputs but leaves the held-back potions for the poll
    // after the last evaluation, which may still release the key.
    let hold_potions = player.conditional().legacy_potion_settle == Some(time)
        && player
            .next_legacy_evaluation()
            .is_some_and(|next| next.0.div_euclid(1000) * 1000 == time.0);
    if !hold_potions && player.conditional().legacy_potion_settle == Some(time) {
        // This poll of the millisecond offers its potions on every lane.
        player.conditional_mut().legacy_potion_settle = None;
    }
    let projected = player.project_legacy_edges(group);
    let group = &projected[..];
    player.conditional_mut().legacy_polling = true;
    events.extend(player.integrate_legacy_holds(time));
    // OpenLR2 has the sixteen lanes of beat. The lanes of a keyboard mode come after them in
    // their own order, with or without an input: a miss or a mine on them is due all the same.
    let extra = player.legacy_key_mode().legacy_extra_lanes();
    // An edge on a lane the mode does not have (a replay of another mode) keeps the poll over
    // every lane after the sixteen, as it always did.
    let stray = group.iter().any(|timed| {
        timed.input.lane.index() >= bmz_core::lane::LEGACY_LANE_COUNT
            && !extra.contains(&timed.input.lane)
    });
    let extra = if stray { &Lane::ALL[bmz_core::lane::LEGACY_LANE_COUNT..] } else { extra };
    for lane in crate::judge::engine::LEGACY_LANE_ORDER.iter().chain(extra).copied() {
        let edges: Vec<_> = group
            .iter()
            .filter(|timed| timed.input.lane == lane)
            .map(|timed| {
                let input = player.take_legacy_edge(*timed, now);
                (input, player.lane_keyon(lane), timed.auto_note)
            })
            .collect();
        let keyon_after: Vec<_> = edges.iter().map(|edge| edge.1).collect();
        let auto_notes: Vec<_> = edges.iter().map(|edge| edge.2).collect();
        let edges: Vec<InputEvent> = edges.into_iter().map(|edge| edge.0).collect();
        // The merge is the turntable's; AUTO presses each note of the poll.
        let judged: Vec<_> = if matches!(lane, Lane::Scratch | Lane::Scratch2) {
            let turntable: Vec<_> =
                (0..edges.len()).filter(|&i| edges[i].source != InputSource::Auto).collect();
            let turntable_edges: Vec<_> = turntable.iter().map(|&i| edges[i]).collect();
            let merged: Vec<usize> = legacy_scratch_edges(&turntable_edges, player.lane_held(lane))
                .into_iter()
                .map(|index| turntable[index])
                .collect();
            let mut judged: Vec<usize> =
                (0..edges.len()).filter(|&i| edges[i].source == InputSource::Auto).collect();
            judged.extend(merged);
            judged
        } else {
            (0..edges.len()).collect()
        };
        // The edges that are not judged still change the key's hold. The poll applies them in
        // order with the judged ones.
        // (An AUTO edge of the lane keeps its place before the turntable's.)
        let order: Vec<usize> = if edges.iter().any(|edge| edge.source == InputSource::Auto) {
            let mut order = judged.clone();
            order.extend((0..edges.len()).filter(|index| !judged.contains(index)));
            order
        } else {
            (0..edges.len()).collect()
        };
        // LR2 applies each judgement and mine to the gauge as its lane is
        // polled; the order matters at the gauge limits.
        for &index in &order {
            if !judged.contains(&index) {
                // Keep merged scratch edges in sequence with the judged press. A later release
                // must not close the previous direction's key log entry before that press.
                player.present_legacy_edge(edges[index]);
                events.extend(player.integrate_legacy_edge(edges[index]));
                events.extend(player.hold_legacy_edge(edges[index]));
                continue;
            }
            // Up to the input's time the holds run on the key state before it; then the input
            // changes the key state, and the timer follows it before the input is judged.
            events.extend(player.integrate_legacy_edge(edges[index]));
            player.update_legacy_lane_timer(lane, edges[index].time, keyon_after[index]);
            events.extend(player.judge_legacy_edge(edges[index], auto_notes[index]));
        }
        if judged.is_empty() {
            events.extend(player.poll_legacy_lane(lane, time));
        }
        if !hold_potions {
            events.extend(player.pass_legacy_potions(lane, time));
        }
    }
    events.extend(player.settle_legacy_poll(time));
    // LR2 checks gauge failure only after polling all lanes, so a gauge that
    // fails mid-poll still lets the remaining lanes (and any BAD recursion) be
    // judged and scored; the loop stops before the next poll.
    player.conditional_mut().legacy_polling = false;
    player.finish_legacy_poll(time);
}

impl LegacyPolling for GameSession {
    type Event = JudgementEvent;
    fn conditional(&self) -> &super::conditional::ConditionalRuntime {
        &self.conditional
    }
    fn conditional_mut(&mut self) -> &mut super::conditional::ConditionalRuntime {
        &mut self.conditional
    }
    fn legacy_key_mode(&self) -> LayoutKeyMode {
        self.chart.layout_key_mode()
    }
    fn next_legacy_evaluation(&self) -> Option<TimeUs> {
        super::conditional::next_evaluation_for(&self.chart, &self.conditional)
    }
    fn legacy_playing(&self) -> bool {
        self.state == PlayState::Playing && !self.play_end_reached()
    }
    fn wait_for_poll_edges(&self) -> bool {
        self.comparison_only || (self.replay_player.is_some() && self.replay_lane_mask.is_none())
    }
    fn follows_primary(&self) -> bool {
        self.comparison_only
    }
    fn legacy_replay_end(&self) -> Option<TimeUs> {
        self.recorded_replay_end().map(|end| end.scored_through.unwrap_or(end.ended_at))
    }
    fn start_legacy_polls(&mut self) {
        self.judge.set_legacy_inline_mines(true);
        // OpenLR2 counts the notes of each player apart.
        self.judge.set_legacy_second_player_lanes(self.display_only_lane_mask);
        // OpenLR2's `totalnotes` is what loading counted: the first player's count is kept
        // (the display-only lanes are not counted again). A dynamic #CONDITIONAL chart counts
        // the lanes of the branch it chose.
        let keeps_loaded_count = self.display_only_lane_mask.iter().any(|&second| second)
            && self.chart.metadata.conditional.is_none();
        self.judge.set_legacy_scored_cap(keeps_loaded_count.then_some(self.scored_total_notes));
        // The AUTO lanes are judged apart from the manual ones.
        self.judge.core.auto_lanes = std::array::from_fn(|i| {
            self.autoplay.as_ref().is_some_and(|auto| auto.is_lane_enabled(Lane::ALL[i]))
        });
    }
    fn sync_legacy_windows(&mut self, time: TimeUs) {
        super::frame::sync_judge_windows(self, time);
    }
    fn lane_held(&self, lane: Lane) -> bool {
        self.scoring_held(lane.index())
    }
    fn lane_keyon(&self, lane: Lane) -> Option<TimeUs> {
        self.scoring_keyon(lane.index())
    }
    fn update_legacy_lane_timer(&mut self, lane: Lane, time: TimeUs, keyon: Option<TimeUs>) {
        let had = self.lane_hcn_timer[lane.index()].is_some();
        super::hcn::update_hcn_lane_timer(self, lane, time, keyon);
        let has = self.lane_hcn_timer[lane.index()].is_some();
        stamp_new_legacy_timer(&mut self.lane_hcn_gauge_at, lane, had, has, time);
    }
    fn project_legacy_edges(&mut self, group: &[TimedInput]) -> Vec<TimedInput> {
        // Record and forward the same input order. LR2 polls by lane below,
        // but other rules can change combo or gauge on simultaneous edges.
        super::input::queue_comparison_inputs(self, group);
        for &timed in group {
            record_human_edge(self, timed);
        }
        // The projected scratch lanes that are pressed as the poll starts.
        let mut held: [bool; LANE_COUNT] = std::array::from_fn(|i| self.scoring_held(i));
        group
            .iter()
            .map(|timed| {
                let mut timed = *timed;
                if timed.input.source == InputSource::Replay {
                    timed.input = project_replay_input_in(self, timed.input, Some(&mut held));
                }
                timed
            })
            .collect()
    }
    fn take_legacy_edge(&mut self, timed: TimedInput, now: TimeUs) -> InputEvent {
        let input = timed.input;
        if !self.comparison_only {
            update_recent_inputs(self, &[input], now);
        }
        super::input::update_lane_edge(self, input, timed.analog, false);
        if input.source == InputSource::Human
            && let Some(collected_at) = timed.collected_at
        {
            super::latency::judged(collected_at);
        }
        input
    }
    fn present_legacy_edge(&mut self, input: InputEvent) {
        if !self.comparison_only {
            push_skin_runtime_event(self, SkinRuntimeEventKind::Input(input));
        }
    }
    fn hold_legacy_edge(&mut self, input: InputEvent) -> Vec<JudgementEvent> {
        let outcome = self.judge.process_unjudged_hold_edge(&self.chart, input);
        apply_input_outcome(self, input, EvaluatedInput { outcome, skin_press: None })
    }
    fn judge_legacy_edge(
        &mut self,
        input: InputEvent,
        auto_note: Option<NoteId>,
    ) -> Vec<JudgementEvent> {
        let outcome = evaluate_session_input(self, input, auto_note);
        // The display time is that of a non-LR2 input: the later of the stroke and the judged time.
        apply_input_outcome(self, input, outcome)
    }
    fn integrate_legacy_holds(&mut self, time: TimeUs) -> Vec<JudgementEvent> {
        let mut events = apply_legacy_hcn_gauge(self, time);
        if self.state != PlayState::Failed {
            let outcome = self.judge.advance_hln(&self.chart, time);
            events.extend(apply_judge_outcome(self, outcome));
        }
        events
    }
    fn integrate_legacy_edge(&mut self, input: InputEvent) -> Vec<JudgementEvent> {
        apply_legacy_hcn_gauge_lane(self, input.lane, input.time)
    }
    fn pass_legacy_potions(&mut self, lane: Lane, time: TimeUs) -> Vec<JudgementEvent> {
        // An AUTO lane recovers nothing; its potions only pass.
        let held = self.scoring_held(lane.index())
            && !self.autoplay.as_ref().is_some_and(|auto| auto.is_lane_enabled(lane));
        let judge_time = self.timing_map.reflected_judge_time(time);
        // The potions from the next branch evaluation on are the replacing chart's.
        let before = super::conditional::next_evaluation_for(&self.chart, &self.conditional);
        let outcome = self.judge.pass_legacy_potions(&self.chart, lane, judge_time, held, before);
        apply_judge_outcome(self, outcome)
    }
    fn settle_legacy_poll(&mut self, time: TimeUs) -> Vec<JudgementEvent> {
        let outcome = self.judge.settle_legacy_free_zones(&self.chart, time);
        let events = apply_judge_outcome(self, outcome);
        update_hcn_lane_timers(self, time);
        if self.lane_hcn_timer.iter().any(Option::is_some) {
            // A lane an edge integrated past this poll's millisecond keeps its own time.
            self.last_hcn_gauge_at = Some(time);
        }
        settle_legacy_lane_integration(&self.lane_hcn_timer, &mut self.lane_hcn_gauge_at, time);
        events
    }
    fn poll_legacy_lane(&mut self, lane: Lane, time: TimeUs) -> Vec<JudgementEvent> {
        // AUTO's key stays held for its 80 ms key beam and is released at the
        // end of a frame, so its lanes hold no key over a passing mine, as an
        // opponent's AUTO lanes do; otherwise the frame split would decide.
        let auto = self.autoplay.as_ref().is_some_and(|auto| auto.is_lane_enabled(lane));
        let held = self.scoring_held(lane.index()) && !auto;
        let judge_time = if auto { time } else { self.timing_map.reflected_judge_time(time) };
        let outcome = self.judge.process_legacy_lane_poll_at(
            &self.chart,
            lane,
            time,
            judge_time,
            held,
            self.play_keysound_on_miss,
        );
        apply_judge_outcome(self, outcome)
    }
    fn finish_legacy_poll(&mut self, time: TimeUs) {
        let closed_at = self.conditional.legacy_hold_closed_at.take();
        super::judgement::update_failed_state_from_gauge(self);
        if self.state == PlayState::Failed {
            // A hold tick closes at its own time; a judgement or a mine closes at the poll's
            // millisecond. A G-BATTLE opponent is scored through that time, not through the
            // end of the update.
            self.scoring_closed_at.get_or_insert(closed_at.unwrap_or(time));
        }
    }
}

/// The scratch edges OpenLR2 judges in one poll, 0 to 2 of them. Its input layer merges the up
/// and down directions into one key state (`En_input.cpp`): a new press in either direction
/// wins, then a direction still held, then a release. So a release while the other direction is
/// held is no release, and a release and a press in the same poll is the press.
///
/// OpenLR2 does not see the keys between two polls, so a stroke pressed and released inside one
/// poll cannot be told from a separate press then release. The poll judges the last press (a
/// release after it in the same direction does not remove it) and, when no direction is held
/// after all the edges, the last release too: the result of a press poll followed by a repoll
/// that releases. `edges` are this poll's edges in order; `held` is the merged state after them.
fn legacy_scratch_edges(edges: &[InputEvent], held: bool) -> Vec<usize> {
    let last = |kind| edges.iter().rposition(|input| input.kind == kind);
    match (last(InputKind::Press), last(InputKind::Release)) {
        (Some(press), Some(release)) if !held && release > press => vec![press, release],
        (Some(press), _) => vec![press],
        (None, _) if held => Vec::new(),
        (None, release) => release.into_iter().collect(),
    }
}

pub(super) struct LegacyOpponent<'a> {
    pub(super) opponent: &'a mut BattleOpponentSession,
    pub(super) rate: u16,
    /// When the host's play closed: the opponent is scored through that poll, as a replay is
    /// through the time it was scored through.
    pub(super) host_closed_at: Option<TimeUs>,
}

impl LegacyPolling for LegacyOpponent<'_> {
    type Event = DisplayJudgementEvent;
    fn conditional(&self) -> &super::conditional::ConditionalRuntime {
        &self.opponent.conditional
    }
    fn conditional_mut(&mut self) -> &mut super::conditional::ConditionalRuntime {
        &mut self.opponent.conditional
    }
    fn legacy_key_mode(&self) -> LayoutKeyMode {
        self.opponent.chart.layout_key_mode()
    }
    fn next_legacy_evaluation(&self) -> Option<TimeUs> {
        super::conditional::next_evaluation_for(&self.opponent.chart, &self.opponent.conditional)
    }
    fn legacy_playing(&self) -> bool {
        !self.opponent.gauge.current_closes_play_on_zero()
    }
    fn wait_for_poll_edges(&self) -> bool {
        self.opponent.replay_player.is_some()
    }
    fn legacy_replay_end(&self) -> Option<TimeUs> {
        let recorded = self
            .opponent
            .replay_player
            .as_ref()
            .and_then(|replay| replay.kaleid.as_ref())
            .filter(|end| end.manually_stopped || end.finished_early)
            .map(|end| end.scored_through.unwrap_or(end.ended_at));
        match (recorded, self.host_closed_at) {
            (Some(end), Some(closed)) => Some(end.min(closed)),
            (end, closed) => end.or(closed),
        }
    }
    fn start_legacy_polls(&mut self) {
        self.opponent.judge.set_legacy_inline_mines(true);
        let opponent = &mut *self.opponent;
        opponent.judge.core.auto_lanes = std::array::from_fn(|i| {
            opponent.autoplay.as_ref().is_some_and(|auto| auto.is_lane_enabled(Lane::ALL[i]))
        });
    }
    fn sync_legacy_windows(&mut self, time: TimeUs) {
        sync_opponent_judge_windows(self.opponent, time, self.rate);
    }
    fn lane_held(&self, lane: Lane) -> bool {
        self.opponent.lane_key_hold[lane.index()].is_held()
    }
    fn lane_keyon(&self, lane: Lane) -> Option<TimeUs> {
        self.opponent.lane_keyon_started_at[lane.index()]
    }
    fn update_legacy_lane_timer(&mut self, lane: Lane, time: TimeUs, keyon: Option<TimeUs>) {
        let had = self.opponent.lane_hcn_timer[lane.index()].is_some();
        super::hcn::update_battle_opponent_hcn_lane(self.opponent, lane, time, keyon);
        let has = self.opponent.lane_hcn_timer[lane.index()].is_some();
        stamp_new_legacy_timer(&mut self.opponent.lane_hcn_gauge_at, lane, had, has, time);
    }
    fn take_legacy_edge(&mut self, timed: crate::replay::TimedInput, _now: TimeUs) -> InputEvent {
        let input = timed.input;
        let lane = input.lane.index();
        let held = &mut self.opponent.lane_key_hold[lane];
        held.update(input.kind, input.scratch_direction);
        if input.kind == InputKind::Press {
            self.opponent.lane_keyon_started_at[lane] = Some(input.time);
        } else if !held.is_held() {
            self.opponent.lane_keyon_started_at[lane] = None;
        }
        input
    }
    fn present_legacy_edge(&mut self, _input: InputEvent) {}
    fn hold_legacy_edge(&mut self, input: InputEvent) -> Vec<DisplayJudgementEvent> {
        let outcome = self.opponent.judge.process_unjudged_hold_edge(&self.opponent.chart, input);
        apply_battle_opponent_outcome(self.opponent, outcome)
    }
    fn judge_legacy_edge(
        &mut self,
        input: InputEvent,
        auto_note: Option<NoteId>,
    ) -> Vec<DisplayJudgementEvent> {
        let opponent = &mut *self.opponent;
        let judge_time = if input.source == InputSource::Auto {
            input.time
        } else {
            opponent_reflected_time(opponent, input.time).unwrap_or(input.time)
        };
        let (outcome, _) = opponent.judge.process_input_with_auto_note(
            &opponent.chart,
            input,
            judge_time,
            auto_note,
            false,
        );
        apply_battle_opponent_outcome(opponent, outcome)
    }
    fn poll_legacy_lane(&mut self, lane: Lane, time: TimeUs) -> Vec<DisplayJudgementEvent> {
        let opponent = &mut *self.opponent;
        // AUTO presses a note without releasing it, so its lanes hold no key
        // over a passing mine, as `battle_opponent_passes` treats them.
        let auto = opponent.autoplay.as_ref().is_some_and(|auto| auto.is_lane_enabled(lane));
        let held = opponent.lane_key_hold[lane.index()].is_held() && !auto;
        let judge_time =
            if auto { time } else { opponent_reflected_time(opponent, time).unwrap_or(time) };
        let outcome = opponent.judge.process_legacy_lane_poll_at(
            &opponent.chart,
            lane,
            time,
            judge_time,
            held,
            false,
        );
        apply_battle_opponent_outcome(opponent, outcome)
    }
    fn integrate_legacy_holds(&mut self, time: TimeUs) -> Vec<DisplayJudgementEvent> {
        let opponent = &mut *self.opponent;
        let mut events = apply_legacy_battle_opponent_hcn_gauge(opponent, time);
        if !opponent_gauge_failed(opponent) {
            let outcome = opponent.judge.advance_hln(&opponent.chart, time);
            events.extend(apply_battle_opponent_outcome(opponent, outcome));
        }
        events
    }
    fn integrate_legacy_edge(&mut self, input: InputEvent) -> Vec<DisplayJudgementEvent> {
        apply_legacy_battle_opponent_hcn_gauge_lane(self.opponent, input.lane, input.time)
    }
    fn pass_legacy_potions(&mut self, lane: Lane, time: TimeUs) -> Vec<DisplayJudgementEvent> {
        let opponent = &mut *self.opponent;
        let held = opponent.lane_key_hold[lane.index()].is_held()
            && !opponent.autoplay.as_ref().is_some_and(|auto| auto.is_lane_enabled(lane));
        let judge_time = opponent_reflected_time(opponent, time).unwrap_or(time);
        let before =
            super::conditional::next_evaluation_for(&opponent.chart, &opponent.conditional);
        let outcome =
            opponent.judge.pass_legacy_potions(&opponent.chart, lane, judge_time, held, before);
        apply_battle_opponent_outcome(opponent, outcome)
    }
    fn settle_legacy_poll(&mut self, time: TimeUs) -> Vec<DisplayJudgementEvent> {
        let opponent = &mut *self.opponent;
        let outcome = opponent.judge.settle_legacy_free_zones(&opponent.chart, time);
        let events = apply_battle_opponent_outcome(opponent, outcome);
        // A lane an edge integrated past this poll's millisecond keeps its own time.
        update_battle_opponent_hcn(opponent, time);
        settle_legacy_lane_integration(
            &opponent.lane_hcn_timer,
            &mut opponent.lane_hcn_gauge_at,
            time,
        );
        events
    }
    fn finish_legacy_poll(&mut self, _time: TimeUs) {
        // As the played session does: a mine of a later poll cannot revive a dead course gauge.
        self.opponent.gauge.latch_dead_course_gauges();
    }
}
