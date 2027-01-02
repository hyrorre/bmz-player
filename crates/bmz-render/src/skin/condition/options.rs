use super::*;

/// destination の全 option 条件を現在の描画状態に対して評価する。
pub fn test_skin_ops(ops: &[i32], enabled_options: &[i32], state: &SkinDrawState) -> bool {
    ops.iter().all(|op| test_skin_op(*op, enabled_options, state))
}

pub(in crate::skin) fn destination_ops_match(
    destination: &SkinDestinationDef,
    enabled_options: &[i32],
    state: &SkinDrawState,
) -> bool {
    if !destination_property_conditions_match(destination, enabled_options, state) {
        return false;
    }
    let test_op = |op| test_judge_detail_or_skin_op(destination, op, enabled_options, state);
    if destination.lr2_not.iter().any(|condition| lr2_condition_matches(condition, &test_op)) {
        return false;
    }
    if is_grade_diff_rank_destination(destination, state) {
        return destination
            .op
            .iter()
            .all(|&op| test_grade_diff_rank_op(destination, op, enabled_options, state));
    }
    destination.op.iter().copied().all(test_op)
}

fn lr2_condition_matches(
    condition: &bmz_skin_document::SkinLr2ConditionDef,
    test_op: &impl Fn(i32) -> bool,
) -> bool {
    condition.op.iter().copied().all(test_op)
        && condition.not.iter().all(|child| !lr2_condition_matches(child, test_op))
}

pub(in crate::skin) fn destination_property_conditions_match(
    destination: &SkinDestinationDef,
    enabled_options: &[i32],
    state: &SkinDrawState,
) -> bool {
    destination.op_expr.iter().all(|expression| {
        if let Some(property) = resolve_boolean_property_name(expression) {
            let enabled = if is_grade_diff_rank_destination(destination, state) {
                test_grade_diff_rank_op(destination, property.id, enabled_options, state)
            } else {
                test_judge_detail_or_skin_op(destination, property.id, enabled_options, state)
            };
            enabled ^ property.negated
        } else {
            eval_skin_draw_condition(expression, state)
        }
    })
}

fn test_judge_detail_or_skin_op(
    destination: &SkinDestinationDef,
    op: i32,
    enabled_options: &[i32],
    state: &SkinDrawState,
) -> bool {
    if state.fast_slow_threshold_enabled
        && destination.lr2_fast_slow
        && op.unsigned_abs() == 242
        && state.judge_index[0] == Some(0)
    {
        return state.judge_timing_sign[0].is_some() ^ (op < 0);
    }
    if let Some((region, sign)) = destination.judge_detail_direction(op)
        && state.judge_index[region] == Some(0)
        && state
            .local_player()
            .filter(|_| region == 1)
            .map_or(state.fast_slow_threshold_enabled, |p| p.fast_slow_threshold_enabled)
    {
        return (state.judge_timing_sign[region] == Some(sign)) ^ (op < 0);
    }
    test_skin_op(op, enabled_options, state)
}

fn test_grade_diff_rank_op(
    destination: &SkinDestinationDef,
    op: i32,
    enabled_options: &[i32],
    state: &SkinDrawState,
) -> bool {
    if op < 0 {
        return op.checked_neg().is_some_and(|positive| {
            !test_grade_diff_rank_op(destination, positive, enabled_options, state)
        });
    }
    match op {
        300..=307 => grade_diff_rank_destination_matches(destination, op, state),
        _ => test_skin_op(op, enabled_options, state),
    }
}

pub(in crate::skin) fn test_skin_op(
    op: i32,
    enabled_options: &[i32],
    state: &SkinDrawState,
) -> bool {
    if op < 0 {
        return op
            .checked_neg()
            .is_some_and(|positive| !test_skin_op(positive, enabled_options, state));
    }
    if let Some(value) = crate::scene::detail_options::option(op, state.detail_options.as_deref()) {
        return value;
    }
    match op {
        LR2_OPTION_BASE..=LR2_OPTION_LAST => super::lr2::lr2_option(op - LR2_OPTION_BASE, state),
        LR2_RESULT_RANK_BASE..=LR2_RESULT_RANK_LAST => {
            let rank = op - LR2_RESULT_RANK_BASE;
            (rank >= 10) == state.lr2_result_flip && result_rank_op_matches(300 + rank % 10, state)
        }
        34..=37 if state.select_owned_keys || state.play_screen => {
            op == 34 + i32::from(state.skin_attempt.ghost_display)
        }
        40 => !state.bga_enabled,
        SKIN_OPTION_BMZ_BEST_SCORE_OPTIONS_AVAILABLE => {
            state.skin_attempt.best_score_options.is_some()
        }
        SKIN_OPTION_BMZ_SELECT_BATTLE_ACTIVE => {
            state.select_screen && state.select_battle.is_some()
        }
        SKIN_OPTION_BMZ_SELECT_BATTLE_OPTIONS => {
            state.select_screen
                && state.select_battle.as_ref().is_some_and(|battle| battle.arrange.is_some())
        }
        SKIN_OPTION_BMZ_SELECT_BATTLE_PATTERN => {
            state.select_screen
                && state
                    .select_battle
                    .as_ref()
                    .is_some_and(|battle| !battle.lane_shuffle_pattern.is_empty())
        }
        SKIN_OPTION_BMZ_SELECT_BATTLE_LOADING => {
            state.select_screen && state.select_battle.as_ref().is_some_and(|battle| battle.loading)
        }
        41 => state.bga_enabled,
        1901 => skin_hispeed_mode_is_floating(state),
        SKIN_OPTION_BMZ_RESULT_IR_SCOPE_GLOBAL => {
            state.ir_ranking.scope == crate::scene::ResultIrScope::Global
        }
        SKIN_OPTION_BMZ_RESULT_IR_SCOPE_RIVAL => {
            state.ir_ranking.scope == crate::scene::ResultIrScope::Rival
        }
        SKIN_OPTION_BMZ_RESULT_IR_SCOPE_GLOBAL_SUPPORTED => state.ir_ranking.global_scope_supported,
        SKIN_OPTION_BMZ_RESULT_IR_SCOPE_RIVAL_SUPPORTED => state.ir_ranking.rival_scope_supported,
        // Deprecated grade-difference mode options use a fixed NEXT fallback.
        SKIN_OPTION_BMZ_GRADE_DIFF_NEAREST => false,
        SKIN_OPTION_BMZ_GRADE_DIFF_NEXT => true,
        SKIN_OPTION_BMZ_SCORE_GRADE_NEAREST_CURRENT => {
            score_grade_facts(state).is_some_and(ScoreGradeFacts::nearest_is_current)
        }
        SKIN_OPTION_BMZ_SCORE_GRADE_NEAREST_NEXT => {
            score_grade_facts(state).is_some_and(ScoreGradeFacts::nearest_is_next)
        }
        SKIN_OPTION_BMZ_SCORE_GRADE_NEAREST_EXACT => {
            score_grade_facts(state).is_some_and(|facts| facts.nearest_diff == 0)
        }
        SKIN_OPTION_BMZ_SCORE_GRADE_NEAREST_TIE => {
            score_grade_facts(state).is_some_and(|facts| facts.nearest_tie)
        }
        SKIN_OPTION_BMZ_SCORE_GRADE_AVAILABLE => score_grade_facts(state).is_some(),
        SKIN_OPTION_BMZ_LOCAL_BATTLE => state.local_player().is_some(),
        SKIN_OPTION_BMZ_PLAYER2_GUEST => state.local_player().is_some_and(|p| p.guest),
        SKIN_OPTION_BMZ_PLAYER2_CHANGING => state.local_player().is_some_and(|p| p.changing),
        SKIN_OPTION_BMZ_LOCAL_BATTLE_FAILED_1P => {
            state.local_player().is_some_and(|p| p.primary_failed)
        }
        SKIN_OPTION_BMZ_LOCAL_BATTLE_FAILED_2P => state.local_player().is_some_and(|p| p.failed),
        SKIN_OPTION_BMZ_LOCAL_BATTLE_ABORTED => state.local_player().is_some_and(|p| p.aborted),
        SKIN_OPTION_BMZ_LOCAL_BATTLE_AUTO_SCRATCH_1P => {
            state.local_player().is_some_and(|p| p.primary_auto_scratch)
        }
        SKIN_OPTION_BMZ_LOCAL_BATTLE_AUTO_SCRATCH_2P => {
            state.local_player().is_some_and(|p| p.auto_scratch)
        }
        SKIN_OPTION_BMZ_LOCAL_BATTLE_WIN..=SKIN_OPTION_BMZ_LOCAL_BATTLE_DRAW => {
            state.result_failed.is_some()
                && state.local_player().is_some()
                && test_skin_op(op - SKIN_OPTION_BMZ_LOCAL_BATTLE_WIN + 352, enabled_options, state)
        }
        SKIN_OPTION_BMZ_FIRST_PLAY => {
            if state.result_failed.is_some() {
                state.skin_attempt.display_rule_index.is_none()
                    && state.previous_best_ex_score.is_none()
            } else {
                state.play_screen && state.best_ex_score.is_none()
            }
        }
        SKIN_OPTION_BMZ_RULE_MODE_BASE..=SKIN_OPTION_BMZ_RULE_MODE_LAST => {
            state.displayed_rule_mode_index() == (op - SKIN_OPTION_BMZ_RULE_MODE_BASE) as usize
        }
        SKIN_OPTION_BMZ_LN_POLICY_SETTING_BASE..=SKIN_OPTION_BMZ_LN_POLICY_SETTING_LAST => state
            .ln_policy_setting_index
            .is_some_and(|index| index == (op - SKIN_OPTION_BMZ_LN_POLICY_SETTING_BASE) as usize),
        SKIN_OPTION_BMZ_LN_POLICY_SETTING_AUTO => {
            state.ln_policy_setting_index.is_some_and(|index| index < 3)
        }
        SKIN_OPTION_BMZ_LN_POLICY_SETTING_FORCE => {
            state.ln_policy_setting_index.is_some_and(|index| index >= 3)
        }
        SKIN_OPTION_BMZ_LN_SCORE_POLICY_BASE..=SKIN_OPTION_BMZ_LN_SCORE_POLICY_LAST => state
            .ln_score_policy_index
            .is_some_and(|index| index == (op - SKIN_OPTION_BMZ_LN_SCORE_POLICY_BASE) as usize),
        SKIN_OPTION_BMZ_LN_SCORE_POLICY_AUTO => {
            state.ln_score_policy_index.is_some_and(|index| index < 3)
        }
        SKIN_OPTION_BMZ_LN_SCORE_POLICY_FORCE => {
            state.ln_score_policy_index.is_some_and(|index| index >= 3)
        }
        SKIN_OPTION_BMZ_LN_SCORE_POLICY_AVAILABLE => state.ln_score_policy_index.is_some(),
        SKIN_OPTION_BMZ_SOURCE_KEY_MODE_BASE..=SKIN_OPTION_BMZ_SOURCE_KEY_MODE_LAST => {
            state.skin_attempt.keys.source_key_mode().is_some_and(|mode| {
                key_mode_option_matches(
                    SKIN_OPTION_BMZ_KEY_MODE_BASE + (op - SKIN_OPTION_BMZ_SOURCE_KEY_MODE_BASE),
                    mode.raw(),
                )
            })
        }
        SKIN_OPTION_BMZ_SOURCE_KEY_MODE_24K => {
            state.skin_attempt.keys.source_key_mode() == Some(SourceKeyMode::K24)
        }
        SKIN_OPTION_BMZ_SOURCE_KEY_MODE_48K => {
            state.skin_attempt.keys.source_key_mode() == Some(SourceKeyMode::K48)
        }
        SKIN_OPTION_BMZ_SEVEN_TO_SIX => state.skin_attempt.keys.seven_to_six(),
        SKIN_OPTION_BMZ_SEVEN_TO_EIGHT => state.skin_attempt.keys.seven_to_eight(),
        SKIN_OPTION_BMZ_SOURCE_LN_UNDEFINED => state
            .skin_attempt
            .source_ln_profile_bits
            .is_some_and(|bits| bits & SKIN_SOURCE_LN_UNDEFINED_BIT != 0),
        SKIN_OPTION_BMZ_SOURCE_LN_DEFINED_LN => state
            .skin_attempt
            .source_ln_profile_bits
            .is_some_and(|bits| bits & SKIN_SOURCE_LN_DEFINED_LN_BIT != 0),
        SKIN_OPTION_BMZ_SOURCE_LN_DEFINED_CN => state
            .skin_attempt
            .source_ln_profile_bits
            .is_some_and(|bits| bits & SKIN_SOURCE_LN_DEFINED_CN_BIT != 0),
        SKIN_OPTION_BMZ_SOURCE_LN_DEFINED_HCN => state
            .skin_attempt
            .source_ln_profile_bits
            .is_some_and(|bits| bits & SKIN_SOURCE_LN_DEFINED_HCN_BIT != 0),
        SKIN_OPTION_BMZ_SOURCE_LN_MIXED => {
            state.skin_attempt.source_ln_profile_bits.is_some_and(|bits| bits.count_ones() > 1)
        }
        SKIN_OPTION_BMZ_SOURCE_LN_PROFILE_AVAILABLE => {
            state.skin_attempt.source_ln_profile_bits.is_some()
        }
        SKIN_OPTION_BMZ_INPUT_BASE..=SKIN_OPTION_BMZ_INPUT_LAST => {
            state.logical_input_held[(op - SKIN_OPTION_BMZ_INPUT_BASE) as usize]
        }
        SKIN_OPTION_BMZ_E1_E2_HELD => state.logical_input_held[0] || state.logical_input_held[1],
        SKIN_OPTION_BMZ_BPM_CHANGE_PREVIEW_ACTIVE..=SKIN_OPTION_BMZ_BPM_CHANGE_AVAILABLE => {
            bpm_change_option(op, state)
        }
        SKIN_OPTION_BMZ_EXIT_HOLD_ACTIVE => state.exit_hold.elapsed_ms.is_some(),
        SKIN_OPTION_BMZ_SYSTEM_MESSAGE_VISIBLE => state.system_message_visible,
        SKIN_OPTION_BMZ_CHART_TEXT_VISIBLE => state.chart_text_visible,
        SKIN_OPTION_BMZ_DIFFICULTY_TABLES_VISIBLE => !state.difficulty_tables.joined().is_empty(),
        SKIN_OPTION_BMZ_CHART_MISS_TEXT_ACTIVE => state.chart_miss_text_ms.is_some(),
        SKIN_OPTION_BMZ_JUDGE_LANE_PGREAT_BASE..=SKIN_OPTION_BMZ_JUDGE_LANE_PGREAT_LAST => {
            state.judge_lane_index[(op - SKIN_OPTION_BMZ_JUDGE_LANE_PGREAT_BASE) as usize]
                == Some(0)
        }
        SKIN_OPTION_BMZ_JUDGE_LANE_FAST_BASE..=SKIN_OPTION_BMZ_JUDGE_LANE_FAST_LAST => {
            state.judge_lane_timing_sign[(op - SKIN_OPTION_BMZ_JUDGE_LANE_FAST_BASE) as usize]
                == Some(1)
        }
        SKIN_OPTION_BMZ_JUDGE_LANE_SLOW_BASE..=SKIN_OPTION_BMZ_JUDGE_LANE_SLOW_LAST => {
            state.judge_lane_timing_sign[(op - SKIN_OPTION_BMZ_JUDGE_LANE_SLOW_BASE) as usize]
                == Some(-1)
        }
        1 => matches!(
            state.select_row_kind,
            SelectRowKind::Folder
                | SelectRowKind::TableFolder
                | SelectRowKind::CourseFolder
                | SelectRowKind::NewSongFolder
                | SelectRowKind::SearchFolder
                | SelectRowKind::Command
                | SelectRowKind::Container
                | SelectRowKind::SettingsRoot
                | SelectRowKind::SettingsFolder
                | SelectRowKind::SettingsBack
                | SelectRowKind::SettingsClose
        ),
        SKIN_OPTION_BMZ_SETTINGS_FOLDER => matches!(
            state.select_row_kind,
            SelectRowKind::SettingsRoot | SelectRowKind::SettingsFolder
        ),
        SKIN_OPTION_BMZ_SETTINGS_BACK => state.select_row_kind == SelectRowKind::SettingsBack,
        SKIN_OPTION_BMZ_SETTINGS_CLOSE => state.select_row_kind == SelectRowKind::SettingsClose,
        2 => select_song_detail_row(state),
        3 => state.select_row_kind == SelectRowKind::Course,
        1030 => {
            matches!(state.select_row_kind, SelectRowKind::Executable | SelectRowKind::NewCourse)
        }
        1031 => state.select_row_kind == SelectRowKind::RandomCourse,
        1008 => state.table_song,
        1002..=1017 => gradebar_constraint_op_matches(op, state),
        5 => {
            !state.in_settings
                && (matches!(
                    state.select_row_kind,
                    SelectRowKind::Executable | SelectRowKind::NewCourse
                ) || (state.select_in_library
                    && !state.select_is_folder
                    && matches!(
                        state.select_row_kind,
                        SelectRowKind::Song | SelectRowKind::Course | SelectRowKind::RandomCourse
                    )))
        }
        // OPTION_OFFLINE / OPTION_ONLINE. beatoraja は設定済み IR 接続の有無を
        // 返す。結果スキンでは 51 が IR 送信完了/失敗の timer 173/174 を
        // 描画する前提条件としても使われる。
        50 => !state.ir_ranking.online,
        51 => state.ir_ranking.online,
        // SelectedBarClearDrawCondition: these lamps describe the selected score,
        // not the gauge selected for the next play.
        100..=105 | 1100..=1104 => {
            let clear_index = match op {
                100 => 0,
                101 => 1,
                1100 => 2,
                1101 => 3,
                102 => 4,
                103 => 5,
                104 => 6,
                1102 => 7,
                105 => 8,
                1103 => 9,
                1104 => 10,
                _ => unreachable!(),
            };
            state.select_screen
                && !state.in_settings
                && state.select_clear_index == clear_index
                && (op != 100
                    || matches!(state.select_row_kind, SelectRowKind::Song | SelectRowKind::Course))
        }
        21..=27 => i32::from(state.select_option_panel) == op - 20,
        160..=164 => select_key_mode_option_matches(op, state),
        1160 | 1161 | SKIN_OPTION_BMZ_KEY_MODE_24K | SKIN_OPTION_BMZ_KEY_MODE_48K => {
            select_key_mode_option_matches(op, state)
        }
        // ED-rian uses the filter order here, unlike song options 160..164/1160..1161.
        2500..=2507 if state.select_screen => {
            state.select_mode_extended_index == [0, 2, 4, 5, 1, 3, 6, 7][(op - 2500) as usize]
        }
        SKIN_OPTION_BMZ_KEY_MODE_BASE..=SKIN_OPTION_BMZ_KEY_MODE_LAST => {
            select_key_mode_option_matches(op, state)
        }
        SKIN_OPTION_BMZ_NO_SCRATCH | SKIN_OPTION_BMZ_SINGLE_PLAY | SKIN_OPTION_BMZ_DOUBLE_PLAY => {
            select_key_mode_option_matches(op, state)
        }
        196 | 197 | 198 | 1196..=1208 if state.result_failed.is_some() => {
            result_replay_op_matches(op, state)
        }
        126..=131 | 1128..=1131 if state.result_failed.is_some() => {
            result_arrange_op_matches(op, state)
        }
        196 | 197 | 198 | 1196..=1208 => select_replay_op_matches(op, state),
        200..=207 => select_rank_op_matches(op, state),
        // OPTION_AAA..OPTION_F (220..227)。beatoraja の ScoreDataProperty.rank
        // と同じく、現在の EX スコアが譜面全体の 27 段階閾値に到達したかを返す。
        220..=227 => play_rank_option_matches(op, state),
        300..=318 if state.result_failed.is_some() => result_rank_op_matches(op, state),
        300..=307 => select_small_rank_op_matches(op, state),
        320..=327 => best_rank_op_matches(op, state),
        // OPTION_NO_LN / OPTION_LN. 譜面未選択・未確定時は両方 false。
        // Play / ResultではLN policy適用後の実効譜面を使う。
        172 => state.chart_has_long_notes.is_some_and(|has_long_notes| !has_long_notes),
        173 => state.chart_has_long_notes == Some(true),
        170 => {
            state.skin_attempt.has_bga.or_else(|| (!state.select_screen).then_some(state.has_bga))
                == Some(false)
        }
        171 => {
            state.skin_attempt.has_bga.or_else(|| (!state.select_screen).then_some(state.has_bga))
                == Some(true)
        }
        // SongDataBooleanProperty returns false for both branches without a selected song.
        174 => select_song_option_matches(state) && !state.select_has_document,
        175 => select_song_option_matches(state) && state.select_has_document,
        // OPTION_BPMCHANGE (BPM変化あり) / OPTION_BPMSTOP (STOP命令あり)
        176 => chart_metadata_option_available(state) && state.min_bpm >= state.max_bpm,
        177 => chart_metadata_option_available(state) && state.min_bpm < state.max_bpm,
        178 => state.skin_attempt.has_random_sequence == Some(false),
        179 => state.skin_attempt.has_random_sequence == Some(true),
        1177 => state.has_bpm_stop,
        // OPTION_NOW_LOADING / OPTION_LOADED
        80 => !state.skin_loaded,
        81 => state.skin_loaded,
        // OPTION_NO_STAGEFILE / OPTION_STAGEFILE
        190 => !state.has_stagefile,
        191 => state.has_stagefile,
        // OPTION_NO_BANNER / OPTION_BANNER (192/193)
        192 => select_banner_option_matches(false, state),
        193 => select_banner_option_matches(true, state),
        // OPTION_NO_BACKBMP / OPTION_BACKBMP
        194 => !state.has_backbmp,
        195 => state.has_backbmp,
        // OPTION_LANECOVER1_CHANGING / OPTION_LANECOVER1_ON / OPTION_LIFT1_ON / OPTION_HIDDEN1_ON
        270 => state.lane_cover_changing,
        271 => state.lanecover_enabled,
        272 => state.lift_enabled,
        273 => state.hidden_enabled,
        400 => state.constant_enabled,
        // OPTION_1P_0_9 .. OPTION_1P_100. beatoraja evaluates these only on
        // BMSPlayer and compares the displayed gauge value with its configured maximum.
        230..=240 => gauge_range_option_matches(op, state),
        // OPTION_1P_BORDER_OR_MORE. A zero gauge fails even when the border is zero.
        1240 => state.play_screen && state.gauge > 0.0 && state.gauge >= state.gauge_border,
        // Judgement-existence options are live on BMSPlayer as well as Result.
        // Play skins use negative BAD/POOR ops to gate full-combo effects.
        // EmptyPoor is beatoraja's MISS bucket.
        2241 => state.judge_counts.pgreat > 0,
        2242 => state.judge_counts.great > 0,
        2243 => state.judge_counts.good > 0,
        2244 => state.judge_counts.bad > 0,
        2245 => state.judge_counts.poor > 0,
        2246 => state.judge_counts.empty_poor > 0,
        // Result/update comparison options. In play skins these are often reused
        // as target-reached draw conditions.
        // A first play on Result compares with beatoraja's empty ScoreData
        // (EX 0, combo 0, minbp Integer.MAX_VALUE).
        330 => result_previous_best(state, state.previous_best_ex_score, 0)
            .is_some_and(|best| state.ex_score > best),
        1330 => result_previous_best(state, state.previous_best_ex_score, 0)
            .is_some_and(|best| state.ex_score == best),
        331 => result_previous_best(state, state.previous_best_max_combo, 0)
            .is_some_and(|best| state.max_combo > best),
        1331 => result_previous_best(state, state.previous_best_max_combo, 0)
            .is_some_and(|best| state.max_combo == best),
        332 => result_previous_best(state, state.previous_best_bp, u32::MAX)
            .is_some_and(|best| current_bp(state) < best),
        1332 => result_previous_best(state, state.previous_best_bp, u32::MAX)
            .is_some_and(|best| current_bp(state) == best),
        335 => result_previous_best(state, state.previous_best_ex_score, 0).is_some_and(|best| {
            score_rate_cmp_value(state.ex_score, state.total_notes)
                > score_rate_cmp_value(best, state.total_notes)
        }),
        1335 => result_previous_best(state, state.previous_best_ex_score, 0).is_some_and(|best| {
            score_rate_cmp_value(state.ex_score, state.total_notes)
                == score_rate_cmp_value(best, state.total_notes)
        }),
        336 => state.target_ex_score.is_some_and(|target| state.ex_score > target),
        1336 => state.target_ex_score.is_some_and(|target| state.ex_score == target),
        350 => !state.lr2_result_flip,
        351 => state.lr2_result_flip,
        352..=354 if state.local_player().is_some() => {
            // Match outcome is always from 1P's perspective, even on a 2P result panel.
            let (ex, notes) =
                state.battle_result_primary.unwrap_or((state.ex_score, state.total_notes));
            (state.play_screen || state.result_failed.is_some())
                && state
                    .lr2_opponent
                    .as_ref()
                    .and_then(|other| other.local_outcome(ex, notes))
                    .is_some_and(|outcome| match op {
                        352 => outcome.is_gt(),
                        353 => outcome.is_lt(),
                        _ => outcome.is_eq(),
                    })
        }
        352 => state.target_ex_score.is_some_and(|target| state.ex_score > target),
        353 => state.target_ex_score.is_some_and(|target| state.ex_score < target),
        354 => state.target_ex_score.is_some_and(|target| state.ex_score == target),
        // OPTION_GAUGE_GROOVE / OPTION_GAUGE_HARD / OPTION_GAUGE_EX.
        // beatoraja uses the current gauge type index: 0..2 are groove-family,
        // 3+ are hard-family, and 1046 is true for assist/easy/ex variants.
        42 => state.gauge_type <= 2,
        43 => state.gauge_type >= 3,
        1046 => matches!(state.gauge_type, 0 | 1 | 4 | 5 | 7 | 8),
        // OPTION_NOT_COMPARE_RIVAL / OPTION_COMPARE_RIVAL。
        // beatoraja は選択中ライバルの有無で判定し、対象譜面のスコア有無は見ない。
        624 => !state.rival_selected,
        625 => state.rival_selected,
        // OPTION_IR_LOADING / LOADED / NOPLAYER / FAILED (601..604)。
        601 => matches!(state.ir_ranking.state, crate::scene::ResultIrState::Loading),
        602 => matches!(state.ir_ranking.state, crate::scene::ResultIrState::Loaded),
        603 => {
            matches!(state.ir_ranking.state, crate::scene::ResultIrState::Loaded)
                && state.ir_ranking.total_player == Some(0)
        }
        // 譜面制限 (Restricted) は beatoraja に property が無いため FAILED と同じ表示にする。
        604 => matches!(
            state.ir_ranking.state,
            crate::scene::ResultIrState::Failed | crate::scene::ResultIrState::Restricted
        ),
        // beatoraja MusicSelector: ranking object生成前はWAITING。
        606 => matches!(state.ir_ranking.state, crate::scene::ResultIrState::Waiting),
        // BooleanPropertyFactory のIR_BUSYは現行beatorajaでFAILと同条件。
        608 => matches!(
            state.ir_ranking.state,
            crate::scene::ResultIrState::Failed | crate::scene::ResultIrState::Restricted
        ),
        // BANNED / ACCESSING は現行beatorajaにもproperty実装がない。
        605 | 607 => false,
        // OPTION_DIFFICULTY0..5. 0 は UNKNOWN/OTHER、1..5 は BMS #DIFFICULTY。
        150 => state.difficulty <= 0 || state.difficulty > 5,
        151..=155 => state.difficulty == i64::from(op - 150),
        // OPTION_JUDGE_VERYHARD..VERYEASY (180..184)
        180..=184 => {
            (!state.select_screen
                || (!state.in_settings
                    && state.select_row_kind == SelectRowKind::Song
                    && !state.select_is_folder))
                && crate::chart_graph::judge_rank_option_id(state.judge_rank) == Some(op)
        }
        // OPTION_RESULT_CLEAR=90, OPTION_RESULT_FAIL=91
        // Result 画面以外 (result_failed == None) では両方 false。
        90 => state.result_failed == Some(false),
        91 => state.result_failed == Some(true),
        2310..=2315 if state.result_failed.is_some() => {
            state.result_gauge_deaths.points[(op - 2310) as usize].is_some()
        }
        // OPTION_AUTOPLAYOFF / OPTION_AUTOPLAYON
        32 => !state.autoplay,
        33 => state.autoplay,
        // PlayerResource.updateScore. Select など対象外 scene では両方 false。
        60 => state.score_save_enabled == Some(false),
        61 => state.score_save_enabled == Some(true),
        // BMSPlayer play mode. beatoraja では 82 は PLAY/PRACTICE、84 は REPLAY。
        82 => state.play_screen && !state.autoplay && !state.replay_playback,
        84 => state.play_screen && state.replay_playback,
        1080 => state.play_screen && state.practice_mode,
        // LR2 OPTION_1P/2P/3P_PERFECT..MISS and EARLY/LATE judge-detail conditions.
        // beatoraja maps FAST/EARLY to positive recent judge timing, LATE/SLOW to negative.
        // beatoraja の EARLY/LATE は `getNowJudge(player) > 1` も要求する。
        241..=246 => state.judge_index[0] == Some((op - 241) as usize),
        1242 => {
            state.judge_index[0].is_some_and(|index| index > 0)
                && state.judge_timing_sign[0] == Some(1)
        }
        1243 => {
            state.judge_index[0].is_some_and(|index| index > 0)
                && state.judge_timing_sign[0] == Some(-1)
        }
        1244..=1247 => split_judge_option_matches(state, 0, op - 1244),
        1264..=1267 => split_judge_option_matches(state, 1, op - 1264),
        1364..=1367 => split_judge_option_matches(state, 2, op - 1364),
        261..=266 => state.judge_index[1] == Some((op - 261) as usize),
        1262 => {
            state.judge_index[1].is_some_and(|index| index > 0)
                && state.judge_timing_sign[1] == Some(1)
        }
        1263 => {
            state.judge_index[1].is_some_and(|index| index > 0)
                && state.judge_timing_sign[1] == Some(-1)
        }
        361..=366 => state.judge_index[2] == Some((op - 361) as usize),
        1362 => {
            state.judge_index[2].is_some_and(|index| index > 0)
                && state.judge_timing_sign[2] == Some(1)
        }
        1363 => {
            state.judge_index[2].is_some_and(|index| index > 0)
                && state.judge_timing_sign[2] == Some(-1)
        }
        // These overlap skin-defined options. Only Select skins opting into
        // the owned key filter use the KaleidBeat difficulty/lamp numbering.
        500..=519 if state.select_owned_keys => {
            let slot = (op - 500) as usize % 5;
            state.select_same_folder.is_some_and(|slots| match op {
                500..=504 => slots[slot].charts == 0,
                505..=509 => slots[slot].charts > 0,
                510..=514 => slots[slot].charts == 1,
                _ => slots[slot].charts > 1,
            })
        }
        520..=567 if state.select_owned_keys && (op - 520) % 10 <= 7 => {
            const LAMPS: [i32; 11] = [0, 1, 7, 7, 2, 3, 4, 6, 5, 5, 5];
            state.select_same_folder.is_some_and(|slots| {
                let slot = slots[((op - 520) / 10) as usize];
                slot.charts > 0 && LAMPS.get(slot.clear_index as usize) == Some(&((op - 520) % 10))
            })
        }
        // OPTION_COURSE_STAGE1..4 / OPTION_COURSE_STAGE_FINAL
        280 => state.course_stage == Some(CourseStageMarker::Stage1),
        281 => state.course_stage == Some(CourseStageMarker::Stage2),
        282 => state.course_stage == Some(CourseStageMarker::Stage3),
        283 => state.course_stage == Some(CourseStageMarker::Stage4),
        289 => state.course_stage == Some(CourseStageMarker::Final),
        // OPTION_MODE_COURSE
        290 => state.course_stage.is_some() || state.course_result.definition_stage_count > 0,
        2330 if state.select_screen => state.first_select,
        // beatoraja defines OPTION_MODE_NONSTOP / EXPERT / GRADE (291..293)
        // but does not expose BooleanProperty handlers for them.  Return
        // false here instead of falling through to skin property defaults.
        291..=293 => false,
        value => test_json_option_number(value, enabled_options),
    }
}

fn play_rank_option_matches(op: i32, state: &SkinDrawState) -> bool {
    if state.total_notes == 0 {
        return false;
    }
    let rank_index = if op == 227 { 0 } else { 24_i64.saturating_sub(i64::from(op - 220) * 3) };
    let threshold_numerator = rank_index.max(0);
    i64::from(state.ex_score) * 27 >= i64::from(state.total_notes) * 2 * threshold_numerator
}

fn split_judge_option_matches(state: &SkinDrawState, region: usize, option: i32) -> bool {
    // Per region: keys early/late, scratch early/late. Upstream compares whole milliseconds.
    let slot = region * 2 + usize::from(option < 2);
    state.judge_lane_index[slot].is_some_and(|rank| rank > 0)
        && state.judge_lane_timing_ms[slot]
            .is_some_and(|ms| if option % 2 == 0 { ms < 0 } else { ms > 0 })
}

/// The pre-save best value an update option compares with. Result without a
/// previous record uses beatoraja's empty ScoreData value; other scenes keep none.
fn result_previous_best(state: &SkinDrawState, previous: Option<u32>, empty: u32) -> Option<u32> {
    if state.skin_attempt.display_rule_index.is_some() {
        return None;
    }
    previous.or_else(|| state.result_failed.is_some().then_some(empty))
}

fn chart_metadata_option_available(state: &SkinDrawState) -> bool {
    state.chart_has_long_notes.is_some()
}

pub(in crate::skin) fn gauge_range_option_matches(op: i32, state: &SkinDrawState) -> bool {
    if !state.play_screen || state.gauge_max <= 0.0 {
        return false;
    }
    let range = (op - 230) as f32;
    let value = state.gauge / state.gauge_max;
    value >= range * 0.1 && value < (range + 1.0) * 0.1
}

pub(in crate::skin) fn gradebar_constraint_op_matches(op: i32, state: &SkinDrawState) -> bool {
    if state.select_row_kind != SelectRowKind::Course {
        return false;
    }
    let constraints = state.select_course_constraints;
    match op {
        1002 => constraints.class,
        1003 => constraints.mirror,
        1004 => constraints.random,
        1005 => constraints.no_speed,
        1006 => constraints.no_good,
        1007 => constraints.no_great,
        1010 => constraints.gauge_lr2,
        1011 => constraints.gauge_5k,
        1012 => constraints.gauge_7k,
        1013 => constraints.gauge_9k,
        1014 => constraints.gauge_24k,
        1015 => constraints.ln,
        1016 => constraints.cn,
        1017 => constraints.hcn,
        _ => false,
    }
}
