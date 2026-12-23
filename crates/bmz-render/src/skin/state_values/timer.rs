use super::*;

pub(super) fn skin_timer_elapsed_ms(timer: Option<i32>, state: &SkinDrawState) -> Option<i32> {
    if let Some(start) = timer.and_then(|id| state.lua_custom_timer_us.get(&id)) {
        return start.map(|start| {
            (i64::from(state.elapsed_ms).saturating_mul(1_000).saturating_sub(start) / 1_000)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        });
    }
    let changed =
        state.result_panel_changed_at_ms.map(|start| state.elapsed_ms.saturating_sub(start));
    match timer {
        Some(SKIN_TIMER_RESULT_PANEL_GRAPH_ON) => {
            (state.result_panel == Some(2)).then_some(changed.unwrap_or(state.elapsed_ms))
        }
        Some(SKIN_TIMER_RESULT_PANEL_RANKING_ON) => {
            (state.result_panel == Some(1)).then_some(changed.unwrap_or(state.elapsed_ms))
        }
        Some(SKIN_TIMER_RESULT_PANEL_GRAPH_OFF) => {
            changed.filter(|_| state.result_panel == Some(1))
        }
        Some(SKIN_TIMER_RESULT_PANEL_RANKING_OFF) => {
            changed.filter(|_| state.result_panel == Some(2))
        }
        Some(SKIN_TIMER_RESULT_PANEL_CHANGE) => changed,
        None => Some(state.elapsed_ms),
        Some(0) => Some(state.elapsed_ms),
        Some(1) => state.start_input_ms,
        Some(2) => state.fadeout_ms,
        Some(3) => state.failed_ms,
        Some(id @ 240..=245) => {
            state.judge_lane_ms[BEATORAJA_SPLIT_JUDGE_SLOTS[(id - 240) as usize]]
        }
        Some(SKIN_TIMER_BMZ_INPUT_BASE..=SKIN_TIMER_BMZ_INPUT_LAST) => {
            state.logical_input_press_ms[(timer.unwrap() - SKIN_TIMER_BMZ_INPUT_BASE) as usize]
        }
        Some(SKIN_TIMER_BMZ_E1_E2_PRESS) => state.e1_e2_press_ms,
        Some(SKIN_TIMER_BMZ_E1_E2_RELEASE) => state.e1_e2_release_ms,
        Some(SKIN_TIMER_BMZ_JUDGE_LANE_BASE..=SKIN_TIMER_BMZ_JUDGE_LANE_LAST) => {
            state.judge_lane_ms[(timer.unwrap() - SKIN_TIMER_BMZ_JUDGE_LANE_BASE) as usize]
        }
        Some(SKIN_TIMER_BMZ_BPM_CHANGE_PREVIEW) => bpm_change_preview_elapsed_ms(state),
        Some(SKIN_TIMER_BMZ_BPM_CHANGED) => bpm_changed_elapsed_ms(state),
        Some(SKIN_TIMER_BMZ_EXIT_HOLD) => state.exit_hold.elapsed_ms,
        Some(SKIN_TIMER_BMZ_RESULT_SETTLED) => state.result_settled_ms,
        Some(SKIN_TIMER_BMZ_CHART_TEXT_EVENT) => state.chart_text_event_ms,
        Some(SKIN_TIMER_BMZ_CHART_MISS_TEXT) => state.chart_miss_text_ms,
        Some(150) => state.result_graph_begin_ms,
        Some(151) => state.result_graph_end_ms,
        Some(152) => state.result_update_score_ms,
        // TIMER_IR_CONNECT_BEGIN/SUCCESS/FAIL.
        Some(172) => state.ir_ranking.connect_begin_ms,
        Some(173) => state.ir_ranking.connect_success_ms,
        Some(174) => state.ir_ranking.connect_fail_ms,
        Some(40) => state.ready_timer_ms,
        Some(41) => state.play_timer_ms,
        Some(140) => state.rhythm_timer_ms,
        Some(42) => state.gauge_increase_ms,
        Some(43) => state.gauge_increase_2p_ms,
        Some(44) => state.gauge_max_ms,
        Some(45) => state.gauge_max_2p_ms,
        Some(11) => Some(state.select_bar_elapsed_ms),
        Some(21..=27) => (state.select_option_panel == (timer.unwrap() - 20) as u8)
            .then_some(state.select_option_panel_elapsed_ms),
        Some(31..=37) => state.select_option_panel_off_elapsed_ms[(timer.unwrap() - 31) as usize],
        Some(348..=352) => score_target_timer_elapsed_ms(timer.unwrap(), state),
        Some(46) => state.judge_ms[0],
        Some(47) => state.judge_ms[1],
        Some(247) => state.judge_ms[2],
        Some(446) => state.judge_ms[0],
        Some(447) => state.judge_ms[1],
        Some(448) => state.judge_ms[2],
        Some(48) => state.full_combo_ms,
        Some(49) => state.full_combo_2p_ms,
        Some(908) => state.music_end_ms,
        Some(143) => state.end_of_note_ms,
        Some(144) => state.end_of_note_2p_ms,
        Some(id)
            if (SKIN_DYNAMIC_TIMER_BASE
                ..SKIN_DYNAMIC_TIMER_BASE + SKIN_DYNAMIC_TIMER_COUNT as i32)
                .contains(&id) =>
        {
            let idx = (id - SKIN_DYNAMIC_TIMER_BASE) as usize;
            state.dynamic_timer_ms[idx]
        }
        Some(id) => {
            if let Some(kind) = SkinKeyProperty::for_timer(id)
                && let Some(lane) = kind.lane(id, state.layout_key_mode())
            {
                let i = lane.index();
                return match kind {
                    SkinKeyProperty::Bomb => state.bomb_ms[i],
                    SkinKeyProperty::Hold => state.hold_ms[i],
                    SkinKeyProperty::KeyOn => state.keyon_ms[i],
                    SkinKeyProperty::KeyOff => state.keyoff_ms[i],
                    SkinKeyProperty::HcnActive => state.hcn_active_ms[i],
                    SkinKeyProperty::HcnDamage => state.hcn_damage_ms[i],
                    SkinKeyProperty::Judge => None,
                };
            }
            state.fixed_delay_timer_ms.get(&id).copied()
        }
    }
}

/// renderer runtime を持たない単発の state 構築用フォールバック。
/// 実描画では [`DynamicTimerRuntime::start_input_elapsed_ms`] が最初の発火フレームを
/// 0 ms としてラッチする。ここでも開始条件の `now > skin.input` は合わせる。
pub fn skin_start_input_elapsed_ms(elapsed_ms: i32, input_ms: i32) -> Option<i32> {
    (elapsed_ms > input_ms).then_some(elapsed_ms.saturating_sub(input_ms))
}
