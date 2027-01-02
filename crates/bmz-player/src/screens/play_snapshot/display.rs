use super::*;

pub(super) fn display_judge_counts(session: &GameSession) -> DisplayJudgeCounts {
    display_judge_counts_for_score(&session.score)
}

pub(super) fn display_judge_counts_for_score(
    score: &bmz_gameplay::score::ScoreState,
) -> DisplayJudgeCounts {
    let judges = &score.judges;
    DisplayJudgeCounts {
        pgreat: judges.fast_pgreat + judges.slow_pgreat,
        great: judges.fast_great + judges.slow_great,
        good: judges.fast_good + judges.slow_good,
        bad: judges.fast_bad + judges.slow_bad,
        poor: judges.fast_poor + judges.slow_poor,
        empty_poor: judges.fast_empty_poor + judges.slow_empty_poor,
    }
}

/// The battle opponent's score and gauge, without the Play scene's timers.
pub(super) fn opponent_render_snapshot(
    opponent: &bmz_gameplay::session::OpponentDisplayState<'_>,
) -> OpponentRenderSnapshot {
    let gauge = opponent.gauge.current();
    OpponentRenderSnapshot {
        combo: opponent.score.combo,
        max_combo: opponent.score.max_combo,
        ex_score: opponent.score.ex_score(),
        total_notes: opponent.total_notes,
        past_notes: opponent.score.past_notes,
        judge_counts: display_judge_counts_for_score(opponent.score),
        fast_slow_counts: display_fast_slow_counts(opponent.score),
        gauge: gauge.value,
        gauge_type: gauge.definition.gauge_type as i32,
        gauge_max: gauge.definition.max,
        gauge_border: gauge.definition.border,
        ..Default::default()
    }
}

pub(super) fn local_battle_snapshot(
    session: &GameSession,
    chart_now: TimeUs,
    previous: Option<Box<bmz_render::snapshot::LocalBattleSnapshot>>,
) -> Option<Box<bmz_render::snapshot::LocalBattleSnapshot>> {
    let player = session.opponent.local.as_ref()?;
    let other = &player.session;
    let lane_now = lane_render_time(other, chart_now);
    let now_bpm = other.timing_map.bpm_at_time(lane_now);
    let mut local = previous.unwrap_or_default();
    *local = bmz_render::snapshot::LocalBattleSnapshot {
        name: player.name.clone(),
        guest: player.guest,
        gauge_type: other.gauge.current().definition.gauge_type as i32,
        gauge_auto_shift: crate::skin_extension::gauge_auto_shift_index(other.gauge.auto_shift_mode)
            as i32,
        bottom_shiftable_gauge: crate::skin_extension::bottom_shiftable_gauge_index(
            other.gauge.bottom_shiftable_gauge,
        ) as i32,
        hsfix: other.hsfix_index,
        auto_scratch: other.auto_scratch_lanes[Lane::Scratch.index()],
        lane_cover: crate::config::play::clamp_lane_cover_for_lift(other.lane_cover, other.lift),
        hidden: other.hidden_cover,
        lift: other.lift,
        sudden_enabled: other.lanecover_enabled && other.lane_cover_visible,
        hidden_enabled: other.hidden_enabled,
        lift_enabled: other.lift_enabled,
        constant_enabled: other.constant_enabled,
        visual_offset_ms: (other.offsets.visual_offset_us / 1000) as i32,
        visual_offset_auto_adjust: other.input_offset_auto_adjust_enabled,
        hispeed: other.hispeed,
        display_hispeed: display_hispeed_for_session(other),
        floating: other.hispeed_mode == bmz_gameplay::session::HispeedMode::Floating,
        normal_hispeed_level: other.normal_hispeed_level,
        normal_base: other.base_hispeed_mode == bmz_gameplay::session::HispeedMode::Normal,
        target_green_number: other.target_green_number,
        duration_ms: note_display_duration_ms(
            other,
            now_bpm,
            current_scroll_multiplier_for_session(other, lane_now),
        ),
        now_bpm,
        changing: other.lane_cover_changing,
        primary_auto_scratch: session.auto_scratch_lanes[Lane::Scratch.index()],
        primary_failed: session.gauge.current_closes_play_on_zero()
            || session.state == bmz_gameplay::session::PlayState::Failed,
        failed: other.gauge.current_closes_play_on_zero()
            || other.state == bmz_gameplay::session::PlayState::Failed,
        aborted: session.manually_stopped || other.manually_stopped,
        // READY option changes leave the existing playfield projection in
        // place, just like the primary side, until the next projection.
        ..*local
    };
    Some(local)
}

pub(super) fn ghost_ex_score_at_progress(ghost: &[u8], past_notes: u32) -> u32 {
    ghost.iter().take(past_notes as usize).map(|&judge| ghost_ex_value(judge)).sum()
}

pub(super) fn ghost_ex_value(judge: u8) -> u32 {
    match judge {
        0 => 2,
        1 => 1,
        _ => 0,
    }
}

pub(super) fn display_fast_slow_counts(
    score: &bmz_gameplay::score::ScoreState,
) -> bmz_render::snapshot::FastSlowJudgeCounts {
    let judges = &score.judges;
    bmz_render::snapshot::FastSlowJudgeCounts {
        fast_pgreat: judges.fast_pgreat,
        slow_pgreat: judges.slow_pgreat,
        fast_great: judges.fast_great,
        slow_great: judges.slow_great,
        fast_good: judges.fast_good,
        slow_good: judges.slow_good,
        fast_bad: judges.fast_bad,
        slow_bad: judges.slow_bad,
        fast_poor: judges.fast_poor,
        slow_poor: judges.slow_poor,
        fast_empty_poor: judges.fast_empty_poor,
        slow_empty_poor: judges.slow_empty_poor,
    }
}

pub(super) fn display_judgement(
    event: &JudgementEvent,
    combo: u32,
    display_time: TimeUs,
    ghost: bool,
) -> DisplayJudgement {
    // The ghost stores the judgement bucket only. Its scheduled note time is
    // neither an input timestamp nor evidence of an exact hit.
    let side = (!ghost).then_some(event.side);
    DisplayJudgement {
        lane: event.lane,
        judge: event.judge,
        side,
        text: format!("{}{}", judge_text(event.judge), side.map_or("", side_suffix)),
        combo: if event.judge == Judge::EmptyPoor { 0 } else { combo },
        delta_us: event.delta.0,
        time: display_time,
        is_miss: event.judge == Judge::Poor || (ghost && event.judge == Judge::EmptyPoor),
        timing_ms_suppressed: ghost,
    }
}

/// PGREATのFAST/SLOW表示を設定に合わせる。方向を表示しないときはテキストの接尾辞も消す。
///
/// - `Auto`: PGREAT は常に非表示。GREAT 以下は常時表示（beatoraja 準拠）。threshold_ms 無視。
/// - `ThresholdMs`: PGREAT かつ |delta| < threshold_ms なら非表示。GREAT 以下は常時表示。
///   閾値未満では数値ref 525も隠す。閾値0・誤差0 µsでは方向なしで数値0 msを返す。
pub fn apply_fast_slow_display_filter(
    snapshot: &mut RenderSnapshot,
    threshold_ms: u32,
    scope: crate::config::profile_config::FastSlowDisplayScope,
) {
    filter_judgements(snapshot, threshold_ms, scope, None);
}

pub(crate) fn apply_player_fast_slow_display_filter(
    snapshot: &mut RenderSnapshot,
    profile: &crate::config::profile_config::ProfileConfig,
    second: &crate::local_battle::Player2Options,
) {
    let other = snapshot.opponent.as_ref().and_then(|o| o.local.as_ref()).and_then(|_| {
        let mode =
            snapshot.skin_attempt.keys.modes().map_or(profile.active_play_mode, |m| m.input());
        second.mode(mode).judge
    });
    filter_judgements(
        snapshot,
        profile.judge.fast_slow_display_threshold_ms,
        profile.judge.fast_slow_display_scope,
        other,
    );
}

fn filter_judgements(
    snapshot: &mut RenderSnapshot,
    threshold_ms: u32,
    scope: crate::config::profile_config::FastSlowDisplayScope,
    second: Option<crate::config::profile_config::ModeJudgeConfig>,
) {
    use crate::config::profile_config::FastSlowDisplayScope;
    snapshot.fast_slow_threshold_enabled = scope == FastSlowDisplayScope::ThresholdMs;
    if let Some(local) = snapshot.opponent.as_mut().and_then(|o| o.local.as_deref_mut()) {
        local.fast_slow_threshold_enabled = second.map_or(scope, |j| j.fast_slow_display_scope)
            == FastSlowDisplayScope::ThresholdMs;
    }
    for judgement in &mut snapshot.recent_judgements {
        if snapshot.battle_ghost_lanes[judgement.lane.index()] {
            continue;
        }
        let (threshold_ms, scope) = second
            .filter(|_| bmz_core::lane::KeyMode::K14.is_second_player(judgement.lane))
            .map_or((threshold_ms, scope), |j| {
                (j.fast_slow_display_threshold_ms, j.fast_slow_display_scope)
            });
        let suppress = match scope {
            FastSlowDisplayScope::Auto => judgement.judge == Judge::PGreat,
            FastSlowDisplayScope::ThresholdMs => {
                judgement.judge == Judge::PGreat
                    && threshold_ms > 0
                    && judgement.delta_us.unsigned_abs() / 1_000 < threshold_ms as u64
            }
        };
        if suppress {
            judgement.side = None;
            // ThresholdMs は bmz 独自拡張なので ±ms 数値表示 (ref 525) も隠す。
            // Auto は beatoraja 準拠のため 525 は隠さない (beatoraja は常に供給する)。
            judgement.timing_ms_suppressed = scope == FastSlowDisplayScope::ThresholdMs;
        }
        if judgement.judge == Judge::PGreat && judgement.display_timing_sign().is_none() {
            let base = judgement
                .text
                .strip_suffix(" FAST")
                .or_else(|| judgement.text.strip_suffix(" SLOW"))
                .unwrap_or(&judgement.text);
            judgement.text = base.to_string();
        }
    }
}

/// `render_now` の時点で有効な BPM を返す。
#[cfg(test)]
pub(super) fn current_bpm(chart: &bmz_chart::model::PlayableChart, render_now: TimeUs) -> f64 {
    let mut bpm = chart.metadata.initial_bpm;
    for event in &chart.timing_events {
        if event.time > render_now {
            break;
        }
        if let TimingEventKind::BpmChange { bpm: b } = event.kind {
            bpm = b;
        }
    }
    bpm
}

pub(super) fn chart_min_bpm(chart: &bmz_chart::model::PlayableChart) -> f64 {
    chart
        .timing_events
        .iter()
        .filter_map(
            |e| if let TimingEventKind::BpmChange { bpm } = e.kind { Some(bpm) } else { None },
        )
        .fold(chart.metadata.initial_bpm, f64::min)
}

pub(super) fn chart_max_bpm(chart: &bmz_chart::model::PlayableChart) -> f64 {
    chart
        .timing_events
        .iter()
        .filter_map(
            |e| if let TimingEventKind::BpmChange { bpm } = e.kind { Some(bpm) } else { None },
        )
        .fold(chart.metadata.initial_bpm, f64::max)
}

pub(super) fn judge_text(judge: Judge) -> &'static str {
    match judge {
        Judge::PGreat => "PGREAT",
        Judge::Great => "GREAT",
        Judge::Good => "GOOD",
        Judge::Bad => "BAD",
        Judge::Poor => "POOR",
        Judge::EmptyPoor => "EMPTY POOR",
    }
}

pub(super) fn side_suffix(side: TimingSide) -> &'static str {
    match side {
        TimingSide::Fast => " FAST",
        TimingSide::Slow => " SLOW",
    }
}
