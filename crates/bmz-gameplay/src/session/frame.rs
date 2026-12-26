pub fn sync_judge_windows(session: &mut GameSession, now: TimeUs) {
    let rate = if session.replay_player.is_some() {
        session.replay_judge_rate_percent
    } else {
        session.audio_clock.playback_rate_percent()
    };
    let percent = judge_percent_for_play(
        &session.chart,
        session.replay_player.as_ref(),
        now,
        session.rule_mode,
    );
    session.judge.set_ranked_window_set(
        session.base_judge_windows,
        percent,
        session.rule_mode,
        session.key_modes().rule(),
        rate,
    );
}

/// SongData.judge is the chart percentage, before assist and playback-rate
/// adjustments. DX fixes its windows but still exposes the chart's rank.
pub fn skin_judge_percent(
    chart: &PlayableChart,
    replay: Option<&ReplayPlayer>,
    rule: RuleMode,
) -> i32 {
    if rule == RuleMode::Dx {
        return crate::judge::window::judge_rank_spec_to_percent_optional_for_keymode_and_rule_mode(
            chart.metadata.judge_rank_spec,
            chart.metadata.key_modes.rule(),
            rule,
        );
    }
    judge_percent_for_play(chart, replay, TimeUs(0), rule)
}

/// Use the recording's interpretation for both initial and runtime windows,
/// including when the active chart is replaced by a conditional branch.
pub fn judge_percent_for_play(
    chart: &PlayableChart,
    replay: Option<&ReplayPlayer>,
    now: TimeUs,
    rule: RuleMode,
) -> i32 {
    use bmz_chart::model::{ChartSourceFormat, JudgeRankKind};

    let legacy = replay.is_some_and(|player| player.legacy_rank_headers);
    // None on an older recording means NORMAL, even if today's parser finds a rank.
    let mut rank =
        if legacy { chart.metadata.legacy_judge_rank_spec } else { chart.metadata.judge_rank_spec };
    if replay.is_some_and(|player| player.legacy_bmson_rank)
        && chart.metadata.source_format == ChartSourceFormat::Bmson
        && let Some(spec) = &mut rank
        && spec.kind == JudgeRankKind::BmsRank
    {
        spec.kind = JudgeRankKind::BmsonJudgeRank;
    }
    let percent = judge_percent_at_time_for_keymode(
        rank,
        &chart.judge_rank_events,
        now,
        chart.metadata.key_modes.rule(),
        rule,
    );
    if legacy { percent } else { crate::judge::window::loaded_judge_percent(percent, rule) }
}
use super::judgement::{
    apply_mine_hit, update_failed_state_from_gauge, update_gauge_increase_timer_state,
    update_gauge_max_timer, update_gauge_max_timer_state,
};

pub(super) fn sync_input_timestamp_anchor(session: &mut GameSession) {
    session.input_timestamp_anchor = if session.audio_clock.running {
        let (at, monotonic_ns) = crate::input::backend::monotonic_observation();
        Some(InputTimestampAnchor { monotonic_ns, audio_time: session.audio_clock.now_at(at) })
    } else {
        None
    };
}

pub fn advance_session_frame(
    session: &mut GameSession,
    audio: &mut dyn AudioScheduler,
) -> SessionFrame {
    advance_session_frame_inner::<true>(session, audio)
}

/// Advances an offline export whose physical input backend is empty.
pub fn advance_offline_session_frame(
    session: &mut GameSession,
    audio: &mut dyn AudioScheduler,
) -> SessionFrame {
    advance_session_frame_inner::<false>(session, audio)
}

fn advance_session_frame_inner<const DEVICE_INPUT: bool>(
    session: &mut GameSession,
    audio: &mut dyn AudioScheduler,
) -> SessionFrame {
    if DEVICE_INPUT {
        super::latency::begin_advance();
    }
    let times = compute_frame_times(session);
    let scoring_was_open = session.scoring_closed_at.is_none();
    for comparison in &mut session.comparisons {
        comparison.frame_judgements.clear();
        comparison.session.audio_clock.clone_from(&session.audio_clock);
        comparison.session.offsets = session.offsets;
    }
    if DEVICE_INPUT {
        sync_input_timestamp_anchor(session);
    }
    rebase_pre_ready_visual_times(session, times.audio_now);
    update_scratch_angle_phase_for_frame(session, times.audio_now, !DEVICE_INPUT);
    let mut judgements = Vec::new();

    if session.state == PlayState::Ready && times.audio_now.0 < 0 {
        if DEVICE_INPUT {
            drain_pre_ready_visual_inputs(session, times.audio_now);
        } else if !session.autoplay.as_ref().is_some_and(AutoplayController::is_full) {
            update_recent_inputs(session, &[], times.audio_now);
        }
    } else if session.state == PlayState::Ready {
        record_ready_holds(session);
        restore_ready_holds(session);
        session.state = PlayState::Playing;
    }

    if matches!(session.state, PlayState::Ready | PlayState::Playing)
        && (session.state == PlayState::Ready || session.chart.metadata.conditional.is_none())
    {
        schedule_chart_audio(session, times.audio_schedule_until, audio);
    }

    session.apply_play_end_request(false);
    if session.state == PlayState::Playing {
        let full_replay = session.replay_player.is_some() && session.replay_lane_mask.is_none();
        let cutoff =
            session.recorded_replay_end().map(|end| end.scored_through.unwrap_or(end.ended_at));
        if DEVICE_INPUT && session.scoring_closed_at.is_none() {
            if full_replay {
                drain_human_inputs(session);
            } else {
                super::input::collect_player_inputs(session);
            }
        }
        let score_now = primary_score_time(session, times.audio_now);
        let score_now = cutoff.map_or(score_now, |end| end.min(score_now));

        if session.scoring_closed_at.is_some() {
            // 採点確定後も、キー表示・キー音・skin入力イベントは従来どおり進める。
            present_inputs_after_scoring_closed(session, times.audio_now);
            for comparison in &mut session.comparisons {
                advance_comparison_after_settlement(comparison, score_now, cutoff);
            }
        } else {
            advance_scoring(
                session,
                times.audio_now,
                score_now,
                cutoff,
                ScoringTarget::Primary {
                    audio: Some(audio),
                    output: ScoringOutput::Playback(&mut judgements),
                    idle: None,
                },
            );
        }
        update_failed_state_from_gauge(session);
        session.apply_play_end_request(false);
        if !session.play_end_reached() && session.chart.metadata.conditional.is_some() {
            schedule_chart_audio(session, times.audio_schedule_until, audio);
        }
        if !session.play_end_reached() {
            schedule_keysounds(session, audio);
        }
        update_recent_inputs(session, &[], times.audio_now);
        update_recent_judgements(session, &judgements, times.audio_now);
        update_full_combo_timer(session, &judgements);
        if !session.play_end_reached() {
            advance_battle_opponent(session, times.audio_now, cutoff);
            session.apply_play_end_request(true);
        }

        if let Some(end) =
            session.recorded_replay_end().filter(|evidence| times.audio_now >= evidence.ended_at)
        {
            if end.manually_stopped {
                session.manually_stopped = true;
                session.state = PlayState::Failed;
            } else {
                session.request_finish();
            }
        }

        // この更新で取得した入力・見逃し・地雷・LN処理を終えた後に採点を閉じる。
        if session.scoring_closed_at.is_none()
            && session.state == PlayState::Playing
            && natural_result_settled(session, times.audio_now)
        {
            session.scoring_closed_at = Some(times.audio_now);
            session.natural_result_settled_at = Some(times.audio_now);
        }
        let finish_clock =
            if session.scoring_closed_at.is_some() { times.audio_now } else { score_now };
        if session.state == PlayState::Playing && playback_deadline_passed(session, finish_clock) {
            if session.judge.is_exhausted(&session.chart) {
                session.state = PlayState::Finished;
            } else if session.timing_map.bpm_reflection_at(times.audio_now).is_some() {
                // The reflected clock can leave notes beyond reach for the rest of
                // the song. LR2 ends playback with a failed result in this case.
                session.gauge.set_initial_value(0.0);
                session.state = PlayState::Failed;
            }
        }
    }
    if session.state == PlayState::Ready
        && session
            .recorded_replay_end()
            .is_some_and(|end| end.manually_stopped && times.audio_now >= end.ended_at)
    {
        session.manually_stopped = true;
        session.state = PlayState::Failed;
    }
    if session.scoring_closed_at.is_none()
        && matches!(session.state, PlayState::Finished | PlayState::Failed)
    {
        // 途中落ち・手動中断・明示的な退出は、その停止境界で確定する。
        session.scoring_closed_at = Some(times.audio_now);
    }
    for comparison in &mut session.comparisons {
        if session.state == PlayState::Finished && comparison.session.scoring_closed_at.is_none() {
            settle_comparison_after_finish(comparison, times.audio_now);
        }
        let other = &mut comparison.session;
        for event in comparison.frame_judgements.iter().filter(|e| e.affects_score) {
            other.hit_error_ring.push_at(event.judge, event.delta.0, event.time.0);
        }
        if other.scoring_closed_at.is_some() {
            continue;
        }
        if other.state == PlayState::Failed || natural_result_settled(other, times.audio_now) {
            other.scoring_closed_at = Some(times.audio_now);
        } else if session.state == PlayState::Failed {
            comparison.interrupted = true;
            other.state = PlayState::Failed;
            other.scoring_closed_at = Some(session.scoring_closed_at.unwrap_or(times.audio_now));
        }
    }
    if scoring_was_open && let Some(end) = session.scoring_closed_at {
        super::input::release_unpaired_replay_keys(session, end);
    }
    update_gauge_max_timer(session, times.audio_now);
    if matches!(session.state, PlayState::Failed | PlayState::Finished) {
        let end = session.scoring_closed_at.unwrap_or(times.audio_now);
        super::conditional::finalize_defaults(&session.chart, &mut session.conditional, end);
        if let Some(rival) = &mut session.opponent.independent {
            super::conditional::finalize_defaults(&rival.chart, &mut rival.conditional, end);
        }
    }

    let mine_hits = std::mem::take(&mut session.pending_mine_hits);
    let keysound_volumes = std::mem::take(&mut session.pending_keysound_volumes);
    let skin_events = std::mem::take(&mut session.pending_skin_events);
    SessionFrame {
        times,
        judgements,
        mine_hits,
        keysound_volumes,
        skin_events,
        state: session.state,
    }
}

enum ScoringOutput<'a> {
    Playback(&'a mut Vec<JudgementEvent>),
    ReplayPresses(&'a mut Vec<crate::replay::ReplayPress>),
    Silent,
}

enum ScoringTarget<'a> {
    Primary {
        audio: Option<&'a mut dyn AudioScheduler>,
        output: ScoringOutput<'a>,
        /// Skip replay ticks on which silent scoring cannot change anything.
        idle: Option<&'a super::idle_ticks::IdleTicks>,
    },
    Opponent,
}

/// Only the caller supplies the audio and scoring horizons. Live play, replay,
/// battle and seek all complete the same prefix before selecting a new chart.
fn advance_scoring(
    session: &mut GameSession,
    audio_now: TimeUs,
    score_now: TimeUs,
    cutoff: Option<TimeUs>,
    mut target: ScoringTarget<'_>,
) {
    loop {
        let (chart, runtime, player) = match target {
            ScoringTarget::Primary { .. } => (
                &session.chart,
                &session.conditional,
                session.replay_player.as_ref().filter(|_| session.replay_lane_mask.is_none()),
            ),
            ScoringTarget::Opponent => {
                let Some(rival) = &session.opponent.independent else { return };
                (&rival.chart, &rival.conditional, rival.replay_player.as_ref())
            }
        };
        let step = super::conditional::next_scoring_step(
            chart,
            runtime,
            player,
            audio_now,
            score_now,
            cutoff,
            match &target {
                ScoringTarget::Primary { .. } => super::input::uses_legacy_poll(session),
                ScoringTarget::Opponent => session
                    .opponent
                    .independent
                    .as_ref()
                    .is_some_and(|rival| rival.judge.is_legacy()),
            },
            matches!(target, ScoringTarget::Opponent),
        );
        match &mut target {
            ScoringTarget::Primary { audio, output, idle } => {
                let full_replay = player.is_some();
                // LR2 polls its milliseconds inside one scoring call.
                let legacy = super::input::uses_legacy_poll(session);
                if let Some(replay) =
                    player.filter(|_| !legacy && !super::input::uses_ordered_inputs(session))
                {
                    // Input-limited steps end at a branch input, which the skip does not track.
                    let idle = idle.filter(|_| step.input_limit == usize::MAX);
                    let final_tick =
                        idle.and_then(|_| replay.scoring_times_through(step.until, cutoff).last());
                    let mut ticks = replay.scoring_times_through(step.until, cutoff).peekable();
                    while let Some(time) = ticks.next() {
                        if session.play_end_reached() || session.apply_play_end_request(false) {
                            return;
                        }
                        score_primary_at(session, time, true, step.input_limit, output);
                        session
                            .replay_player
                            .as_mut()
                            .unwrap()
                            .complete_scoring_tick(session.scoring_closed_at.unwrap_or(time));
                        if session.state != PlayState::Playing {
                            return;
                        }
                        // The batch's final tick always runs, so the state at the seek
                        // target matches processing every tick.
                        if let Some(due) = idle.and_then(|idle| idle.next_due(session, time)) {
                            let mut skipped = None;
                            while let Some(&next) = ticks.peek()
                                && next < due
                                && Some(next) != final_tick
                            {
                                skipped = ticks.next();
                            }
                            if let Some(skipped) = skipped {
                                session
                                    .replay_player
                                    .as_mut()
                                    .unwrap()
                                    .complete_scoring_tick(skipped);
                            }
                        }
                    }
                } else {
                    session.conditional.legacy_poll_through = legacy && step.branch.is_some();
                    session.conditional.legacy_poll_branch = step.branch.filter(|_| legacy);
                    session.conditional.legacy_end_held = legacy && step.end_held;
                    score_primary_at(session, step.until, full_replay, step.input_limit, output);
                    session.conditional.legacy_poll_through = false;
                    session.conditional.legacy_poll_branch = None;
                    session.conditional.legacy_end_held = false;
                }
                let Some(at) = step.branch else { return };
                if session.state != PlayState::Playing {
                    return;
                }
                if let Some(audio) = audio.as_deref_mut() {
                    schedule_chart_audio(session, TimeUs(at.0.saturating_sub(1)), audio);
                }
                if session.apply_play_end_request(false) {
                    return;
                }
                super::conditional::evaluate(session, at);
                // An empty suffix can complete a combo without another judgement.
                // Don't replay old effects when restoring a viewer seek prefix.
                if matches!(output, ScoringOutput::Playback(_)) {
                    update_full_combo_timer_at(session, &[], at);
                }
            }
            ScoringTarget::Opponent => {
                let rival = session.opponent.independent.as_mut().unwrap();
                rival.conditional.legacy_poll_through =
                    rival.judge.is_legacy() && step.branch.is_some();
                rival.conditional.legacy_poll_branch =
                    step.branch.filter(|_| rival.conditional.legacy_poll_through);
                rival.conditional.legacy_end_held = rival.judge.is_legacy() && step.end_held;
                score_battle_opponent_through(session, &step, cutoff);
                if let Some(rival) = session.opponent.independent.as_mut() {
                    rival.conditional.legacy_poll_through = false;
                    rival.conditional.legacy_poll_branch = None;
                    rival.conditional.legacy_end_held = false;
                }
                let Some(at) = step.branch else { return };
                if session.play_end_reached() || session.apply_play_end_request(false) {
                    return;
                }
                let rival = session.opponent.independent.as_mut().unwrap();
                if opponent_gauge_failed(rival) {
                    return;
                }
                super::conditional::evaluate_opponent(rival, at);
                update_battle_opponent_full_combo_timer(rival, &[], at);
            }
        }
    }
}

fn score_primary_at(
    session: &mut GameSession,
    now: TimeUs,
    full_replay: bool,
    input_limit: usize,
    output: &mut ScoringOutput<'_>,
) {
    let mut collect = |events| {
        if let ScoringOutput::Playback(judgements) = output {
            judgements.extend(events);
        }
    };
    collect(super::input::process_timed_inputs(session, now, input_limit));
    // The LR2 clock already polled every lane each millisecond up to `now`,
    // misses and mines included.
    if !super::input::uses_legacy_poll(session) {
        score_passage(session, now, full_replay, &mut collect);
    }
    let cutoff = session.scoring_closed_at.unwrap_or(now).min(now);
    for comparison in &mut session.comparisons {
        score_comparison_at(comparison, cutoff);
        if !matches!(output, ScoringOutput::Playback(_)) {
            comparison.frame_judgements.clear();
        }
    }
    if let ScoringOutput::ReplayPresses(presses) = output {
        for event in &session.pending_skin_events {
            if let SkinRuntimeEventKind::Input(input) = &event.kind
                && input.source == InputSource::Replay
                && input.kind == InputKind::Press
                && !session.display_only_lane_mask[input.lane.index()]
                && session.chart.layout_key_mode().active_lanes().contains(&input.lane)
            {
                presses.push(crate::replay::ReplayPress {
                    lane: input.lane,
                    time: input.time,
                    judgement: event.press_judgement,
                });
            }
        }
        // Silent scoring never reaches the frame's display-history pruning.
        session.recent_display_judgements.clear();
    }
    if !matches!(output, ScoringOutput::Playback(_)) {
        clear_silent_effects(session);
    }
}

fn advance_comparison_after_settlement(
    comparison: &mut RuleComparison,
    now: TimeUs,
    cutoff: Option<TimeUs>,
) {
    if comparison.session.scoring_closed_at.is_some() {
        return;
    }
    let Some(player) = &comparison.session.replay_player else {
        let until = comparison
            .inputs
            .iter()
            .map(|edge| edge.delivery_time())
            .chain(comparison.session.conditional.processed_time)
            .fold(now, TimeUs::max);
        return score_comparison_at(comparison, until);
    };
    // Presentation drains through the audio clock, which may lead the next
    // scoring tick or exceed a recorded stop. Keep the same delivery order
    // and scoring cadence as before the primary settled.
    if let Some(end) = cutoff {
        comparison.inputs.retain(|edge| edge.delivery_time() <= end);
    }
    if super::input::uses_ordered_inputs(&comparison.session) {
        return score_comparison_at(comparison, now);
    }
    let mut pending = std::mem::take(&mut comparison.inputs).into_iter().peekable();
    for tick in player.scoring_times_through(now, cutoff) {
        while let Some(edge) = pending.next_if(|edge| edge.delivery_time() <= tick) {
            comparison.inputs.push(edge);
        }
        score_comparison_at(comparison, tick);
        if comparison.session.scoring_closed_at.is_some() {
            return;
        }
    }
    comparison.inputs.extend(pending);
}

fn score_comparison_at(comparison: &mut RuleComparison, now: TimeUs) {
    let other = &mut comparison.session;
    if other.scoring_closed_at.is_some() || other.state == PlayState::Failed {
        return;
    }
    let inputs = std::mem::take(&mut comparison.inputs);
    let events = super::input::apply_timed_inputs(other, inputs, now);
    comparison.frame_judgements.extend(events);
    let replay = other.replay_player.is_some();
    score_passage(other, now, replay, &mut |events| comparison.frame_judgements.extend(events));
    if let Some(player) = &mut other.replay_player {
        // The primary is the only input cursor. Settlement still needs the
        // last completed scoring tick on each comparison's own judge.
        player.complete_scoring_tick(now);
        if other.state == PlayState::Failed {
            other.scoring_closed_at.get_or_insert(now);
        }
    }
    clear_silent_effects(other);
}

fn settle_comparison_after_finish(comparison: &mut RuleComparison, audio_now: TimeUs) {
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
    score_comparison_at(comparison, until);
    let other = &mut comparison.session;
    if other.state != PlayState::Failed {
        other.state = PlayState::Finished;
    }
    other.scoring_closed_at.get_or_insert(
        audio_now.max(TimeUs(until.0.saturating_add(other.input_scoring_delay_us()))),
    );
}

fn score_passage(
    session: &mut GameSession,
    now: TimeUs,
    full_replay: bool,
    collect: &mut impl FnMut(Vec<JudgementEvent>),
) {
    if super::input::uses_ordered_inputs(session) || session.judge.has_hcn(&session.chart) {
        collect(super::conditional::advance_time(session, now));
    } else {
        sync_judge_windows(session, now);
        if session.state == PlayState::Playing || full_replay {
            collect(process_mine_passes(session, now));
        }
        if session.state == PlayState::Playing
            || full_replay
            || !session.chart.metadata.kaleid.effective.hln
        {
            collect(process_misses(session, now));
        }
        update_hcn_lane_timers(session, now);
        update_failed_state_from_gauge(session);
        session.conditional.processed_time = Some(now);
    }
}

fn clear_silent_effects(session: &mut GameSession) {
    // HCN sees the fresh miss only in this tick. The silent seek consumes it
    // here, just as audible playback does when it schedules its keysounds.
    session.pending_keysounds.clear();
    session.pending_mine_hits.clear();
    session.pending_skin_events.clear();
    session.pending_keysound_volumes.clear();
}

/// Viewer の途中再生開始前に、過去の入力・判定 cursor を無音で進める。
/// 通常のAutoplayは境界より前のノートをPGREATで事前集計する。
/// リプレイと動的分岐の譜面は、境界直前まで実際の採点と分岐を再現する。
pub fn prepare_viewer_seek(session: &mut GameSession, start_time: TimeUs) {
    prepare_viewer_seek_inner(session, start_time, None);
}

pub(super) fn prepare_viewer_seek_inner(
    session: &mut GameSession,
    start_time: TimeUs,
    cache: Option<&mut ReplaySeekCache>,
) {
    // Inputs held for a judgement time at the previous position never score after the seek.
    session.conditional.pending_inputs.clear();
    session.input_system.reset_device_state();
    restore_ready_holds(session);
    if session.chart.metadata.conditional.is_some() || session.replay_player.is_some() {
        session.conditional.bgm_seek_history =
            session.chart.metadata.conditional.is_some().then(Box::default);
        let previous_state = session.state;
        session.state = PlayState::Playing;
        #[cfg(test)]
        let batch_hcn = cache.as_ref().is_none_or(|cache| !cache.disable_hcn_batch);
        #[cfg(not(test))]
        let batch_hcn = true;
        let idle = super::idle_ticks::IdleTicks::new(session, batch_hcn);
        if let Some(cache) = cache {
            cache.restore_prefix(session, start_time, idle.as_ref());
        }
        if session.state == PlayState::Playing {
            advance_viewer_seek_prefix(session, start_time, idle.as_ref());
        }
        if let Some(history) = &mut session.conditional.bgm_seek_history {
            history.record_before(&session.chart, start_time);
        }
        // Fast-forward judgement state without emitting historical audio or effects.
        session.pending_keysounds.clear();
        session.pending_keysound_volumes.clear();
        session.pending_mine_hits.clear();
        session.pending_skin_events.clear();
        if session.state == PlayState::Playing {
            session.state = previous_state;
        }
        session.bgm_scheduler = BgmScheduler::starting_at(&session.chart, start_time);
        session.auto_keysound_scheduler =
            AutoKeysoundScheduler::starting_at(&session.chart, start_time);
        return;
    }
    session.judge.skip_before(&session.chart, start_time);
    apply_viewer_pgreat_prefix(session, start_time);
    if let Some(autoplay) = &mut session.autoplay {
        autoplay.skip_before(&session.chart, start_time);
        for &lane in session.chart.layout_key_mode().active_lanes() {
            if autoplay.is_lane_enabled(lane)
                && session.judge.core.representative_long(lane).is_some()
            {
                session.lane_keyon_started_at[lane.index()] = Some(start_time);
                session.lane_keyoff_started_at[lane.index()] = None;
                session.lane_auto_release_at[lane.index()] = None;
            }
        }
    }
    // The seek already restored prefix judgements. Start hold integration here.
    let before = TimeUs(start_time.0.saturating_sub(1));
    session.conditional.processed_time = Some(before);
    if session.judge.has_hcn(&session.chart) {
        update_hcn_lane_timers(session, start_time);
        session.last_hcn_gauge_at = Some(start_time);
    }
    if let Some(opponent) = &mut session.opponent.independent
        && opponent.ghost.is_some()
    {
        // Restore the actual history, leaving the exact boundary for playback.
        score_battle_ghost_through(opponent, before);
    } else if session.opponent.independent.as_ref().is_some_and(|rival| {
        rival
            .replay_player
            .as_ref()
            .is_some_and(|player| rival.judge.is_legacy() || !player.ready_holds.is_empty())
    }) {
        // A replay with READY holds or LR2 judgement can hold keys that no PGREAT prefix can restore (a normal LN
        // held across the seek is ended by its hold poll). Play its recorded inputs up to the
        // boundary, silently, so it continues as in a play from the start.
        let previous_state = session.state;
        session.state = PlayState::Playing;
        advance_battle_opponent(session, before, None);
        session.pending_keysounds.clear();
        session.pending_keysound_volumes.clear();
        session.pending_mine_hits.clear();
        session.pending_skin_events.clear();
        if session.state == PlayState::Playing {
            session.state = previous_state;
        }
        // The replay keeps the inputs past the milliseconds it has scored (LR2 reads a whole
        // replay only up to a settled millisecond), so the playback delivers them, as it does for
        // the player's own replay.
    } else if let Some(opponent) = &mut session.opponent.independent {
        opponent.judge.skip_before(&opponent.chart, start_time);
        apply_battle_opponent_viewer_pgreat_prefix(opponent, start_time);
        // The prefix has already been restored above. Never run its scoring clock
        // again from zero; leave the exact seek boundary available for inputs.
        opponent.conditional.processed_time = Some(before);
        if let Some(autoplay) = &mut opponent.autoplay {
            autoplay.skip_before(&opponent.chart, start_time);
            for &lane in opponent.chart.layout_key_mode().active_lanes() {
                if autoplay.is_lane_enabled(lane)
                    && opponent.judge.core.representative_long(lane).is_some()
                {
                    opponent.lane_keyon_started_at[lane.index()] = Some(start_time);
                }
            }
        }
        if let Some(replay) = &mut opponent.replay_player {
            replay.skip_before(start_time);
        }
        if opponent.judge.has_hcn(&opponent.chart) {
            update_battle_opponent_hcn(opponent, start_time);
        }
    }
    session.bgm_scheduler = BgmScheduler::starting_at(&session.chart, start_time);
    session.auto_keysound_scheduler =
        AutoKeysoundScheduler::starting_at(&session.chart, start_time);
}

pub(super) fn advance_viewer_seek_prefix(
    session: &mut GameSession,
    start_time: TimeUs,
    idle: Option<&super::idle_ticks::IdleTicks>,
) {
    let before = TimeUs(start_time.0.saturating_sub(1));
    let (audio_now, cutoff) = advance_silent_primary(session, before, idle, ScoringOutput::Silent);
    advance_battle_opponent(session, audio_now, cutoff);
}

/// Run only on a fresh, disposable session. Use the same silent scoring as seek so
/// an upcoming press can be drawn before its judgement, including across branches.
pub fn collect_replay_presses(
    preview: &mut GameSession,
    cancelled: impl Fn() -> bool,
) -> Option<Arc<[crate::replay::ReplayPress]>> {
    use crate::replay::REPLAY_SCORING_STEP_US;

    let player = preview.replay_player.as_ref()?;
    // A recorded branch may hold back a press past its own timestamp. Stop
    // when the cursor has delivered it, including any LR2 repoll.
    let Some(last_press) = player.events.iter().rposition(|e| e.kind == InputKind::Press) else {
        return Some(Arc::default());
    };
    let until = preview.recorded_replay_end().map_or(TimeUs(i64::MAX), |end| end.ended_at);
    restore_ready_holds(preview);
    preview.state = PlayState::Playing;
    let idle = super::idle_ticks::IdleTicks::new(preview, true);
    let mut presses = Vec::new();
    let mut now = TimeUs(0);
    let deadline = |preview: &GameSession| {
        let end = super::conditional::next_evaluation(preview)
            .map_or(preview.chart.end_time, |at| preview.chart.end_time.max(at));
        TimeUs(end.0.saturating_add(SESSION_END_MARGIN_US)).min(until)
    };
    loop {
        if cancelled() {
            return None;
        }
        // Playback drops further presses once the first scoring tick past the
        // SLOW window settles the result. End a batch on that tick, or on the
        // next branch evaluation if it can still replace the chart's end.
        let through = super::conditional::next_evaluation(preview)
            .map_or_else(|| result_scoring_deadline(preview), |at| at.0.saturating_sub(1));
        let ticks = through.saturating_sub(now.0).max(0) / REPLAY_SCORING_STEP_US + 1;
        // Keep LR2's pending input queue bounded even for stray imported timestamps.
        let batch = ticks.min(100) * REPLAY_SCORING_STEP_US;
        now = TimeUs(now.0.saturating_add(batch)).min(deadline(preview));
        advance_silent_primary(
            preview,
            now,
            idle.as_ref(),
            ScoringOutput::ReplayPresses(&mut presses),
        );
        if preview.replay_player.as_ref().unwrap().next_index > last_press
            || now >= deadline(preview)
            || preview.state != PlayState::Playing
            || result_is_settled(preview, now)
        {
            break;
        }
    }
    // Late deliveries can have earlier chart timestamps. Keep simultaneous
    // presses in the order in which they were processed.
    presses.sort_by_key(|press| press.time);
    Some(presses.into())
}

fn advance_silent_primary(
    session: &mut GameSession,
    before: TimeUs,
    idle: Option<&super::idle_ticks::IdleTicks>,
    output: ScoringOutput<'_>,
) -> (TimeUs, Option<TimeUs>) {
    let cutoff =
        session.recorded_replay_end().map(|end| end.scored_through.unwrap_or(end.ended_at));
    let audio_now = session.recorded_replay_end().map_or(before, |end| before.min(end.ended_at));
    advance_scoring(
        session,
        audio_now,
        cutoff.map_or(before, |end| before.min(end)),
        cutoff,
        ScoringTarget::Primary { audio: None, output, idle },
    );
    (audio_now, cutoff)
}

fn apply_viewer_pgreat_prefix(session: &mut GameSession, start_time: TimeUs) {
    let display_only_lane_mask = session.display_only_lane_mask;
    let free_zones = super::free_zone_seek::restore_free_zones(
        &mut session.judge,
        &session.chart,
        session.autoplay.as_ref(),
        start_time,
    );
    let mut events = chart_scoring_events(&session.chart, start_time, |lane| {
        !display_only_lane_mask[lane.index()]
    });
    free_zones.apply(&mut events);
    // The poll start sets these lanes later (the same value); the prefix needs them to tell the
    // players apart.
    session.judge.set_legacy_second_player_lanes(display_only_lane_mask);
    session.judge.count_legacy_prefilled(&events);
    for event in events {
        session.score.apply(&event);
        session.gauge.apply_judge(event.judge, 1.0);
        if let Some(note_id) = event.note_id {
            session.judge.core.judged_notes.insert(note_id, event.judge);
            session.result_judgements.insert(
                note_id,
                ResultJudgementDetail {
                    judge: event.judge,
                    side: TimingSide::Slow,
                    delta: TimeUs(0),
                    time: event.time,
                },
            );
        }
    }
    session.course_max_combo = session.course_max_combo.max(session.display_combo());
    if session.scored_total_notes != 0
        && session.score.past_notes == session.scored_total_notes
        && session.score.combo == session.scored_total_notes
    {
        session.full_combo_started_at = Some(start_time);
    }

    // The primary judge judges the display-only lanes too (judgement.rs), so a note scored here is
    // registered even when an independent opponent scores the 2P side: it must not be judged again.
    let mut opponent_events = chart_scoring_events(&session.chart, start_time, |lane| {
        display_only_lane_mask[lane.index()]
    });
    free_zones.apply(&mut opponent_events);
    let scores_2p = session.opponent.independent.is_none();
    session.judge.count_legacy_prefilled(&opponent_events);
    for event in opponent_events {
        if let Some(note_id) = event.note_id {
            session.judge.core.judged_notes.insert(note_id, event.judge);
        }
        if !scores_2p {
            continue;
        }
        if let Some(score) = &mut session.opponent.score {
            score.apply(&event);
        }
        if let Some(gauge) = &mut session.opponent.gauge {
            gauge.apply_judge(event.judge, 1.0);
        }
    }
    if scores_2p
        && session.scored_total_notes != 0
        && session.opponent.score.as_ref().is_some_and(|score| {
            score.past_notes == session.scored_total_notes
                && score.combo == session.scored_total_notes
        })
    {
        session.opponent.full_combo_started_at = Some(start_time);
    }
}

fn apply_battle_opponent_viewer_pgreat_prefix(
    opponent: &mut BattleOpponentSession,
    start_time: TimeUs,
) {
    let free_zones = super::free_zone_seek::restore_free_zones(
        &mut opponent.judge,
        &opponent.chart,
        opponent.autoplay.as_ref(),
        start_time,
    );
    let mut events = chart_scoring_events(&opponent.chart, start_time, |_| true);
    free_zones.apply(&mut events);
    opponent.judge.count_legacy_prefilled(&events);
    for event in events {
        if let Some(note_id) = event.note_id {
            opponent.judge.core.judged_notes.insert(note_id, event.judge);
        }
        opponent.score.apply(&event);
        opponent.gauge.apply_judge(event.judge, 1.0);
    }
    if opponent.scored_total_notes != 0
        && opponent.score.past_notes == opponent.scored_total_notes
        && opponent.score.combo == opponent.scored_total_notes
        && super::conditional::next_evaluation_for(&opponent.chart, &opponent.conditional).is_none()
    {
        opponent.full_combo_started_at = Some(start_time);
    }
}

/// Stable scoring positions shared by Viewer prefix scoring and G-BATTLE.
/// LN/HLN commit the head at the tail, whereas CN/HCN score both endpoints.
pub(super) fn chart_scoring_events(
    chart: &PlayableChart,
    before: TimeUs,
    includes_lane: impl FnMut(Lane) -> bool,
) -> Vec<JudgementEvent> {
    chart_prefix_events(chart, before, includes_lane, false)
}

/// The FREE ZONE inner notes before `before`, as the ids `chart_scoring_events` leaves out.
pub(super) fn chart_free_zone_inner_notes(
    chart: &PlayableChart,
    before: TimeUs,
    includes_lane: impl FnMut(Lane) -> bool,
) -> Vec<NoteId> {
    chart_prefix_events(chart, before, includes_lane, true)
        .into_iter()
        .filter_map(|event| event.note_id)
        .collect()
}

fn chart_prefix_events(
    chart: &PlayableChart,
    before: TimeUs,
    mut includes_lane: impl FnMut(Lane) -> bool,
    free_zone_inner: bool,
) -> Vec<JudgementEvent> {
    let mut events = Vec::new();
    let mut long_ids = HashMap::with_capacity(chart.long_notes.len());
    for pair in &chart.long_notes {
        match pair.mode.unwrap_or(chart.metadata.long_note_mode) {
            LongNoteMode::Cn | LongNoteMode::Hcn => {
                long_ids.insert(pair.start_note_id, pair.start_note_id);
                long_ids.insert(pair.end_note_id, pair.end_note_id);
            }
            LongNoteMode::Ln | LongNoteMode::Hln => {
                long_ids.insert(pair.end_note_id, pair.start_note_id);
            }
        }
    }
    // Display-only battle lanes can be present on an SP source chart.
    for &lane in &Lane::ALL[..chart.layout_key_mode().pattern_len()] {
        if !includes_lane(lane) {
            continue;
        }
        for note in chart.notes_for_lane(lane).iter().filter(|note| note.time < before) {
            if chart.is_free_zone_inner(note.id) != free_zone_inner {
                continue;
            }
            let note_id = match note.kind {
                NoteKind::Tap | NoteKind::FreeZoneEnd => Some(note.id),
                NoteKind::LongStart | NoteKind::LongEnd => long_ids.get(&note.id).copied(),
                NoteKind::Invisible
                | NoteKind::Mine
                | NoteKind::Potion
                | NoteKind::DummyTap
                | NoteKind::DummyLongStart
                | NoteKind::DummyLongEnd
                | NoteKind::DummyMine
                | NoteKind::DummyPotion => None,
            };
            let Some(note_id) = note_id else {
                continue;
            };
            events.push(JudgementEvent {
                note_id: Some(note_id),
                lane,
                judge: Judge::PGreat,
                side: TimingSide::Slow,
                delta: TimeUs(0),
                time: note.time,
                affects_score: true,
                advances_score: true,
            });
        }
    }
    events.sort_by_key(|event| (event.time, event.lane.index(), event.note_id));
    events
}

fn advance_battle_opponent(
    session: &mut GameSession,
    audio_now: TimeUs,
    primary_cutoff: Option<TimeUs>,
) {
    let Some(opponent) = &mut session.opponent.independent else { return };
    let end = opponent.replay_player.as_ref().and_then(ReplayPlayer::explicit_finish_at);
    let failed = session.scoring_closed_at.filter(|_| session.state == PlayState::Failed);
    let cutoff = end.into_iter().chain(primary_cutoff).chain(failed).min();
    let until = cutoff.map_or(audio_now, |end| end.min(audio_now));
    if opponent.ghost.is_some() {
        let judgements = score_battle_ghost_through(opponent, until);
        publish_battle_judgements(session, judgements, until);
        return;
    }
    if opponent_gauge_failed(opponent) {
        return;
    }
    advance_scoring(session, audio_now, until, cutoff, ScoringTarget::Opponent);
    let rival = session.opponent.independent.as_mut().unwrap();
    if let Some(end) = rival.replay_player.as_ref().and_then(|p| p.kaleid.as_ref())
        && end.finished_early
        && end.ended_at <= audio_now
    {
        super::conditional::finalize_defaults(&rival.chart, &mut rival.conditional, end.ended_at);
    }
}

/// Ghost data only describes judgement buckets. Do not run the input,
/// hold or miss engines, or use the estimated gauge to truncate the history.
fn score_battle_ghost_through(
    opponent: &mut BattleOpponentSession,
    until: TimeUs,
) -> Vec<DisplayJudgementEvent> {
    let mut judgements = Vec::new();
    while let Some(event) = opponent.ghost.as_mut().and_then(|ghost| ghost.next_through(until)) {
        let display = apply_opponent_judgement(opponent, event);
        update_battle_opponent_skin_timers(
            opponent,
            std::slice::from_ref(&display),
            display.display_time,
        );
        judgements.push(display);
    }
    judgements
}

fn score_battle_opponent_through(
    session: &mut GameSession,
    step: &super::conditional::ScoringStep,
    cutoff: Option<TimeUs>,
) {
    let opponent = session.opponent.independent.as_ref().unwrap();
    // An LR2 replay without a recorded position (`input_limit` is `usize::MAX`) delivers its edges
    // of the evaluation's millisecond only up to the evaluation, which the final call below
    // reaches. A tick at that millisecond would poll it first, with the edges before the
    // evaluation still undelivered, and they would never be polled; with a stop or a closed host
    // at that millisecond it would even deliver the edges after the evaluation. So the ticks stop
    // before that millisecond, and leave the polling through the branch to the final call, as the
    // main session's single call does.
    let hold_back = opponent.conditional.legacy_poll_through
        && opponent.replay_player.is_some()
        && step.input_limit == usize::MAX;
    let first_held = if hold_back { step.until.0.div_euclid(1000) * 1000 } else { i64::MAX };
    let mut ticks = opponent.replay_player.as_ref().map(|p| {
        p.scoring_times_through(step.until, cutoff).take_while(move |time| time.0 < first_held)
    });
    if hold_back {
        session.opponent.independent.as_mut().unwrap().conditional.legacy_poll_through = false;
    }
    while !session.play_end_reached() && !session.apply_play_end_request(false) {
        let time = match &mut ticks {
            Some(ticks) => ticks.next(),
            None => next_battle_opponent_time(
                session.opponent.independent.as_ref().unwrap(),
                step.until,
            ),
        };
        let Some(time) = time else { break };
        let before = session.opponent.independent.as_ref().unwrap().conditional.processed_time;
        advance_battle_opponent_at(session, time, step.input_limit);
        let rival = session.opponent.independent.as_mut().unwrap();
        if let Some(replay) = &mut rival.replay_player {
            replay.complete_scoring_tick(time);
        } else if rival.conditional.processed_time == before {
            // An update that scored nothing would be offered again.
            break;
        }
        if opponent_gauge_failed(rival) {
            return;
        }
    }
    if hold_back {
        session.opponent.independent.as_mut().unwrap().conditional.legacy_poll_through = true;
    }
    // Conditional charts also finish the exact (possibly fractional) interval, like
    // the primary judge. Two inputs on this boundary can straddle the chart change.
    if !session.play_end_reached()
        && session.opponent.independent.as_ref().unwrap().chart.metadata.conditional.is_some()
    {
        advance_battle_opponent_at(session, step.until, step.input_limit);
    }
}

/// Preserve the fixed scoring cadence while a judgement/hold is pending, but
/// jump across idle chart intervals. Compute lazily so a stall does not allocate
/// one timestamp per millisecond, and newly selected branches are seen immediately.
pub(super) fn next_battle_opponent_time(
    opponent: &BattleOpponentSession,
    now: TimeUs,
) -> Option<TimeUs> {
    let previous = opponent.conditional.processed_time.unwrap_or(TimeUs(-1));
    if previous >= now {
        return None;
    }
    if opponent.judge.is_legacy() {
        // One update polls every whole millisecond up to `now` and records the
        // last one it polled. AUTO presses a note at the first poll at or after
        // it, so it has nothing due either until a new millisecond is reached.
        let last_poll = TimeUs(now.0.div_euclid(1_000).saturating_mul(1_000));
        return (previous < last_poll && !opponent.gauge.current_closes_play_on_zero())
            .then_some(now);
    }
    if !uses_fixed_opponent_clock(opponent) {
        return Some(now);
    }
    let next_tick = TimeUs(previous.0.div_euclid(1_000).saturating_add(1).saturating_mul(1_000));
    let pending = opponent.judge.hln_body_visuals().next().is_some()
        || opponent.lane_hcn_timer[..opponent.chart.layout_key_mode().pattern_len()]
            .iter()
            .any(Option::is_some)
        || opponent.chart.layout_key_mode().active_lanes().iter().any(|lane| {
            let state = &opponent.judge.core.lanes[lane.index()];
            state.active_long.is_some()
                || opponent.chart.notes_for_lane(*lane)[state.next_note_index..]
                    .iter()
                    .take_while(|note| note.time <= previous)
                    .any(|note| {
                        matches!(note.kind, NoteKind::Tap | NoteKind::LongStart)
                            && !opponent.judge.core.judged_notes.contains_key(&note.id)
                    })
        });
    if pending {
        return Some(next_tick.min(now));
    }
    let next_event = opponent
        .chart
        .lane_notes
        .iter()
        .filter_map(|notes| {
            notes.get(notes.partition_point(|note| note.time <= previous)).map(|note| note.time)
        })
        .chain(super::conditional::next_evaluation_for(&opponent.chart, &opponent.conditional))
        .min()
        .unwrap_or(now);
    // Events were previously consumed at the following millisecond tick. Keep
    // that rounding, while still processing a partial final frame at `now`.
    let event_tick =
        TimeUs(next_event.0.saturating_add(999).div_euclid(1_000).saturating_mul(1_000));
    Some(event_tick.max(next_tick).min(now))
}

fn uses_fixed_opponent_clock(opponent: &BattleOpponentSession) -> bool {
    super::conditional::uses_ordered_timeline(&opponent.chart)
        || opponent.judge.has_hln(&opponent.chart)
}

fn advance_battle_opponent_at(session: &mut GameSession, now: TimeUs, input_limit: usize) {
    // LR2 polls whole milliseconds; a boundary inside one is no poll.
    if session.opponent.independent.as_ref().is_some_and(|rival| rival.judge.is_legacy()) {
        score_battle_opponent_at(session, now, input_limit);
        return;
    }
    let boundaries = {
        let Some(opponent) = session.opponent.independent.as_ref() else { return };
        let previous = opponent.conditional.processed_time.unwrap_or(TimeUs(-1));
        let reflections = opponent.judge.bpm_reflections(&opponent.chart);
        let start = reflections.partition_point(|point| point.time <= previous);
        let mut boundaries = reflections[start..]
            .iter()
            .take_while(|point| point.time <= now)
            .flat_map(|point| [TimeUs(point.time.0 - 1), point.time])
            .filter(|&time| time > previous && time < now)
            .collect::<Vec<_>>();
        opponent.judge.append_hcn_boundaries(&opponent.chart, previous, now, &mut boundaries);
        boundaries.sort_unstable();
        boundaries.dedup();
        boundaries
    };
    for time in boundaries {
        score_battle_opponent_at(session, time, input_limit);
    }
    score_battle_opponent_at(session, now, input_limit);
}

fn score_battle_opponent_at(session: &mut GameSession, now: TimeUs, input_limit: usize) {
    use crate::replay::TimedInput;
    let playback_rate_percent = session.audio_clock.playback_rate_percent();
    let host_closed_at = session.scoring_closed_at.filter(|_| session.state == PlayState::Failed);
    let Some(opponent) = &mut session.opponent.independent else {
        return;
    };
    // The LR2 clock keeps its own last polled millisecond.
    let legacy = opponent.judge.is_legacy();
    if !legacy {
        if opponent.conditional.processed_time.is_some_and(|time| now < time) {
            return;
        }
        opponent.conditional.processed_time = Some(now);
        if opponent_gauge_failed(opponent) {
            return;
        }
    }

    let rate = if opponent.replay_player.is_some() {
        opponent.replay_judge_rate_percent
    } else {
        playback_rate_percent
    };
    // The first update may jump directly to a note/zone boundary. Set this
    // before inputs, which can themselves settle a zone at that same timestamp.
    opponent.judge.core.auto_lanes =
        opponent.autoplay.as_ref().map_or([false; LANE_COUNT], |auto| auto.lane_mask());

    let display_judgements = if legacy {
        score_legacy_opponent(opponent, now, input_limit, rate, host_closed_at)
    } else {
        let inputs: Vec<_> = if let Some(replay) = &mut opponent.replay_player {
            replay.poll_timed_until(now, input_limit).collect()
        } else if let Some(autoplay) = &mut opponent.autoplay {
            autoplay
                .poll_until(&opponent.chart, now)
                .into_iter()
                .map(|input| TimedInput::new(input, None))
                .collect()
        } else {
            Vec::new()
        };
        if !inputs.is_empty() {
            sync_opponent_judge_windows(opponent, now, rate);
        }
        let mut display_judgements = super::input::apply_timed_inputs(opponent, inputs, now);
        sync_opponent_judge_windows(opponent, now, rate);
        advance_opponent_passage(opponent, now, true, &mut display_judgements);
        update_battle_opponent_hcn(opponent, now);
        display_judgements
    };
    update_battle_opponent_skin_timers(opponent, &display_judgements, now);

    publish_battle_judgements(session, display_judgements, now);
}

pub(super) fn battle_display_lane(
    judgement: &JudgementEvent,
    primary: Option<(&JudgeEngine, &PlayableChart)>,
    display_mode: LayoutKeyMode,
) -> Lane {
    let source = primary
        .and_then(|(judge, chart)| judge.note_by_id(chart, judgement.note_id?))
        .map_or(judgement.lane, |note| note.lane);
    if display_mode.is_second_player(source) { source } else { display_mode.flipped_lane(source) }
}

fn publish_battle_judgements(
    session: &mut GameSession,
    mut display_judgements: Vec<DisplayJudgementEvent>,
    now: TimeUs,
) {
    let Some(opponent) = &session.opponent.independent else { return };
    if !opponent.publish_display_judgements {
        return;
    }
    let display_uses_primary_arrangement = opponent.display_uses_primary_arrangement;
    let ghost = opponent.ghost.is_some();

    for display in &mut display_judgements {
        display.judgement.lane = battle_display_lane(
            &display.judgement,
            display_uses_primary_arrangement.then_some((&session.judge, &session.chart)),
            session.chart.layout_key_mode(),
        );
        display.judgement.affects_score = false;
        let lane = display.judgement.lane.index();
        if ghost
            && session.display_only_lane_mask[lane]
            && !matches!(display.judgement.judge, Judge::Poor | Judge::EmptyPoor)
        {
            // Purely visual pulses. Never inject a key into the primary input,
            // recorded replay, keysounds or held-key tracking.
            session.lane_keyon_started_at[lane] = Some(display.display_time);
            session.lane_keyoff_started_at[lane] = None;
        }
        push_skin_runtime_event(
            session,
            SkinRuntimeEventKind::Judgement(display.judgement.clone()),
        );
    }
    if ghost {
        for (lane, &display_only) in session.display_only_lane_mask.iter().enumerate() {
            if display_only && let Some(start) = session.lane_keyon_started_at[lane] {
                let release = TimeUs(start.0.saturating_add(AUTO_KEYBEAM_DURATION_US));
                if now >= release {
                    session.lane_keyon_started_at[lane] = None;
                    session.lane_keyoff_started_at[lane] = Some(release);
                }
            }
        }
    }
    session
        .recent_judgements
        .extend(display_judgements.iter().map(|display| display.judgement.clone()));
    session.recent_display_judgements.extend(display_judgements);
}

/// An LR2 opponent polls its replay or autoplay edges on the same clock as
/// the primary session, so a replay judges the same way as an opponent.
fn score_legacy_opponent(
    opponent: &mut BattleOpponentSession,
    now: TimeUs,
    input_limit: usize,
    rate: u16,
    host_closed_at: Option<TimeUs>,
) -> Vec<DisplayJudgementEvent> {
    use crate::replay::TimedInput;
    let mut player = super::legacy_poll::LegacyOpponent { opponent, rate, host_closed_at };
    if super::legacy_poll::legacy_before_first_poll(&player, now) {
        return Vec::new();
    }
    let replay_now = super::legacy_poll::legacy_replay_now(&player, now, input_limit);
    let auto_until = super::legacy_poll::legacy_auto_until(&player, now);
    let opponent = &mut *player.opponent;
    let mut inputs: Vec<_> = opponent
        .replay_player
        .as_mut()
        .map(|replay| replay.poll_timed_until(replay_now, input_limit).collect())
        .unwrap_or_default();
    if let Some(autoplay) = &mut opponent.autoplay {
        inputs.extend(
            autoplay
                .poll_edges_until(&opponent.chart, auto_until)
                .into_iter()
                .map(TimedInput::auto),
        );
    }
    super::legacy_poll::process_legacy_timed_inputs(&mut player, inputs, now)
}

pub(super) fn sync_opponent_judge_windows(
    opponent: &mut BattleOpponentSession,
    now: TimeUs,
    rate: u16,
) {
    let percent = judge_percent_for_play(
        &opponent.chart,
        opponent.replay_player.as_ref(),
        now,
        opponent.rule_mode,
    );
    opponent.judge.set_ranked_window_set(
        opponent.base_judge_windows,
        percent,
        opponent.rule_mode,
        opponent.chart.metadata.key_modes.rule(),
        rate,
    );
}
impl super::input::InputScoring for BattleOpponentSession {
    type Event = DisplayJudgementEvent;
    type Outcome = JudgeOutcome;
    fn stopped(&self) -> bool {
        opponent_gauge_failed(self)
    }
    fn has_mines(&self) -> bool {
        self.judge.has_mines(&self.chart)
    }

    fn advance_to_input(
        &mut self,
        first: crate::replay::TimedInput,
        has_mines: bool,
        events: &mut Vec<Self::Event>,
    ) -> TimeUs {
        advance_opponent_passage(self, first.before_input(), has_mines, events);
        let time = first.delivery_time();
        events.extend(apply_battle_opponent_hcn_gauge(self, time));
        if self.replay_player.is_some() {
            sync_opponent_judge_windows(self, first.input.time, self.replay_judge_rate_percent);
        }
        time
    }

    fn judge_edge(
        &mut self,
        edge: crate::replay::TimedInput,
        _now: TimeUs,
    ) -> (InputEvent, JudgeOutcome) {
        let input = edge.input;
        let judge_time = if input.source == InputSource::Auto {
            input.time
        } else {
            opponent_reflected_time(self, input.time).unwrap_or(input.time)
        };
        let lane = input.lane.index();
        let outcome = self.judge.process_input_at(&self.chart, input, judge_time, false);
        let held = &mut self.lane_key_hold[lane];
        held.apply_input(input, self.judge.core.representative_long(input.lane), false);
        if input.kind == InputKind::Press {
            self.lane_keyon_started_at[lane] = Some(input.time);
        } else if !held.is_held() {
            self.lane_keyon_started_at[lane] = None;
        }
        (input, outcome)
    }
    fn pass_mines(&mut self, time: TimeUs) -> Vec<Self::Event> {
        let outcome = battle_opponent_passes(self, time);
        apply_battle_opponent_outcome(self, outcome)
    }
    fn apply_judgement(&mut self, _input: InputEvent, outcome: JudgeOutcome) -> Vec<Self::Event> {
        apply_battle_opponent_outcome(self, outcome)
    }
    fn update_hold(&mut self, time: TimeUs) {
        update_battle_opponent_hcn(self, time);
    }
}

pub(super) fn opponent_gauge_failed(opponent: &BattleOpponentSession) -> bool {
    // LR2 stops polling on any chart, but only after all lanes of the current poll.
    !opponent.conditional.legacy_polling
        && opponent.gauge.current_closes_play_on_zero()
        && (opponent.judge.is_legacy()
            || opponent
                .practice_section()
                .map_or_else(|| opponent.judge.has_hcn(&opponent.chart), |section| section.has_hcn))
}

fn advance_opponent_passage(
    opponent: &mut BattleOpponentSession,
    at: TimeUs,
    check_mines: bool,
    judgements: &mut Vec<DisplayJudgementEvent>,
) {
    judgements.extend(apply_battle_opponent_hcn_gauge(opponent, at));
    if check_mines && !opponent_gauge_failed(opponent) {
        let outcome = battle_opponent_passes(opponent, at);
        judgements.extend(apply_battle_opponent_outcome(opponent, outcome));
    }
    if !opponent_gauge_failed(opponent) {
        let outcome = battle_opponent_misses(opponent, at);
        judgements.extend(apply_battle_opponent_outcome(opponent, outcome));
    }
}

pub(super) fn opponent_reflected_time(
    opponent: &BattleOpponentSession,
    at: TimeUs,
) -> Option<TimeUs> {
    use bmz_chart::timing::{bpm_reflection_at, reflect_time};

    bpm_reflection_at(&opponent.judge.bpm_reflections(&opponent.chart), at)
        .map(|point| reflect_time(at, point.time))
}

fn battle_opponent_misses(opponent: &mut BattleOpponentSession, at: TimeUs) -> JudgeOutcome {
    let reflected = opponent_reflected_time(opponent, at);
    let autoplay = opponent.autoplay.as_ref();
    opponent.judge.process_misses_at(
        &opponent.chart,
        at,
        |lane| {
            if autoplay.is_some_and(|auto| auto.is_lane_enabled(lane)) {
                at
            } else {
                reflected.unwrap_or(at)
            }
        },
        false,
    )
}

fn battle_opponent_passes(opponent: &mut BattleOpponentSession, at: TimeUs) -> JudgeOutcome {
    let mut held = opponent.lane_keyon_started_at;
    if let Some(autoplay) = &opponent.autoplay {
        for &lane in opponent.chart.layout_key_mode().active_lanes() {
            if autoplay.is_lane_enabled(lane) {
                held[lane.index()] = None;
            }
        }
    }
    let reflected = opponent_reflected_time(opponent, at);
    opponent.judge.process_mine_passes_at(&opponent.chart, at, reflected, &held)
}

pub(super) fn apply_battle_opponent_outcome(
    opponent: &mut BattleOpponentSession,
    mut outcome: JudgeOutcome,
) -> Vec<DisplayJudgementEvent> {
    if opponent_gauge_failed(opponent) {
        return Vec::new();
    }
    let has_hln = if let Some(section) = opponent.practice_section() {
        section.retain_effects(&mut outcome);
        section.has_hln
    } else {
        opponent.judge.has_hln(&opponent.chart)
    };
    if let Some(effects) = super::judgement::take_ordered_effects(&mut outcome, has_hln) {
        use super::judgement::Effect;
        let mut judgements = Vec::new();
        for (time, _, effect) in effects {
            // An LR2 poll finishes all its lanes before the gauge closes play.
            if !opponent.conditional.legacy_polling && opponent.gauge.current_closes_play_on_zero()
            {
                break;
            }
            let previous = opponent.gauge.current().value;
            #[cfg(test)]
            if let Effect::Hold(event) = &effect {
                super::hcn::hold_log::push(super::hcn::hold_log::Owner::Opponent, event);
            }
            match effect {
                Effect::Judge(event) => {
                    opponent.score.apply(&event);
                    if event.affects_score {
                        opponent.gauge.apply_judge(event.judge, 1.0);
                    }
                    judgements.push(DisplayJudgementEvent {
                        display_time: event.time,
                        judgement: event,
                        combo: opponent.score.combo,
                    });
                }
                Effect::Hold(event) if event.increase => opponent.gauge.apply_hcn_hold(),
                Effect::Hold(_) => opponent.gauge.apply_hcn_drain(),
                Effect::Mine(event) => {
                    apply_mine_hit(
                        &mut opponent.gauge,
                        Some(&mut opponent.score),
                        opponent.rule_mode,
                        event.damage,
                        None,
                    );
                }
                Effect::Potion(event) => opponent.gauge.apply_potion(event.recovery),
            }
            let current = opponent.gauge.current();
            update_gauge_increase_timer_state(
                &mut opponent.gauge_increase_started_at,
                previous,
                current.value,
                current.definition.max,
                time,
            );
        }
        return judgements;
    }
    let mut display_judgements = Vec::with_capacity(outcome.events.len());
    outcome.events.sort_by_key(|event| event.time);
    for event in outcome.events {
        display_judgements.push(apply_opponent_judgement(opponent, event));
    }
    for mine in outcome.mine_hits {
        apply_mine_hit(
            &mut opponent.gauge,
            Some(&mut opponent.score),
            opponent.rule_mode,
            mine.damage,
            None,
        );
    }
    display_judgements
}

fn apply_opponent_judgement(
    opponent: &mut BattleOpponentSession,
    event: JudgementEvent,
) -> DisplayJudgementEvent {
    opponent.score.apply(&event);
    if event.affects_score {
        let previous_gauge = opponent.gauge.current().value;
        opponent.gauge.apply_judge(event.judge, 1.0);
        let current = opponent.gauge.current();
        update_gauge_increase_timer_state(
            &mut opponent.gauge_increase_started_at,
            previous_gauge,
            current.value,
            current.definition.max,
            event.time,
        );
    }
    DisplayJudgementEvent {
        display_time: event.time,
        judgement: event,
        combo: opponent.score.combo,
    }
}

fn update_battle_opponent_skin_timers(
    opponent: &mut BattleOpponentSession,
    display_judgements: &[DisplayJudgementEvent],
    now: TimeUs,
) {
    let current = opponent.gauge.current();
    update_gauge_max_timer_state(
        &mut opponent.gauge_increase_started_at,
        &mut opponent.gauge_max_started_at,
        current.value,
        current.definition.max,
        now,
    );
    update_battle_opponent_full_combo_timer(opponent, display_judgements, now);
}

fn update_battle_opponent_full_combo_timer(
    opponent: &mut BattleOpponentSession,
    display_judgements: &[DisplayJudgementEvent],
    now: TimeUs,
) {
    if opponent.full_combo_started_at.is_some()
        || opponent.ghost.as_ref().is_some_and(|ghost| !ghost.is_finished())
        || !full_combo_ready(
            &opponent.score,
            opponent.scored_total_notes,
            opponent.display_chart(),
            &opponent.conditional,
            &opponent.judge,
            now,
        )
    {
        return;
    }
    opponent.full_combo_started_at = display_judgements
        .iter()
        .rev()
        .find(|display| display.judgement.affects_score && display.judgement.note_id.is_some())
        .map(|display| display.judgement.time)
        .or(Some(TimeUs(now.0.max(0))));
}

fn full_combo_ready(
    score: &ScoreState,
    total: u32,
    chart: &PlayableChart,
    conditional: &super::conditional::ConditionalRuntime,
    judge: &JudgeEngine,
    now: TimeUs,
) -> bool {
    // The current DEFAULT may still be replaced by a longer suffix.
    total != 0
        && score.past_notes >= total
        && score.combo >= total
        && super::conditional::next_evaluation_for(chart, conditional).is_none()
        && !judge.has_hln_after(chart, now)
}

pub(super) fn update_full_combo_timer(session: &mut GameSession, judgements: &[JudgementEvent]) {
    update_full_combo_timer_at(session, judgements, session.audio_clock.now());
}

fn update_full_combo_timer_at(
    session: &mut GameSession,
    judgements: &[JudgementEvent],
    now: TimeUs,
) {
    // Display-only 2P shares the primary chart and branch decisions.
    let ready = |score: &ScoreState| {
        full_combo_ready(
            score,
            session.scored_total_notes,
            &session.chart,
            &session.conditional,
            &session.judge,
            now,
        )
    };
    if session.opponent.full_combo_started_at.is_none()
        && session.opponent.score.as_ref().is_some_and(ready)
    {
        session.opponent.full_combo_started_at = judgements
            .iter()
            .rev()
            .find(|event| {
                session.display_only_lane_mask[event.lane.index()] && event.note_id.is_some()
            })
            .map(|event| event.time)
            .or(Some(now));
    }
    if session.full_combo_started_at.is_none() && ready(&session.score) {
        session.full_combo_started_at = judgements
            .iter()
            .rev()
            .find(|event| event.affects_score && event.note_id.is_some())
            .map(|event| event.time)
            .or(Some(now));
    }
}

pub fn should_finish(session: &GameSession, audio_now: TimeUs) -> bool {
    session.judge.is_exhausted(&session.chart) && playback_deadline_passed(session, audio_now)
}

fn playback_deadline_passed(session: &GameSession, audio_now: TimeUs) -> bool {
    let end_time = session.result_wait_end_time.unwrap_or(session.chart.end_time);
    super::conditional::next_evaluation(session).is_none()
        && session.bgm_scheduler.is_done(&session.chart)
        && audio_now.0 > end_time.0.saturating_add(SESSION_END_MARGIN_US)
}

/// 採用する結果が確定し、これ以上スコア・ゲージ・判定詳細が変化しない状態かを返す。
///
/// 一度採点を閉じたセッションは、その後のオフセット変更や時計によらず確定のまま扱う。
/// 未確定のセッションでは [`natural_result_settled`] の条件を `audio_now` で確認する。
pub fn result_is_settled(session: &GameSession, audio_now: TimeUs) -> bool {
    session.scoring_closed_at.is_some() || natural_result_settled(session, audio_now)
}

/// 通常完走で、最終ノーツに対する Poor / Empty Poor / Mine の SLOW 側受付が終わり、
/// その範囲の採点処理も完了したかを返す。
///
/// - 全ノーツ（LN/CN/HCN の終端を含む）が判定済みであること。
/// - 人間入力が採点対象に残る場合、以後に取得する入力の判定時刻
///   (`取得時刻 + input_offset_us`) が `E + W` を超えること。
///   負の補正では入力配送の猶予も含めて待つ。
/// - フルリプレイでは、外側の時計ではなく実際に処理を終えた 1ms tick が `E + W` を超えること。
///   記録済み入力には現在のオフセットを再適用しないため、負オフセット分は待たない。
/// - 独立した対戦相手を持つ場合は、その採点も同じ条件で終わっていること。
///
/// `E` は不可視ノーツを除く判定対象・地雷・LN終端の最終時刻
/// （対象が無い譜面では従来の `chart.end_time`）、`W` は適用済み判定窓の
/// [`JudgeWindows::result_settle_margin_us`]（ルール・キー種別・ランク・再生速度を反映済み）。
/// 判定窓の境界 (`delta == W`) は Empty Poor として受け付けるため、比較は厳密な `>` にする。
/// `PlayState` は確認しない。採点を閉じる判断は `Playing` の更新内でだけ行う。
pub fn natural_result_settled(session: &GameSession, audio_now: TimeUs) -> bool {
    if super::conditional::next_evaluation(session).is_some()
        || !session.judge.is_exhausted(&session.chart)
    {
        return false;
    }
    let deadline = result_scoring_deadline(session);
    let primary_settled = if session.replay_player.is_some() && session.replay_lane_mask.is_none() {
        let scored = if super::input::uses_ordered_inputs(session)
            || super::input::uses_legacy_poll(session)
        {
            session.conditional.processed_time
        } else {
            session.replay_player.as_ref().and_then(ReplayPlayer::scored_until)
        };
        scored.is_some_and(|scored| scored.0 > deadline)
    } else {
        let delay = session.input_scoring_delay_us();
        audio_now.0.saturating_sub(delay) > deadline
            && (delay == 0 || session.conditional.processed_time.is_some_and(|at| at.0 > deadline))
    };
    primary_settled
        && session
            .opponent
            .independent
            .as_ref()
            .is_none_or(|opponent| battle_opponent_result_settled(opponent, audio_now))
}

fn result_scoring_deadline(session: &GameSession) -> i64 {
    session
        .judge
        .result_end_time(&session.chart)
        .0
        .saturating_add(session.judge.core.window_set.result_settle_margin_us())
}

impl GameSession {
    /// Chart-time delay for passive passage. Leave 3 ms of real time for input delivery.
    pub(crate) fn input_scoring_delay_us(&self) -> i64 {
        if self.offsets.input_offset_us >= 0
            || (self.replay_player.is_some() && self.replay_lane_mask.is_none())
            || self.autoplay.as_ref().is_some_and(AutoplayController::is_full)
        {
            return 0;
        }
        let delivery_us = 3_000 * i64::from(self.audio_clock.playback_rate_percent()) / 100;
        self.offsets.input_offset_us.saturating_neg().saturating_add(delivery_us)
    }
}

fn primary_score_time(session: &GameSession, audio_now: TimeUs) -> TimeUs {
    let delay = session.input_scoring_delay_us();
    if delay == 0 {
        return audio_now;
    }
    // A received input can be judged immediately. Integrate everything preceding it
    // first, and never undo that progress on a later wake without input.
    session
        .conditional
        .pending_inputs
        .iter()
        .map(|input| input.time)
        .filter(|&time| time <= audio_now)
        .chain(session.conditional.processed_time)
        .fold(TimeUs(audio_now.0.saturating_sub(delay)), TimeUs::max)
}

fn battle_opponent_result_settled(opponent: &BattleOpponentSession, audio_now: TimeUs) -> bool {
    if let Some(ghost) = &opponent.ghost {
        // There is no pending input/miss window and the judge cursor is unused.
        return ghost.is_finished();
    }
    if opponent_gauge_failed(opponent) {
        return true;
    }
    if super::conditional::next_evaluation_for(&opponent.chart, &opponent.conditional).is_some() {
        return false;
    }
    if let Some(replay) = &opponent.replay_player
        && let Some(end) = replay.explicit_finish_at()
    {
        let finished = replay.scored_until().is_some_and(|scored| scored >= end)
            || (end.0 < 0 && replay.events.first().is_none_or(|e| e.delivery_time() > end));
        if finished || replay.practice_section.is_none() {
            return finished;
        }
    }
    // Practice keeps the original chart for input matching. Later placements
    // outside the round cannot keep the result open.
    if let Some(section) = opponent.practice_section() {
        // A late empty POOR can still affect the section gauge after its
        // last visible note. Include the following millisecond for LR2 polling.
        if let Some(last) = section.last_input
            && opponent
                .replay_player
                .as_ref()
                .and_then(ReplayPlayer::scored_until)
                .is_none_or(|scored| scored <= last)
        {
            return false;
        }
    } else if !opponent.judge.is_exhausted(&opponent.chart) {
        return audio_now.0 > opponent.chart.end_time.0.saturating_add(SESSION_END_MARGIN_US)
            && bmz_chart::timing::bpm_reflection_at(
                &opponent.judge.bpm_reflections(&opponent.chart),
                audio_now,
            )
            .is_some();
    }
    let deadline = opponent
        .judge
        .result_end_time(opponent.display_chart())
        .0
        .saturating_add(opponent.judge.core.window_set.result_settle_margin_us());
    let progress = match &opponent.replay_player {
        Some(replay) => replay.scored_until().map_or(i64::MIN, |scored| scored.0),
        None => audio_now.0,
    };
    progress > deadline
}

use super::*;

fn schedule_chart_audio(session: &mut GameSession, until: TimeUs, audio: &mut dyn AudioScheduler) {
    // A queued DEFAULT voice cannot be recalled reliably by the audio callback.
    // Keep the look-ahead strictly before the next undecided branch, even in READY.
    let until = super::conditional::next_evaluation(session)
        .map_or(until, |at| until.min(TimeUs(at.0.saturating_sub(1))));
    // BGM・自動キー音はchart 0に間に合うようREADY中もschedule-aheadする。
    // 判定・入力起因のkeysound・MineはPlayingに入るまで開始しない。
    session.bgm_scheduler.schedule_until(
        &session.chart,
        &session.audio_clock,
        until,
        session.audio_mix.bgm_gain(),
        audio,
    );

    // キー音自動再生モード: ノーツの押下有無に関わらず、譜面の生タイミングで
    // キー音を鳴らす。入力オフセット・表示オフセットは適用しない。
    // 押鍵時のキー音は `schedule_keysounds` 側で抑制する。
    // 部分オートでは、自動演奏のレーンだけを予約する。
    if let Some(lanes) = scheduled_keysound_lanes(session) {
        let skipped = lanes.map(|enabled| !enabled);
        session.auto_keysound_scheduler.schedule_until(
            &session.chart,
            &skipped,
            &session.audio_clock,
            until,
            session.audio_mix.key_gain(),
            audio,
            &session.play_end,
        );
    }
}
