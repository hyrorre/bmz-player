use super::*;

/// LR2 number refs (`LR2_NUMBER_BASE + id`) whose meaning differs from beatoraja.
/// Definitions follow LR2's number definitions for the 1P side.
pub(in crate::skin) fn lr2_number(id: i32, state: &SkinDrawState) -> Option<i64> {
    let counts = state.judge_counts;
    let ex = i64::from(state.ex_score);
    match id {
        102 | 103 | 115 | 116 | 122 | 123 | 135 | 136 | 155..=158 | 183 | 184
            if !select_score_metadata_available(state) =>
        {
            None
        }
        102 | 103 | 115 | 116 | 155 | 156
            if state.select_screen && state.select_ex_score.is_none() =>
        {
            None
        }
        151 if state.local_player().is_some() => skin_state_number(151, state),
        122 | 123 | 135 | 136 | 157 | 158 if let Some((target, notes)) = state.battle_target() => {
            if notes == 0 {
                return None;
            }
            let rate = lr2_rate_hundredths(i64::from(target), notes);
            Some(if matches!(id, 122 | 135 | 157) { rate / 100 } else { rate % 100 })
        }
        102 | 103 => {
            let rate = match current_score_rate_notes(state) {
                Some(0) => 10_000,
                Some(notes) => lr2_rate_hundredths(ex, notes),
                None => 0,
            };
            Some(if id == 102 { rate / 100 } else { rate % 100 })
        }
        154 => Some(lr2_next_rank_diff(ex, i64::from(state.total_notes) * 2)),
        163 if state.result_failed.is_some() => Some(result_or_select_length_ms(state) / 60_000),
        164 if state.result_failed.is_some() => {
            Some(result_or_select_length_ms(state) / 1_000 % 60)
        }
        // The pre-update best max combo / miss count and the diffs from them. LR2 starts a
        // song without a best at 0 instead of hiding them like beatoraja.
        173 if state.result_failed.is_some() => {
            Some(i64::from(state.previous_best_max_combo.unwrap_or(0)))
        }
        175 if state.result_failed.is_some() => {
            Some(i64::from(state.max_combo) - i64::from(state.previous_best_max_combo.unwrap_or(0)))
        }
        176 if state.result_failed.is_some() => {
            Some(i64::from(result_mybest_bp(state).unwrap_or(0)))
        }
        178 if state.result_failed.is_some() => {
            Some(i64::from(current_bp(state)) - i64::from(result_mybest_bp(state).unwrap_or(0)))
        }
        // LR2 shows the judge timing here even while the sort is changed.
        12 => Some(i64::from(state.judge_timing_offset_ms)),
        // Levels of the song's difficulties in its folder. Without the folder data
        // only the selected chart's own difficulty slot shows a level.
        45..=49 => {
            if !select_chart_metadata_available(state) {
                return None;
            }
            if let Some(slots) = state.select_same_folder {
                return slots[(id - 45) as usize].level;
            }
            if state.difficulty != i64::from(id - 44) {
                return None;
            }
            Some(if state.play_level != 0 { state.play_level } else { state.select_play_level })
        }
        // LR2 pitch amount is BMZ's FREQ in semitones.
        66 => Some(i64::from(state.freq_semitones)),
        50..=56 | 60..=65 if state.select_screen => mixer::number(&state.mixer, id),
        // My best uses the selected row's stored counts. A planned 7→6/8
        // or 7→9 with nine-key rules cannot replace this saved score.
        70 | 73 if !select_score_metadata_available(state) => None,
        70 => Some(lr2_point_score(
            counts.pgreat,
            counts.great,
            counts.good,
            state.select_total_notes,
            selected_chart_rule_key_mode(state),
        )),
        73 => {
            let max = i64::from(state.select_total_notes) * 2;
            (max > 0).then(|| i64::from(state.select_ex_score.unwrap_or(0)) * 100 / max)
        }
        // Selected course's stage levels.
        250..=259 => state.select_course_levels[(id - 250) as usize].map(i64::from),
        // IR players / rates per LR2 clear class: FAILED, EASY, CLEAR, HARD, FULLCOMBO.
        210..=219 => lr2_ir_clear_class(&state.ir_ranking, id),
        // Selected song's IR rank / players / clear rate.
        92..=94 if !select_score_metadata_available(state) => None,
        92 => state.ir_ranking.rank,
        93 => state.ir_ranking.total_player,
        94 => lr2_ir_clear_rate(&state.ir_ranking),
        // Selected song's best EX score minus the rival's.
        95 => {
            if !select_score_metadata_available(state) {
                return None;
            }
            Some(i64::from(state.select_ex_score?) - state.rival_ex_score?)
        }
        100 => Some(lr2_play_point_score(
            state,
            counts.pgreat,
            counts.great,
            counts.good,
            state.total_notes,
        )),
        107 => Some(lr2_gauge(state.gauge)),
        // EX difference to the 2P player; in single play LR2's 2P is the target ghost.
        108 => lr2_2p_ex(state).map(|other| ex - other),
        // Best / target ghost EX at the current progress, and their rates.
        150 => projected_best_score_at_progress(state).map(i64::from),
        151 => lr2_target_ghost_ex(state),
        155..=158 if state.play_screen => {
            let ghost = if id <= 156 {
                projected_best_score_at_progress(state).map(i64::from)
            } else {
                lr2_target_ghost_ex(state)
            }?;
            if state.total_notes == 0 {
                return None;
            }
            let rate = lr2_rate_hundredths(ghost, state.total_notes);
            Some(if id % 2 == 1 { rate / 100 } else { rate % 100 })
        }
        115 | 116 | 122 | 123 | 135 | 136 | 155..=158 | 183 | 184 => {
            let score = match id {
                115 | 116 | 155 | 156 => state.ex_score,
                183 | 184 => result_mybest_ex_score_display(state)?,
                _ => state.target_ex_score?,
            };
            let rate = lr2_rate_hundredths(i64::from(score), state.total_notes);
            Some(if matches!(id, 115 | 122 | 135 | 155 | 157 | 183) {
                rate / 100
            } else {
                rate % 100
            })
        }
        // Rival's max EX / rate / notes on the selected chart.
        272..=274 => {
            let rival = state.rival_ex_score?;
            let notes = i64::from(state.select_total_notes);
            match id {
                272 => Some(notes * 2),
                273 => (notes > 0).then(|| rival * 100 / (notes * 2)),
                _ => Some(notes),
            }
        }
        109 => Some(lr2_next_rank_diff(ex, i64::from(state.total_notes) * 2)),
        // LR2 counts empty POOR into POOR.
        114 => Some(i64::from(poor_plus_miss(counts))),
        _ => None,
    }
}

fn selected_chart_rule_key_mode(state: &SkinDrawState) -> RuleKeyMode {
    state.select_chart_key_mode.map_or_else(
        || state.rule_key_mode(),
        |mode| bmz_core::key_mode::PlayKeyModes::native(mode).rule(),
    )
}

/// LR2's level bar limit per key mode (`levelbarflash_5/7/9` defaults): levels above
/// it flash, and the bar graphs reach full length at it.
pub(in crate::skin) fn lr2_level_bar_limit(state: &SkinDrawState) -> i64 {
    match selected_chart_rule_key_mode(state) {
        RuleKeyMode::K5 | RuleKeyMode::K10 => 9,
        RuleKeyMode::K9 => 42,
        _ => 12,
    }
}

/// Level of a same-folder difficulty slot, or -1 when the folder lacks it (LR2's value).
pub(in crate::skin) fn lr2_same_folder_level(state: &SkinDrawState, slot: usize) -> Option<i64> {
    if !state.select_screen || !select_chart_metadata_available(state) {
        return None;
    }
    let slot = state.select_same_folder?[slot];
    Some(if slot.charts == 0 { -1 } else { slot.level.unwrap_or(0) })
}

/// Target ghost EX at the current progress.
fn lr2_target_ghost_ex(state: &SkinDrawState) -> Option<i64> {
    if state.result_failed.is_some() {
        return state.target_ex_score.map(i64::from);
    }
    state.target_ex_score.map(|target| i64::from(projected_score_at_progress(target, state)))
}

/// EX of LR2's 2P player: the battle opponent, or the target ghost in single play.
pub(in crate::skin) fn lr2_2p_ex(state: &SkinDrawState) -> Option<i64> {
    match state.lr2_opponent.as_ref() {
        Some(opponent) => Some(i64::from(opponent.ex_score)),
        None => lr2_target_ghost_ex(state),
    }
}

/// The Result's other side. In single play it is an empty 2P player that only knows the
/// chart's notes, as on LR2's Course Result (BMZ shows the same on the song Result).
/// AUTO BATTLE / G-BATTLE keep the target ghost's EX, but not invented judge counts.
pub(in crate::skin) fn lr2_result_other_number(id: i32, state: &SkinDrawState) -> Option<i64> {
    if state.lr2_opponent.is_some() {
        return Some(lr2_opponent_number(SKIN_REF_BMZ_LR2_2P_BASE + id - 100, state));
    }
    if !matches!(state.skin_attempt.session_mode_index, Some(3 | 4)) {
        let empty = crate::snapshot::OpponentRenderSnapshot {
            total_notes: state.total_notes,
            ..Default::default()
        };
        return Some(lr2_player_number(&empty, id + 20, state));
    }
    let ex = lr2_target_ghost_ex(state)?;
    let max = i64::from(state.total_notes) * 2;
    match id {
        101 => Some(ex),
        102 | 115 if max > 0 => Some(ex * 100 / max),
        103 | 116 if max > 0 => Some(ex * 10_000 / max % 100),
        105 => state.target_max_combo.map(i64::from),
        106 => Some(i64::from(state.total_notes)),
        108 => Some(ex - i64::from(state.ex_score)),
        109 => Some(lr2_next_rank_diff(ex, max)),
        _ => None,
    }
}

/// 1P numbers 100..116 that use the LR2 definition on result screens too.
pub(in crate::skin) fn lr2_player_number_diverges(id: i32) -> bool {
    matches!(id, 100 | 102 | 103 | 107 | 108 | 109 | 114 | 115 | 116)
}

/// LR2 truncates the EX rate once, before splitting it into integer and fractional digits.
fn lr2_rate_hundredths(ex: i64, notes: u32) -> i64 {
    (ex * 10_000).checked_div(i64::from(notes) * 2).unwrap_or(0)
}

/// The normal SCORE of the play: OpenLR2's formula under the LR2 rule, and the LR2 skin's own
/// rounding of the best score under the others. Both show 5 and 10 keys halved.
fn lr2_play_point_score(
    state: &SkinDrawState,
    pgreat: u32,
    great: u32,
    good: u32,
    total_notes: u32,
) -> i64 {
    if state.displayed_rule_mode_index() == crate::snapshot::LR2_RULE_MODE_INDEX {
        return i64::from(lr2_rule_point_score(state, pgreat, great, good, total_notes));
    }
    lr2_point_score(pgreat, great, good, total_notes, state.rule_key_mode())
}

/// LR2's score: (PG*4 + GR*2 + GD) * 50000 / notes, halved in 10-point steps
/// outside 7/14 keys.
fn lr2_point_score(
    pgreat: u32,
    great: u32,
    good: u32,
    total_notes: u32,
    key_mode: RuleKeyMode,
) -> i64 {
    if total_notes == 0 {
        return 0;
    }
    let points = (i64::from(pgreat) * 4 + i64::from(great) * 2 + i64::from(good)) * 50_000
        / i64::from(total_notes);
    if matches!(key_mode, RuleKeyMode::K7 | RuleKeyMode::K14) { points } else { points / 20 * 10 }
}

/// LR2 shows the gauge in steps of 2%.
fn lr2_gauge(gauge: f32) -> i64 {
    (gauge as i64 / 2) * 2
}

/// Points to the next rank boundary as a non-positive number; 0 at MAX.
fn lr2_next_rank_diff(ex: i64, max: i64) -> i64 {
    if max == 0 || ex == max {
        return 0;
    }
    let rank = (ex * 9 / max).clamp(1, 8);
    ex - max * (rank + 1) / 9
}

/// LR2's IR clear rate: players with EASY or better among all players.
fn lr2_ir_clear_rate(ranking: &crate::scene::ResultIrSnapshot) -> Option<i64> {
    let Some(counts) = ranking.clear_counts else {
        return ranking.clear_rate;
    };
    let total = counts.iter().map(|&count| i64::from(count)).sum::<i64>();
    let cleared = counts[2..].iter().map(|&count| i64::from(count)).sum::<i64>();
    (total > 0).then(|| cleared * 100 / total)
}

/// LR2 folds clears into five classes; beatoraja's assist clears count as EASY,
/// EX-HARD as HARD and PERFECT / MAX as FULLCOMBO.
fn lr2_ir_clear_class(ranking: &crate::scene::ResultIrSnapshot, id: i32) -> Option<i64> {
    if ranking.state != crate::scene::ResultIrState::Loaded {
        return None;
    }
    let counts = ranking.clear_counts?;
    let classes: [&[usize]; 5] = [&[1], &[2, 3, 4], &[5], &[6, 7], &[8, 9, 10]];
    let players = classes[((id - 210) / 2) as usize]
        .iter()
        .map(|&index| i64::from(counts[index]))
        .sum::<i64>();
    if id % 2 == 0 {
        return Some(players);
    }
    let total = counts.iter().map(|&count| i64::from(count)).sum::<i64>();
    (total > 0).then(|| players * 100 / total)
}

pub(in crate::skin) fn lr2_opponent_number(ref_id: i32, state: &SkinDrawState) -> i64 {
    // In single play LR2's 2P is the target ghost; BMZ projects only its EX score.
    let ghost =
        state.lr2_opponent.is_none().then(|| lr2_target_ghost_ex(state)).flatten().map(|ex| {
            crate::snapshot::OpponentRenderSnapshot {
                ex_score: ex as u32,
                total_notes: state.total_notes,
                past_notes: state.past_notes,
                ..Default::default()
            }
        });
    let empty = crate::snapshot::OpponentRenderSnapshot::default();
    let opponent = state.lr2_opponent.as_ref().or(ghost.as_ref()).unwrap_or(&empty);
    lr2_player_number(opponent, ref_id - SKIN_REF_BMZ_LR2_2P_BASE + 120, state)
}

/// LR2's 2P number 120..136 for `opponent`.
fn lr2_player_number(
    opponent: &crate::snapshot::OpponentRenderSnapshot,
    number: i32,
    state: &SkinDrawState,
) -> i64 {
    let ex = i64::from(opponent.ex_score);
    let total = i64::from(opponent.total_notes) * 2;
    let counts = opponent.judge_counts;
    match number {
        120 => lr2_play_point_score(
            state,
            counts.pgreat,
            counts.great,
            counts.good,
            opponent.total_notes,
        ),
        121 => ex,
        122 => lr2_rate_hundredths(ex, opponent.past_notes) / 100,
        123 => lr2_rate_hundredths(ex, opponent.past_notes) % 100,
        124 => i64::from(opponent.combo),
        125 => i64::from(opponent.max_combo),
        126 => i64::from(opponent.total_notes),
        127 => lr2_gauge(opponent.gauge),
        128 => ex - i64::from(state.ex_score),
        129 => lr2_next_rank_diff(ex, total),
        130 => i64::from(counts.pgreat),
        131 => i64::from(counts.great),
        132 => i64::from(counts.good),
        133 => i64::from(counts.bad),
        134 => i64::from(counts.poor) + i64::from(counts.empty_poor),
        135 => lr2_rate_hundredths(ex, opponent.total_notes) / 100,
        136 => lr2_rate_hundredths(ex, opponent.total_notes) % 100,
        _ => 0,
    }
}
