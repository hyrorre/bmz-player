use super::*;
use bmz_core::replay::BranchDecision;

#[derive(Debug, Default)]
pub struct ConditionalRuntime {
    /// Only ever grows; `next_evaluation_for` relies on it.
    pub decisions: Vec<BranchDecision>,
    pub evaluations: Vec<bmz_core::replay::BranchEvaluation>,
    pub replay_decisions: Option<Vec<BranchDecision>>,
    replay_branches: Option<Vec<usize>>,
    pub reference_total: Option<u32>,
    /// BMZ ClearType index, snapshotted before starting this play.
    pub best_lamp: u8,
    pub replay_auto: Option<bool>,
    /// Human inputs received before their offset-adjusted judgement time, on every chart.
    pub pending_inputs: PendingInputs,
    pub error: Option<String>,
    pub(super) processed_time: Option<TimeUs>,
    /// The last LR2 repoll boundary recorded, so each update's is unique.
    pub(super) legacy_last_boundary: Option<TimeUs>,
    /// Set while the step before a branch evaluation is scored: the LR2
    /// poll then reaches the millisecond of the evaluation (see
    /// `legacy_last_tick`).
    pub(super) legacy_poll_through: bool,
    /// The time of the branch evaluation that ends the step while `legacy_poll_through` is set.
    pub(super) legacy_poll_branch: Option<TimeUs>,
    /// Set while a step is scored whose recorded end lies before a recorded evaluation of the
    /// same millisecond, which is not due yet: the replay has not reached its end until the
    /// branch is evaluated, so that millisecond's edges after it stay for the new chart.
    pub(super) legacy_end_held: bool,
    /// Set while an LR2 poll runs. OpenLR2 checks the gauge only after all
    /// lanes, so a gauge that reaches 0 mid-poll closes play at the end of the
    /// poll (see `update_failed_state_from_gauge` and `opponent_gauge_failed`).
    pub(super) legacy_polling: bool,
    /// The time of the hold event that first brought the gauge to 0 during
    /// the poll, which becomes `scoring_closed_at` when the poll ends.
    pub(super) legacy_hold_closed_at: Option<TimeUs>,
    /// Set by a branch evaluation under the LR2 poll: the millisecond of the evaluation, whose
    /// potions at or after the evaluation have not been offered to the replacing chart yet (see
    /// `legacy_poll::settle_branch_potions`).
    pub(super) legacy_potion_settle: Option<TimeUs>,
    /// `next_evaluation_for` of (the chart's `conditional_revision`, `decisions.len()`).
    next_evaluation: std::cell::Cell<Option<(usize, usize, Option<TimeUs>)>>,
    pub(super) bgm_seek_history: Option<Box<BgmSeekHistory>>,
}

impl ConditionalRuntime {
    pub fn from_player(player: Option<&ReplayPlayer>) -> Self {
        let mut runtime =
            Self::with_replay(player.map(|p| p.branch_decisions.clone().unwrap_or_default()));
        runtime.replay_branches = player.and_then(|p| p.conditional_branches.clone());
        if let Some(evidence) = player.and_then(|p| p.kaleid.as_ref()) {
            runtime.reference_total = Some(evidence.reference_total);
            runtime.best_lamp = evidence.preplay_lamp;
            runtime.replay_auto =
                evidence.options.get("autoplay").and_then(|value| value.as_bool());
        }
        runtime
    }
    pub fn with_replay(decisions: Option<Vec<BranchDecision>>) -> Self {
        Self { replay_decisions: decisions, ..Self::default() }
    }
}

pub fn next_evaluation(session: &GameSession) -> Option<TimeUs> {
    next_evaluation_for(&session.chart, &session.conditional)
}

/// Records the LR2 AUTO SCRATCH assist once it is settled. The comparisons inherit the
/// primary's, as at the start.
pub(super) fn settle_auto_scratch(session: &mut GameSession) {
    if !session.lr2_auto_scratch_settled() {
        return;
    }
    session.assist.level = session.assist.level.max(AssistLevel::Assist);
    for comparison in &mut session.comparisons {
        let other = &mut comparison.session;
        other.assist.level = other.assist.level.max(AssistLevel::Assist);
    }
}

pub(super) fn uses_ordered_timeline(chart: &PlayableChart) -> bool {
    chart.metadata.conditional.is_some()
        || !chart.metadata.free_zones.is_empty()
        || chart.metadata.kaleid.effective.potion
}

pub(super) fn next_evaluation_for(
    chart: &PlayableChart,
    runtime: &ConditionalRuntime,
) -> Option<TimeUs> {
    let program = chart.metadata.conditional.as_ref()?;
    let key = (chart.metadata.conditional_revision, runtime.decisions.len());
    if let Some((revision, decided, value)) = runtime.next_evaluation.get()
        && (revision, decided) == key
    {
        debug_assert_eq!(value, scan_next_evaluation(program, chart, runtime, false));
        return value;
    }
    let value = scan_next_evaluation(program, chart, runtime, true);
    runtime.next_evaluation.set(Some((key.0, key.1, value)));
    value
}

/// The earliest evaluation time of a block that is not decided yet, in one pass over the blocks
/// and the decisions. `counted` is whether the scan counts for `NEXT_EVALUATION_SCANS`.
fn scan_next_evaluation(
    program: &bmz_chart::conditional::ConditionalProgram,
    chart: &PlayableChart,
    runtime: &ConditionalRuntime,
    counted: bool,
) -> Option<TimeUs> {
    #[cfg(test)]
    if counted {
        NEXT_EVALUATION_SCANS.with(|scans| scans.set(scans.get() + 1));
    }
    #[cfg(not(test))]
    let _ = counted;
    let mut decided = vec![false; program.blocks.len()];
    for decision in &runtime.decisions {
        if let Some(slot) = decided.get_mut(decision.block) {
            *slot = true;
        }
    }
    decided
        .iter()
        .enumerate()
        .filter(|(_, decided)| !**decided)
        .map(|(index, _)| program.evaluation_time(index, chart))
        .min()
}

#[cfg(test)]
thread_local! {
    pub(super) static NEXT_EVALUATION_SCANS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// At an early terminal state the still-visible DEFAULT suffix becomes final.
pub(super) fn finalize_defaults(
    chart: &PlayableChart,
    runtime: &mut ConditionalRuntime,
    at: TimeUs,
) {
    let Some(program) = &chart.metadata.conditional else {
        return;
    };
    if runtime.decisions.len() == program.blocks.len() {
        return;
    }
    // A fatal hold tick can predate a branch already selected on the audio clock.
    let time = at.max(runtime.decisions.last().map_or(TimeUs(0), |decision| decision.time));
    for (index, block) in program.blocks.iter().enumerate() {
        if !runtime.decisions.iter().any(|d| d.block == index) {
            runtime.decisions.push(BranchDecision {
                block: index,
                branch: block.conditions.len(),
                time,
            });
        }
    }
}

fn condition_value(
    name: &str,
    s: &ScoreState,
    reference_total: u32,
    gauge: f32,
    best_lamp: u8,
    autoplay: bool,
) -> f64 {
    let j = &s.judges;
    match name {
        "SCORE" => f64::from(s.ex_score()),
        "RATE" => {
            if reference_total == 0 {
                100.0
            } else {
                f64::from(s.ex_score()) * 50.0 / f64::from(reference_total)
            }
        }
        "COMBO" => f64::from(s.combo),
        "MAXCOMBO" => f64::from(s.max_combo),
        "PGREAT" => f64::from(j.fast_pgreat + j.slow_pgreat),
        "GREAT" => f64::from(s.total_great()),
        "GOOD" => f64::from(s.total_good()),
        "BAD" => f64::from(j.fast_bad + j.slow_bad),
        "POOR" => f64::from(j.fast_poor + j.slow_poor),
        "MISS" => f64::from(s.bp()),
        "GAUGE" => f64::from(gauge),
        "LAMP" => f64::from(best_lamp),
        "AUTO" => f64::from(autoplay),
        _ => 0.0,
    }
}

/// Both players stop at the same scoring position before changing the chart. Audio
/// determines when the choice is due; it never extends the scoring interval.
pub(super) struct ScoringStep {
    pub until: TimeUs,
    pub input_limit: usize,
    pub branch: Option<TimeUs>,
    /// See `ConditionalRuntime::legacy_end_held`.
    pub end_held: bool,
}

pub(super) fn next_scoring_step(
    chart: &PlayableChart,
    runtime: &ConditionalRuntime,
    replay: Option<&ReplayPlayer>,
    audio_now: TimeUs,
    score_now: TimeUs,
    cutoff: Option<TimeUs>,
    legacy: bool,
    early_branch: bool,
) -> ScoringStep {
    let mut step =
        ScoringStep { until: score_now, input_limit: usize::MAX, branch: None, end_held: false };
    let Some(at) = next_evaluation_for(chart, runtime) else { return step };
    let recorded = replay
        .and_then(|player| player.kaleid.as_ref())
        .and_then(|evidence| evidence.evaluations.iter().find(|e| e.decision.time == at));
    // An unevaluated DEFAULT suffix is also saved at a stop. Only an evaluation
    // proves the branch took place beyond the last scoring update.
    if cutoff.is_some_and(|end| at > end) && recorded.is_none() {
        return step;
    }
    step.until = step.until.min(TimeUs(at.0.saturating_sub(1)));
    step.branch = (at <= audio_now).then_some(at);
    // A recorded evaluation inside the millisecond the replay, or the host's closing poll, scores
    // through: that millisecond is scored whole, so its evaluation is not left to the audio
    // clock, and the edges before it are scored on the old chart however the scoring limit is
    // cut at the millisecond's start.
    let end = replay
        .and_then(|player| player.kaleid.as_ref())
        .filter(|evidence| evidence.manually_stopped || evidence.finished_early)
        .map(|evidence| evidence.scored_through.unwrap_or(evidence.ended_at))
        .into_iter()
        .chain(cutoff)
        .min();
    // Only the LR2 clock scores the whole millisecond a play ends in.
    let in_end_ms = legacy
        && recorded.is_some()
        && end.is_some_and(|end| at > end && at.0.div_euclid(1000) <= end.0.div_euclid(1000));
    let reached = in_end_ms && end.is_some_and(|end| score_now >= end);
    if reached && early_branch {
        step.branch = Some(at);
    }
    if reached && step.branch.is_some() {
        step.until = TimeUs(at.0.saturating_sub(1)).max(step.until);
    }
    if let Some(position) = recorded.and_then(|e| e.score_position) {
        step.until = step.until.min(position.time);
        step.input_limit = position.input_count;
        if score_now < position.time {
            step.branch = None;
        }
    }
    step.end_held = step.branch.is_none() && in_end_ms;
    step
}

fn select_chart(
    old: &mut Arc<PlayableChart>,
    runtime: &mut ConditionalRuntime,
    judge: &mut JudgeEngine,
    autoplay: &mut Option<AutoplayController>,
    score: &ScoreState,
    gauge: f32,
    total: u32,
    at: TimeUs,
    input_count: usize,
) -> Option<PlayableChart> {
    let program = old.metadata.conditional.clone()?;
    let reference_total = *runtime.reference_total.get_or_insert(total);
    let auto = runtime
        .replay_auto
        .unwrap_or_else(|| autoplay.as_ref().is_some_and(AutoplayController::is_full));
    // With a negative input offset the first branch can precede the
    // initial LR2 poll. Preserve that empty prefix so a negative-time
    // press is replayed on the selected chart, after the branch.
    let score_position = runtime
        .processed_time
        .or_else(|| judge.is_legacy().then_some(TimeUs(-1)))
        .map(|time| bmz_core::replay::ReplayScorePosition { time, input_count });
    let mut mismatch = false;
    let mut choices = vec![None; program.blocks.len()];
    for decision in &runtime.decisions {
        choices[decision.block] = Some(decision.branch);
    }
    for (i, block) in program.blocks.iter().enumerate() {
        if choices[i].is_some() || program.evaluation_time(i, old) != at {
            continue;
        }
        let value =
            |name| condition_value(name, score, reference_total, gauge, runtime.best_lamp, auto);
        let values: std::collections::BTreeMap<_, _> = block
            .conditions
            .iter()
            .map(|condition| (condition.variable.clone(), value(&condition.variable)))
            .collect();
        let default = block.conditions.len();
        let calculated_branch =
            block.conditions.iter().position(|c| c.matches(values[&c.variable])).unwrap_or(default);
        let mut branch = calculated_branch;
        if let Some(branches) = &runtime.replay_branches {
            // Earlier choices may have changed this block's evaluation time.
            // ED-rian recorded only the branch, so use the current chart's time.
            branch = branches.get(i).copied().unwrap_or(default).min(default);
        } else if let Some(decisions) = &runtime.replay_decisions {
            let recorded = decisions.iter().find(|d| d.block == i);
            branch = recorded.map_or(default, |d| d.branch.min(default));
            mismatch |= branch != calculated_branch || recorded.is_none_or(|d| d.time != at);
        }
        let decision = BranchDecision { block: i, branch, time: at };
        choices[i] = Some(branch);
        runtime.decisions.push(decision);
        runtime.evaluations.push(bmz_core::replay::BranchEvaluation {
            decision,
            score_position,
            values,
            calculated_branch,
            from_replay: runtime.replay_decisions.is_some(),
        });
    }
    defer_legacy_potions(runtime, judge, at);
    if mismatch {
        let message =
            "Replayの記録枝または評価時刻が再計算と一致しません。記録枝で参考再生しています。";
        let diagnostics = &mut Arc::make_mut(old).metadata.kaleid.diagnostics;
        if !diagnostics.iter().any(|s| s == message) {
            diagnostics.push(message.into());
        }
    }
    let mut chart = match program.materialize(&choices) {
        Ok(chart) => chart,
        Err(error) => {
            runtime.error = Some(error.to_string());
            Arc::make_mut(old).metadata.kaleid.diagnostics.push(error.to_string());
            for decision in runtime.decisions.iter_mut().filter(|d| d.time == at) {
                decision.branch = program.blocks[decision.block].conditions.len();
            }
            return None;
        }
    };
    chart.metadata.source_format = old.metadata.source_format;
    chart.metadata.registered_key_mode = old.metadata.registered_key_mode;
    // A BOM can hide the first #RANK or #TOTAL from LR2. The initial import has
    // already applied that correction to the common header.
    chart.metadata.lr2_rank = old.metadata.lr2_rank;
    chart.metadata.lr2_total = old.metadata.lr2_total;
    chart.metadata.lr2_branch_headers = old.metadata.lr2_branch_headers;
    chart.metadata.pre_lr2_headers = old.metadata.pre_lr2_headers;
    chart.metadata.total = old.metadata.total;
    chart.metadata.bmson_total_percent = old.metadata.bmson_total_percent;
    for diagnostic in &old.metadata.kaleid.diagnostics {
        if !chart.metadata.kaleid.diagnostics.contains(diagnostic) {
            chart.metadata.kaleid.diagnostics.push(diagnostic.clone());
        }
    }
    chart.metadata.conditional_revision = old.metadata.conditional_revision + 1;
    chart.metadata.conditional = Some(program);
    retain_preloaded_sounds(old, &mut chart);
    preserve_history(old, judge, &mut chart, at);
    let cursors = Cursors::of(judge);
    judge.rebind_chart(old, &chart);
    cursors.restore(judge, &chart, at);
    if let Some(auto) = autoplay {
        // AUTO continues after the notes it has walked, by ID. A note before `at` that the lane
        // stores behind a later one has not been pressed yet and stays.
        auto.rebind_chart(old, &chart);
    }
    Some(chart)
}

fn defer_legacy_potions(runtime: &mut ConditionalRuntime, judge: &JudgeEngine, at: TimeUs) {
    // Only a millisecond already polled before a branch has potions to hold back.
    let ms = at.0.div_euclid(1000) * 1000;
    if judge.is_legacy() && runtime.processed_time.is_some_and(|polled| polled.0 >= ms) {
        runtime.legacy_potion_settle = Some(TimeUs(ms));
    }
}

pub(super) fn evaluate(session: &mut GameSession, at: TimeUs) {
    let input_count = session
        .replay_player
        .as_ref()
        .map_or(session.replay_recorder.events.len(), |p| p.next_index);
    let chart = select_chart(
        &mut session.chart,
        &mut session.conditional,
        &mut session.judge,
        &mut session.autoplay,
        &session.score,
        session.gauge.current().value,
        session.scored_total_notes,
        at,
        input_count,
    );
    for comparison in &mut session.comparisons {
        let other = &mut comparison.session;
        other.conditional.decisions.clone_from(&session.conditional.decisions);
        defer_legacy_potions(&mut other.conditional, &other.judge, at);
    }
    let Some(chart) = chart else {
        return;
    };
    if let Some(history) = &mut session.conditional.bgm_seek_history {
        history.record_before(&session.chart, at);
    }
    rebind_audio(session, &chart, at);
    session.scored_total_notes = crate::score::scored_note_count_for_play(
        &chart,
        session.rule_mode,
        &session.display_only_lane_mask,
        session.opponent.independent.is_some(),
    );
    session.gauge.enable_course_judgements(session.scored_total_notes);
    if let Some(gauge) = &mut session.opponent.gauge {
        gauge.enable_course_judgements(session.scored_total_notes);
    }
    if session.result_wait_end_time.is_some() {
        session.result_wait_end_time = Some(chart.last_placement_time(true));
    }
    let previous_chart = std::mem::replace(&mut session.chart, Arc::new(chart));
    let shared_index = session.judge.index_branch(&session.chart, None);
    session.timing_map = shared_index.timing_map().clone();
    for comparison in &mut session.comparisons {
        let other = &mut comparison.session;
        if other.scoring_closed_at.is_some() {
            continue;
        }
        let cursors = Cursors::of(&other.judge);
        // The branch choice is shared. A wider FAST window may already have
        // consumed a different head or captured a long note with another tail.
        let mut chart = if !Arc::ptr_eq(&other.chart, &previous_chart)
            || started_notes_changed(&other.chart, &other.judge, &session.chart, at)
        {
            let mut chart = (*session.chart).clone();
            preserve_history(&other.chart, &other.judge, &mut chart, at);
            Arc::new(chart)
        } else {
            session.chart.clone()
        };
        other.judge.prepare_comparison_lanes(&mut chart);
        other.judge.index_branch(&chart, Some(&shared_index));
        // The gauge keeps the initial DEFAULT count. Even a shared chart
        // can have different score denominators because only LR2 has a cap.
        other.conditional.reference_total.get_or_insert(other.scored_total_notes);
        other.scored_total_notes = crate::score::scored_note_count_for_play(
            &chart,
            other.rule_mode,
            &other.display_only_lane_mask,
            other.opponent.independent.is_some(),
        );
        other.gauge.enable_course_judgements(other.scored_total_notes);
        other.judge.rebind_chart(&other.chart, &chart);
        cursors.restore(&mut other.judge, &chart, at);
        other.chart = chart;
        other.timing_map = session.timing_map.clone();
    }
}

pub(super) fn evaluate_opponent(opponent: &mut BattleOpponentSession, at: TimeUs) {
    let input_count = opponent.replay_player.as_ref().map_or(0, |p| p.next_index);
    if let Some(chart) = select_chart(
        &mut opponent.chart,
        &mut opponent.conditional,
        &mut opponent.judge,
        &mut opponent.autoplay,
        &opponent.score,
        opponent.gauge.current().value,
        opponent.scored_total_notes,
        at,
        input_count,
    ) {
        opponent.scored_total_notes = crate::score::scored_note_count(&chart);
        opponent.gauge.enable_course_judgements(opponent.scored_total_notes);
        opponent.chart = Arc::new(chart);
    }
}

/// The mine and potion cursors of a judge, kept while a branch replaces its chart.
struct Cursors {
    mine: [usize; bmz_core::lane::LANE_COUNT],
    potion: [usize; bmz_core::lane::LANE_COUNT],
}

impl Cursors {
    fn of(judge: &JudgeEngine) -> Self {
        Self {
            mine: judge.core.lanes.each_ref().map(|lane| lane.next_mine_index),
            potion: judge.potion_cursors(),
        }
    }

    /// Resumes the cursors on the replacing chart. A chart in OpenLR2's order is not sorted by
    /// time: its cursors stop at the first potion that has not passed and the first mine that
    /// has not been consumed. A chart sorted by time resumes the original prefix, which is still
    /// in order, at the first unprocessed mine there, even if the branch has already scheduled
    /// audio beyond it.
    fn restore(&self, judge: &mut JudgeEngine, chart: &PlayableChart, at: TimeUs) {
        if chart.metadata.legacy_note_ms.is_some() && judge.restore_legacy_cursors(chart) {
            return;
        }
        judge.restore_potion_cursors(chart, self.potion, at);
        for lane in Lane::ALL {
            judge.core.lanes[lane.index()].next_mine_index = self.mine[lane.index()]
                .min(chart.notes_for_lane(lane).partition_point(|n| n.time < at));
        }
    }
}

fn retain_preloaded_sounds(old: &PlayableChart, new: &mut PlayableChart) {
    let mut sounds: std::collections::BTreeMap<_, _> =
        old.sounds.iter().map(|s| (s.id.0, s.clone())).collect();
    sounds.extend(new.sounds.iter().map(|s| (s.id.0, s.clone())));
    new.sounds = sounds.into_values().collect();
}

fn started_notes_changed(
    old: &PlayableChart,
    judge: &JudgeEngine,
    new: &PlayableChart,
    at: TimeUs,
) -> bool {
    for lane in Lane::ALL {
        // A lane in OpenLR2's order is not sorted by time: look at every note.
        let new_notes = new.notes_for_lane(lane);
        for note in old.notes_for_lane(lane) {
            if note.time < at || !judge.is_note_started(note.id) {
                continue;
            }
            if !new_notes
                .iter()
                .any(|n| n.time == note.time && n.id == note.id && n.kind == note.kind)
            {
                return true;
            }
        }
    }
    old.long_notes.iter().any(|p| {
        p.end_time >= at
            && judge.is_note_started(p.start_note_id)
            && !new.long_notes.iter().any(|n| {
                n.start_note_id == p.start_note_id
                    && n.end_note_id == p.end_note_id
                    && n.end_time == p.end_time
                    && n.mode == p.mode
                    && n.style == p.style
            })
    })
}

/// The notes that count in the total: the scored heads that are not inside a FREE ZONE.
fn scored_heads(chart: &PlayableChart) -> i64 {
    chart
        .lane_notes
        .iter()
        .flatten()
        .filter(|n| n.kind.is_scored_head() && !chart.is_free_zone_inner(n.id))
        .count() as i64
}

/// One lane of a chart in OpenLR2's order, which is not sorted by time (a note less than a
/// millisecond after another can come first), after a branch: the notes of the replacing chart
/// that stay, in its order, and the protected notes of the replaced one, in the order they had
/// there, merged in one pass. A note a millisecond or more earlier than the other comes first
/// (a BPM change or a STOP of the branch moves notes). Inside a millisecond a protected note the
/// replacing chart has keeps its place among the notes that stay, and one it has not goes before
/// the first note that is later than it.
fn ordered_lane(
    old: &[NoteEvent],
    new: Vec<NoteEvent>,
    protected: &std::collections::HashSet<NoteId>,
    keep_new: impl Fn(&NoteEvent) -> bool,
) -> Vec<NoteEvent> {
    const MS: i128 = 1000;
    let old_protected: Vec<&NoteEvent> = old.iter().filter(|n| protected.contains(&n.id)).collect();
    let old_ids: std::collections::HashSet<NoteId> = old_protected.iter().map(|n| n.id).collect();
    // The notes that stay, and for each protected note the replacing chart has, how many of them
    // come before its place.
    let mut anchors = std::collections::HashMap::new();
    let mut staying = Vec::with_capacity(new.len());
    for note in new {
        if old_ids.contains(&note.id) {
            anchors.insert(note.id, staying.len());
        } else if keep_new(&note) {
            staying.push(note);
        }
    }
    // The earliest time among the notes that stay from each position on: a protected note never
    // goes before a note a millisecond or more earlier than it that is still to come. (Times can
    // reach the end of the range, so they are compared as i128.)
    let mut earliest = vec![i64::MAX; staying.len() + 1];
    for (i, note) in staying.iter().enumerate().rev() {
        earliest[i] = earliest[i + 1].min(note.time.0);
    }
    // The same for the protected notes still to be placed.
    let mut earliest_kept = vec![i64::MAX; old_protected.len() + 1];
    for (i, note) in old_protected.iter().enumerate().rev() {
        earliest_kept[i] = earliest_kept[i + 1].min(note.time.0);
    }
    // Each list is in time order but for notes less than a millisecond apart. A note may be placed
    // when no note still to come in the other list is a millisecond or more earlier than it; one of
    // the two heads can always be placed. When both can, the place of the protected note in the
    // replacing chart decides (or the time, for one the replacing chart has not).
    let mut result = Vec::with_capacity(staying.len() + old_protected.len());
    let mut staying = staying.into_iter().enumerate().peekable();
    let mut protected_notes = old_protected.into_iter().enumerate().peekable();
    loop {
        let take_staying = match (protected_notes.peek(), staying.peek()) {
            (None, None) => break,
            (Some(_), None) => false,
            (None, Some(_)) => true,
            (Some(&(position, kept)), Some(&(index, ref note))) => {
                let can_keep = i128::from(earliest[index]) > i128::from(kept.time.0) - MS;
                let can_stay = i128::from(earliest_kept[position]) > i128::from(note.time.0) - MS;
                match (can_keep, can_stay) {
                    (true, false) => false,
                    (false, true) => true,
                    _ => match anchors.get(&kept.id) {
                        Some(&anchor) => index < anchor,
                        None => note.time <= kept.time,
                    },
                }
            }
        };
        if take_staying {
            result.extend(staying.next().map(|(_, note)| note));
        } else {
            result.extend(protected_notes.next().map(|(_, kept)| kept.clone()));
        }
    }
    result
}

fn preserve_history(old: &PlayableChart, judge: &JudgeEngine, new: &mut PlayableChart, at: TimeUs) {
    // A chart in OpenLR2's order keeps that order and its own note count.
    let ordered = new.metadata.legacy_note_ms.is_some();
    let scored_before = if ordered { scored_heads(new) } else { 0 };
    // Keeping a started note can change just one side of a battle. Preserve
    // the loader's adjustments and apply only the delta from the primary lanes.
    let primary_before = (judge.is_legacy() && new.metadata.key_modes.has_display_only_opponent())
        .then(|| {
            let display = Lane::ALL.map(|lane| new.layout_key_mode().is_second_player(lane));
            let heads = crate::score::scored_head_count_excluding_lanes(new, &display);
            let total = new.metadata.battle_first_player_total.unwrap_or(new.total_notes);
            (display, i64::from(total) - i64::from(heads))
        });
    let mut protected = std::collections::HashSet::new();
    let mut early_heads = std::collections::HashSet::new();
    for note in old.lane_notes.iter().flatten() {
        if note.time < at || judge.is_note_started(note.id) {
            protected.insert(note.id);
            if note.time >= at && note.kind.is_scored_head() {
                early_heads.insert((note.lane, note.time));
            }
        }
    }
    for zone in &old.metadata.free_zones {
        if zone.start_time < at || protected.contains(&zone.note_id) {
            protected.insert(zone.note_id);
            protected.extend(zone.inner_notes.iter().copied());
            let mut removed = std::collections::HashSet::new();
            new.metadata.free_zones.retain(|z| {
                let overlaps = z.lane == zone.lane
                    && z.start_time <= zone.end_time
                    && z.end_time >= zone.start_time;
                if overlaps {
                    removed.insert(z.note_id);
                }
                !overlaps
            });
            for notes in &mut new.lane_notes {
                notes.retain(|n| !removed.contains(&n.id));
            }
            new.metadata.free_zones.push(zone.clone());
        }
    }
    // The lane and time of each note of the replaced chart, built once for the started long notes.
    let mut old_at: Option<std::collections::HashMap<NoteId, (Lane, TimeUs)>> = None;
    for pair in &old.long_notes {
        if protected.contains(&pair.start_note_id) || protected.contains(&pair.end_note_id) {
            protected.insert(pair.start_note_id);
            protected.insert(pair.end_note_id);
            // A started LN owns its lane interval, including an endpoint the new branch removed.
            let mut removed = std::collections::HashSet::new();
            new.long_notes.retain(|p| {
                let overlaps = p.lane == pair.lane
                    && p.start_time <= pair.end_time
                    && p.end_time >= pair.start_time;
                if overlaps {
                    removed.insert(p.start_note_id);
                    removed.insert(p.end_note_id);
                }
                !overlaps
            });
            for notes in &mut new.lane_notes {
                notes.retain(|n| !removed.contains(&n.id));
            }
            new.long_notes.push(pair.clone());
            // Notes the replaced chart already had inside this interval stay: what the branch
            // adds, or moves into it (a BPM change), is removed.
            let old_at = old_at.get_or_insert_with(|| {
                old.lane_notes
                    .iter()
                    .flatten()
                    .map(|n| (n.id, (n.lane, n.time)))
                    .collect::<std::collections::HashMap<NoteId, (Lane, TimeUs)>>()
            });
            new.lane_notes[pair.lane.index()].retain(|n| {
                n.time < pair.start_time
                    || n.time > pair.end_time
                    || protected.contains(&n.id)
                    || old_at.get(&n.id).is_some_and(|&(lane, time)| {
                        lane == pair.lane && time >= pair.start_time && time <= pair.end_time
                    })
            });
        }
    }
    let mut removed = std::collections::HashSet::new();
    new.long_notes.retain(|p| {
        let replaces_tap = (protected.contains(&p.start_note_id)
            || protected.contains(&p.end_note_id)
            || early_heads.contains(&(p.lane, p.start_time)))
            && !old.long_notes.iter().any(|old| {
                old.start_note_id == p.start_note_id && old.end_note_id == p.end_note_id
            });
        if replaces_tap {
            removed.insert(p.start_note_id);
            removed.insert(p.end_note_id);
        }
        !replaces_tap
    });
    for lane in Lane::ALL {
        let keep_new = |note: &NoteEvent| {
            if protected.contains(&note.id) || removed.contains(&note.id) || note.time < at {
                return false;
            }
            !(note.kind.is_scored_head() && early_heads.contains(&(lane, note.time)))
        };
        if ordered {
            let notes = std::mem::take(&mut new.lane_notes[lane.index()]);
            new.lane_notes[lane.index()] =
                ordered_lane(&old.lane_notes[lane.index()], notes, &protected, keep_new);
            continue;
        }
        let notes = &mut new.lane_notes[lane.index()];
        notes.retain(keep_new);
        notes.extend(
            old.lane_notes[lane.index()].iter().filter(|n| protected.contains(&n.id)).cloned(),
        );
        notes.sort_by_key(|n| (n.time, n.id.0));
    }
    if ordered {
        // The count OpenLR2 made of the replacing chart, moved by what this changed.
        let changed = scored_heads(new) - scored_before;
        new.total_notes = (i64::from(new.total_notes) + changed).max(0) as u32;
        // The protected notes keep the exact times of the replaced chart.
        if let (Some(table), Some(old_table)) =
            (&new.metadata.legacy_note_ms, &old.metadata.legacy_note_ms)
        {
            let mut table = (**table).clone();
            for id in &protected {
                if let Some(ms) = old_table.get(id) {
                    table.insert(*id, *ms);
                }
            }
            new.metadata.legacy_note_ms = Some(Arc::new(table));
        }
    } else {
        new.total_notes = scored_heads(new) as u32;
    }
    if let Some((display, adjustment)) = primary_before {
        let heads = crate::score::scored_head_count_excluding_lanes(new, &display);
        let primary = (i64::from(heads) + adjustment).max(0) as u32;
        if let Some(total) = &mut new.metadata.battle_first_player_total {
            *total = primary;
        } else {
            new.total_notes = primary;
        }
    }
    new.long_notes.sort_by_key(|p| (p.start_tick, p.start_note_id.0));
    // Protected notes retain the audio region used at their first judgement.
    let protected_sounds: std::collections::HashSet<_> = old
        .lane_notes
        .iter()
        .flatten()
        .filter(|note| protected.contains(&note.id))
        .flat_map(|note| note.sounds())
        .collect();
    for asset in &mut new.sounds {
        if protected_sounds.contains(&asset.id)
            && let Some(previous) = old.sounds.iter().find(|s| s.id == asset.id)
        {
            *asset = previous.clone();
        }
    }
    new.end_time = new
        .end_time
        .max(new.lane_notes.iter().flatten().map(|n| n.time).max().unwrap_or(TimeUs(0)));
}

fn rebind_audio(session: &mut GameSession, new: &PlayableChart, at: TimeUs) {
    let old = &session.chart;
    let mut scheduled = std::collections::HashSet::new();
    for (i, key) in old.metadata.conditional_bgm_keys.iter().enumerate() {
        if i < session.bgm_scheduler.next_index || session.bgm_scheduler.skip.contains(&i) {
            scheduled.insert(*key);
        }
    }
    session.bgm_scheduler = BgmScheduler::starting_at(new, at);
    for (i, key) in new.metadata.conditional_bgm_keys.iter().enumerate() {
        if scheduled.contains(key) {
            session.bgm_scheduler.skip.insert(i);
        }
    }
    session.auto_keysound_scheduler.rebind_chart(old, new);
}

/// Split held-note intervals even when the owner crosses an entire LN in one wake.
pub(super) fn advance_time(session: &mut GameSession, at: TimeUs) -> Vec<JudgementEvent> {
    if session.state == PlayState::Failed || session.play_end_reached() {
        return Vec::new();
    }
    let previous = session.conditional.processed_time.unwrap_or(at.min(TimeUs(-1)));
    if at < previous {
        return Vec::new();
    }
    let mut points = Vec::new();
    let reflections = session.timing_map.bpm_reflections();
    let start = reflections.partition_point(|point| point.time <= previous);
    for point in reflections[start..].iter().take_while(|point| point.time <= at) {
        // Preserve due judgements on both sides even after a long wake.
        points.push(TimeUs(point.time.0 - 1));
        points.push(point.time);
    }
    session.judge.append_hcn_boundaries(&session.chart, previous, at, &mut points);
    points.retain(|t| *t > previous && *t < at);
    points.sort_unstable();
    points.dedup();
    let mut events = Vec::new();
    for time in points.into_iter().chain(std::iter::once(at)) {
        if session.play_end_reached() {
            break;
        }
        // Integrate the old hold state up to this boundary, then apply its discrete events.
        events.extend(apply_hcn_gauge(session, time));
        if session.state == PlayState::Failed {
            break;
        }
        super::frame::sync_judge_windows(session, time);
        events.extend(super::input::process_mine_passes(session, time));
        if session.state == PlayState::Failed {
            break;
        }
        events.extend(super::input::process_misses(session, time));
        update_hcn_lane_timers(session, time);
        if session.lane_hcn_timer.iter().any(Option::is_some) {
            session.last_hcn_gauge_at = Some(time);
        }
        session.conditional.processed_time = Some(time);
        super::judgement::update_failed_state_from_gauge(session);
        if session.state == PlayState::Failed {
            break;
        }
    }
    events
}
