use super::*;

pub(in crate::skin) fn skin_builtin_value_f32(expr: &str, state: &SkinDrawState) -> Option<f32> {
    if let Some(slot) = expr.trim().strip_prefix("bmz:ir_score_rate:") {
        let slot = slot.parse::<i32>().ok()?;
        if !(1..=10).contains(&slot) {
            return None;
        }
        let (score, max_score) = ir_ranking_score_and_max(state, slot)?;
        return Some(if max_score == 0 { 0.0 } else { score as f32 / max_score as f32 });
    }
    if expr.trim() == "bmz:keylogger_nps" {
        return Some(state.keylogger_nps as f32);
    }
    if let Some(value) = keylogger_graph_value(expr.trim(), state) {
        return Some(value);
    }
    match expr.trim() {
        SKIN_EXPR_ADJUSTED_COVER => state.adjusted_cover_progress,
        SKIN_EXPR_ADJUSTED_RATE => state.adjusted_rate,
        SKIN_EXPR_ADJUSTED_RATE_ADOT => state.adjusted_rate_adot.map(|value| value as f32),
        SKIN_EXPR_FS_THRESHOLD => Some(state.fs_threshold_ms as f32),
        SKIN_EXPR_DEFAULT_CHART_TOTAL_COUNT => Some(default_chart_total_count_value(state)),
        SKIN_EXPR_DEFAULT_CHART_GAUGE => Some(default_chart_gauge_graph_value(state)),
        SKIN_EXPR_COURSE_CLEAR_RATE => Some(course_clear_rate_value(state)),
        SKIN_EXPR_GAUGE_PERCENT_INTEGER => {
            Some((clamped_gauge_value(state) * 100.0 / state.gauge_max.max(1.0)).floor())
        }
        SKIN_EXPR_GAUGE_PERCENT_FRACTION => {
            Some((clamped_gauge_value(state) * 10_000.0 / state.gauge_max.max(1.0)).floor() % 100.0)
        }
        SKIN_EXPR_GAUGE_AMOUNT_INTEGER => Some(clamped_gauge_value(state).floor()),
        SKIN_EXPR_GAUGE_AMOUNT_FRACTION => {
            Some((clamped_gauge_value(state) * 100.0).floor() % 100.0)
        }
        _ => None,
    }
}

pub(in crate::skin) fn keylogger_graph_value(expr: &str, state: &SkinDrawState) -> Option<f32> {
    let rest = expr.strip_prefix("bmz:keylogger_graph:")?;
    let mut parts = rest.split(':');
    let graph_kind = parts.next()?;
    let lane = parts.next()?.parse::<usize>().ok()?.checked_sub(1)?;
    let layer = parts.next()?;
    if parts.next().is_some() || lane >= LANE_COUNT {
        return None;
    }
    match graph_kind {
        "judge" => {
            let start = match layer {
                "cool" => 0,
                "great" => 1,
                "good" => 2,
                "bad" => 3,
                _ => return None,
            };
            let denominator_start = usize::from(state.keylogger_exclude_cool);
            let max = state
                .keylogger
                .events
                .judge_counts
                .iter()
                .map(|counts| counts[denominator_start..].iter().sum::<u32>())
                .max()
                .unwrap_or(0);
            let count = state.keylogger.events.judge_counts[lane][start..].iter().sum::<u32>();
            Some(if max == 0 { 0.0 } else { count as f32 / max as f32 })
        }
        "fastslow" => {
            let start = match layer {
                "cool" => 0,
                "fast" => 1,
                "slow" => 2,
                _ => return None,
            };
            let denominator_start = usize::from(state.keylogger_exclude_cool);
            let max = state
                .keylogger
                .events
                .fast_slow_counts
                .iter()
                .map(|counts| counts[denominator_start..].iter().sum::<u32>())
                .max()
                .unwrap_or(0);
            let count = state.keylogger.events.fast_slow_counts[lane][start..].iter().sum::<u32>();
            Some(if max == 0 { 0.0 } else { count as f32 / max as f32 })
        }
        _ => None,
    }
}

pub(in crate::skin) fn skin_builtin_value_i64(expr: &str, state: &SkinDrawState) -> Option<i64> {
    if let Some(slot) = expr.trim().strip_prefix("bmz:ir_score_rate_integer:") {
        let slot = slot.parse::<i32>().ok()?;
        return ir_ranking_score_rate_parts(state, slot).map(|parts| parts.0);
    }
    if let Some(slot) = expr.trim().strip_prefix("bmz:ir_score_rate_fraction:") {
        let slot = slot.parse::<i32>().ok()?;
        return ir_ranking_score_rate_parts(state, slot).map(|parts| parts.1);
    }
    if let Some(slot) = expr.trim().strip_prefix("bmz:ir_score_diff:") {
        let slot = slot.parse::<i32>().ok()?;
        if !(1..=10).contains(&slot) {
            return None;
        }
        let local_best = skin_state_number(170, state)?.max(skin_state_number(171, state)?);
        let ranking_score = ir_ranking_entry(&state.ir_ranking, slot - 1)?.ex_score?;
        return local_best.checked_sub(ranking_score);
    }
    if expr.trim() == "bmz:nearest_rank_diff_abs" {
        return nearest_grade_diff(state).map(|diff| diff.value.abs());
    }
    if expr.trim() == "bmz:wmii_next_rank_diff" {
        return wmii_next_rank_diff(state);
    }
    if expr.trim() == "bmz:wmii_next_rank_diff_no_max_minus" {
        return wmii_next_rank_diff_with_max_minus(state, false);
    }
    if expr.trim() == SKIN_EXPR_SELECT_TOTAL_NOTES_RATIO_INTEGER {
        return select_total_notes_ratio_parts(state).map(|parts| parts.0);
    }
    if expr.trim() == SKIN_EXPR_SELECT_TOTAL_NOTES_RATIO_FRACTION {
        return select_total_notes_ratio_parts(state).map(|parts| parts.1);
    }
    let number = skin_builtin_value_f32(expr, state)?;
    Some(match expr.trim() {
        SKIN_EXPR_DEFAULT_CHART_TOTAL_COUNT | SKIN_EXPR_DEFAULT_CHART_GAUGE => {
            number.round() as i64
        }
        _ => integer_property_value(number),
    })
}

pub(in crate::skin) fn select_total_notes_ratio_parts(state: &SkinDrawState) -> Option<(i64, i64)> {
    let total = skin_state_number(368, state)?.max(0);
    let notes = skin_state_number(74, state)?;
    if notes <= 0 {
        return Some((0, 0));
    }
    let scaled = i128::from(total).checked_mul(1_000)?.checked_div(i128::from(notes))?;
    Some((i64::try_from(scaled / 1_000).ok()?, i64::try_from(scaled % 1_000).ok()?))
}

pub(in crate::skin) fn skin_value_number(
    value: &SkinValueDef,
    state: &SkinDrawState,
) -> Option<i64> {
    if let Some(property) = &value.value {
        return integer_property_with_window(property, state, value.window_length);
    }
    if value.id == "Number_Todayplayednotes" {
        return Some(player_stat_u64(daily_completed_notes(&state.player_stats.daily)));
    }
    if !value.expr.trim().is_empty() {
        return skin_state_number_expr(&value.expr, state);
    }
    if !value.value_expr.trim().is_empty() {
        if let Some(number) = evaluate_lua_number_expr(&value.value_expr, state) {
            return Some(number as i64);
        }
        if let Some(number) = skin_builtin_value_i64(&value.value_expr, state) {
            return Some(number);
        }
        return skin_state_float_expr(&value.value_expr, state).map(integer_property_value);
    }
    // LR2 Play and Result remap these refs to their own 1P/2P meanings.
    // Unmapped LR2 refs stay hidden in other scenes.
    if value.lr2_number && matches!(value.ref_id, 108 | 128) {
        return None;
    }
    skin_number_with_window(value.ref_id, state, value.window_length)
}

pub(in crate::skin) fn skin_integer_property(
    property: &SkinPropertyValue,
    state: &SkinDrawState,
) -> Option<i64> {
    integer_property_with_window(property, state, None)
}

fn integer_property_with_window(
    property: &SkinPropertyValue,
    state: &SkinDrawState,
    window: Option<i32>,
) -> Option<i64> {
    if let Some(id) = property.resolve_id(PropertyFamily::Integer) {
        return skin_number_with_window(id, state, window);
    }
    let expression = property.expression()?;
    evaluate_lua_number_expr(expression, state)
        .map(|number| number as i64)
        .or_else(|| skin_builtin_value_i64(expression, state))
        .or_else(|| skin_state_float_expr(expression, state).map(integer_property_value))
}

pub(in crate::skin) fn skin_rate_property(
    property: &SkinPropertyValue,
    state: &SkinDrawState,
) -> Option<f32> {
    if let Some(id) = property.resolve_id(PropertyFamily::Rate) {
        return skin_state_float_number(id, state);
    }
    let expression = property.expression()?;
    evaluate_lua_number_expr(expression, state)
        .map(|number| number as f32)
        .or_else(|| skin_builtin_value_f32(expression, state))
        .or_else(|| skin_state_float_expr(expression, state))
}

pub(in crate::skin) fn lua_value_callback_id(expr: &str) -> Option<usize> {
    expr.trim().strip_prefix(LUA_VALUE_CALLBACK_PREFIX).and_then(|id| id.parse::<usize>().ok())
}

pub(in crate::skin) fn evaluate_lua_number_expr(expr: &str, state: &SkinDrawState) -> Option<f64> {
    let callback_id = lua_value_callback_id(expr)?;
    let runtime = state.lua_runtime.as_ref()?;
    runtime.runtime.evaluate_number(
        callback_id,
        state,
        &runtime.enabled_options,
        &runtime.text_values,
    )
}

pub(in crate::skin) fn evaluate_lua_text_expr(expr: &str, state: &SkinDrawState) -> Option<String> {
    let callback_id = lua_value_callback_id(expr)?;
    let runtime = state.lua_runtime.as_ref()?;
    runtime.runtime.evaluate_text(
        callback_id,
        state,
        &runtime.enabled_options,
        &runtime.text_values,
    )
}

pub(in crate::skin) fn integer_property_value(value: f32) -> i64 {
    value as i64
}

/// Numeric images and numberRef text can share a definition across lanes.
pub(in crate::skin) fn battle_number_ref(
    id: i32,
    destination: &SkinDestinationDef,
    frame: &ResolvedSkinFrame,
    state: &SkinDrawState,
) -> i32 {
    if id != 271
        && let Some(shared) = crate::snapshot::LocalBattleSnapshot::score_ref(id)
        && shared != id
        && destination_is_player2(destination, frame, state)
    {
        return shared + 1;
    }
    if matches!(id, 423..=425) && destination.bmz_battle_side == 2 && state.auto_battle_play() {
        return id + 3000;
    }
    if (matches!(id, 14 | 310..=314 | 316 | 1312..=1327)
        || (state.play_screen && matches!(id, 423..=425)))
        && destination_is_player2(destination, frame, state)
    {
        if id == 14 { 15 } else { id + 3000 }
    } else {
        id
    }
}

/// Remap plain refs only. A skin callback always owns its value.
pub(in crate::skin) fn skin_value_number_at_frame(
    value: &SkinValueDef,
    destination: &SkinDestinationDef,
    frame: &ResolvedSkinFrame,
    state: &SkinDrawState,
) -> Option<i64> {
    if !value.lr2_number
        && value.value.is_none()
        && value.expr.trim().is_empty()
        && value.value_expr.trim().is_empty()
    {
        let id = battle_number_ref(value.ref_id, destination, frame, state);
        if id != value.ref_id {
            return skin_state_number(id, state);
        }
    }
    skin_value_number_for_destination(value, state)
}

pub(in crate::skin) fn skin_value_number_for_destination(
    value: &SkinValueDef,
    state: &SkinDrawState,
) -> Option<i64> {
    if let Some(level) = state.select_songlist_level_override {
        return Some(level);
    }
    if value.value.is_none()
        && value.ref_id == 0
        && value.expr.trim().is_empty()
        && value.value_expr.trim().is_empty()
    {
        return Some(if state.play_level != 0 {
            state.play_level
        } else {
            state.select_play_level
        });
    }
    skin_value_number(value, state)
}

/// SkinNumber.prepare evaluates its IntegerProperty before draw/timer checks.
/// The outer None leaves ordinary refs/expressions on their existing path;
/// Some(None) is a failed/hidden Lua number and must not be evaluated again.
pub(in crate::skin) fn prepare_lua_number_for_destination(
    value: Option<&SkinValueDef>,
    state: &SkinDrawState,
) -> Option<Option<i64>> {
    let value = value?;
    if !value.expr.trim().is_empty() || lua_value_callback_id(&value.value_expr).is_none() {
        return None;
    }
    Some(
        skin_value_number_for_destination(value, state)
            .filter(|number| *number != i64::from(i32::MIN) && *number != i64::from(i32::MAX)),
    )
}

pub(in crate::skin) fn skin_state_number_expr(expr: &str, state: &SkinDrawState) -> Option<i64> {
    let normalized = expr.replace('+', " + ").replace('-', " - ");
    let mut sign = 1_i64;
    let mut total = 0_i64;
    let mut expecting_value = true;
    for token in normalized.split_whitespace() {
        match token {
            "+" if expecting_value => sign = 1,
            "-" if expecting_value => sign = -1,
            "+" if !expecting_value => {
                sign = 1;
                expecting_value = true;
            }
            "-" if !expecting_value => {
                sign = -1;
                expecting_value = true;
            }
            value => {
                if !expecting_value {
                    return None;
                }
                let term = skin_state_number_expr_term(value, state)?;
                total += sign * term;
                sign = 1;
                expecting_value = false;
            }
        }
    }
    if expecting_value {
        return None;
    }
    Some(total)
}
