use super::*;

/// Rm-skin `text id="table"` と beatoraja `TEXT_TABLE1..3` (1001..1003) の表示ロジック。
pub fn format_rm_skin_course_table_text(
    course_stage: Option<CourseStageMarker>,
    primary: &str,
    secondary: &str,
    fallback: &str,
) -> String {
    if let Some(stage) = course_stage {
        return match stage {
            CourseStageMarker::Final => "COURSE : STAGE FINAL".to_string(),
            CourseStageMarker::Stage1 => "COURSE : STAGE 1".to_string(),
            CourseStageMarker::Stage2 => "COURSE : STAGE 2".to_string(),
            CourseStageMarker::Stage3 => "COURSE : STAGE 3".to_string(),
            CourseStageMarker::Stage4 => "COURSE : STAGE 4".to_string(),
        };
    }

    // Lua: `not tx1 or tx1 == "" and not tx2 or tx2 == ""`
    let use_fallback = secondary.is_empty() || (primary.is_empty() && secondary.is_empty());
    if use_fallback {
        if fallback.is_empty() {
            return "# No-Table".to_string();
        }
        return fallback.to_string();
    }

    if primary.is_empty() { format!(" > {secondary}") } else { format!("{primary} > {secondary}") }
}

#[cfg(test)]
pub(super) fn skin_state_text(text: &SkinTextDef, state: &SkinTextState<'_>) -> String {
    skin_state_text_with_draw_state(text, None, state)
}

pub(super) fn skin_state_text_with_draw_state(
    text: &SkinTextDef,
    draw_state: Option<&SkinDrawState>,
    state: &SkinTextState<'_>,
) -> String {
    skin_state_text_for_destination(text, draw_state, state, None)
}

pub(super) fn skin_state_text_for_destination(
    text: &SkinTextDef,
    draw_state: Option<&SkinDrawState>,
    state: &SkinTextState<'_>,
    placement: Option<(&SkinDestinationDef, &ResolvedSkinFrame)>,
) -> String {
    if let Some(property) = &text.value {
        if let Some(id) = property.resolve_id(PropertyFamily::String) {
            return skin_text_with_window(id, draw_state, state, text.window_length);
        }
        let expression = property.expression().unwrap_or_default();
        if let Some(draw_state) = draw_state
            && let Some(value) = evaluate_lua_text_expr(expression, draw_state)
        {
            return value;
        }
        if matches!(
            expression.trim(),
            "bmz:text_concat:1001:1002"
                | SKIN_EXPR_RESULT_TABLE_TITLE
                | SKIN_EXPR_DIFFICULTY_NAME
                | SKIN_EXPR_COURSE_TABLE_TEXT
        ) {
            let mut text = text.clone();
            text.value = None;
            text.value_expr = expression.to_string();
            return skin_state_text_for_destination(&text, draw_state, state, placement);
        }
        return String::new();
    }
    if let Some(draw_state) = draw_state
        && lua_value_callback_id(&text.value_expr).is_some()
    {
        return evaluate_lua_text_expr(&text.value_expr, draw_state).unwrap_or_default();
    }
    if let Some(draw_state) = draw_state
        && let Some(value) = m_select_daily_stats_text(&text.id, &draw_state.player_stats.daily)
    {
        return value;
    }
    if text.value_expr.trim() == "bmz:text_concat:1001:1002" {
        return format!("{} {}", state.table_text_primary, state.table_level);
    }
    if text.value_expr.trim() == SKIN_EXPR_RESULT_TABLE_TITLE {
        return format!(
            "{} {} {}",
            state.table_level,
            state.table_text_primary,
            skin_main_state_text(12, draw_state, state)
        );
    }
    if text.value_expr.trim() == SKIN_EXPR_DIFFICULTY_NAME {
        return state.difficulty_name.to_string();
    }
    if text.value_expr.trim() == "bmz:play_level" {
        return if state.play_level.is_empty() {
            String::new()
        } else {
            format!("LV {}", state.play_level)
        };
    }
    if !text.constant_text.is_empty() {
        return text.constant_text.clone();
    }
    if let Some(ref_id) = text.number_ref {
        let Some(value) = draw_state.and_then(|state| {
            let id = placement.map_or(ref_id, |(destination, frame)| {
                battle_number_ref(ref_id, destination, frame, state)
            });
            skin_number_with_window(id, state, text.window_length)
        }) else {
            return String::new();
        };
        let width = text.digit.clamp(0, 64) as usize;
        let padding = NumberPadding::from_skin_fields(text.zeropadding, text.padding);
        let prefix = &text.prefix;
        let suffix = &text.suffix;
        return match (padding, text.show_plus) {
            (NumberPadding::None, false) => format!("{prefix}{value}{suffix}"),
            (NumberPadding::None, true) => format!("{prefix}{value:+}{suffix}"),
            (NumberPadding::Zero, false) => format!("{prefix}{value:0width$}{suffix}"),
            (NumberPadding::Zero, true) => format!("{prefix}{value:+0width$}{suffix}"),
            (NumberPadding::Blank, false) => format!("{prefix}{value:>width$}{suffix}"),
            (NumberPadding::Blank, true) => format!("{prefix}{value:>+width$}{suffix}"),
        };
    }
    if let Some(region) = text.judge_region {
        let Some(state) = draw_state else {
            return String::new();
        };
        let Some(value) = skin_judge_region_text(state, region) else {
            return String::new();
        };
        return format!("{}{}{}", text.prefix, value, text.suffix);
    }
    if let Some(region) = text.judge_timing_region {
        let Some(state) = draw_state else {
            return String::new();
        };
        let Some(value) = skin_judge_timing_text(state, region) else {
            return String::new();
        };
        return format!("{}{}{}", text.prefix, value, text.suffix);
    }
    if text.value_expr.trim() == SKIN_EXPR_COURSE_TABLE_TEXT {
        return format_rm_skin_course_table_text(
            state.course_stage,
            state.table_text_primary,
            state.table_text_secondary,
            state.table_text_fallback,
        );
    }
    // A songlist.text slot supplies its row title even when the skin chose
    // an arbitrary object id. Keep explicit values and ordinary text refs.
    if is_select_bar_text_id(&text.id)
        || (!state.bar_text.is_empty()
            && text.ref_id == 0
            && text.value.is_none()
            && text.value_expr.is_empty())
    {
        return state.bar_text.to_string();
    }
    if (matches!(text.ref_id, 1 | 3) || text.id == "bmz_select_target")
        && let Some(draw) = draw_state
        && let Some(player) = draw.local_player()
    {
        return if placement.is_some_and(|(dest, frame)| destination_is_player2(dest, frame, draw)) {
            state.player_name.to_string()
        } else {
            player.name.clone()
        };
    }
    match text.id.as_str() {
        "bmz_select_arrange" => return state.select_arrange.to_string(),
        "bmz_select_arrange_2p" => return state.select_arrange_2p.to_string(),
        "bmz_select_target" => return select_target_name(state.target),
        "bmz_select_gauge" => return state.select_gauge.to_string(),
        "bmz_select_gauge_auto_shift" => return state.select_gauge_auto_shift.to_string(),
        "bmz_select_bottom_shiftable_gauge" => {
            return state.select_bottom_shiftable_gauge.to_string();
        }
        "bmz_select_double_option" => return state.select_double_option.to_string(),
        "bmz_select_hs_fix" => return state.select_hs_fix.to_string(),
        "bmz_select_assist" => return state.select_assist.to_string(),
        "bmz_select_mode" => return state.select_mode.to_string(),
        "bmz_select_sort" => return state.select_sort.to_string(),
        "bmz_select_ln_mode" => return state.select_ln_mode.to_string(),
        "bmz_select_bga" => return state.select_bga.to_string(),
        "bmz_select_chart_replication" => return state.select_chart_replication.to_string(),
        "bmz_select_judge_timing_auto_adjust" => {
            return state.select_judge_timing_auto_adjust.to_string();
        }
        _ => {}
    }
    skin_text_with_window(text.ref_id, draw_state, state, text.window_length)
}

fn is_select_bar_text_id(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    ["bartext", "bar_text", "bar-text"].into_iter().any(|needle| {
        id.match_indices(needle).any(|(start, _)| {
            let suffix = &id[start + needle.len()..];
            suffix.is_empty()
                || suffix
                    .as_bytes()
                    .first()
                    .is_some_and(|byte| byte.is_ascii_digit() || matches!(byte, b'_' | b'-'))
        })
    })
}

pub(super) fn skin_main_state_text(
    ref_id: i32,
    draw_state: Option<&SkinDrawState>,
    state: &SkinTextState<'_>,
) -> String {
    skin_text_with_window(ref_id, draw_state, state, None)
}

fn skin_text_with_window(
    ref_id: i32,
    draw_state: Option<&SkinDrawState>,
    state: &SkinTextState<'_>,
    window: Option<i32>,
) -> String {
    let ref_id = draw_state.map_or(ref_id, |draw| draw.battle_text_ref(ref_id));
    if let Some(value) = crate::scene::detail_options::text(
        ref_id,
        draw_state.and_then(|state| state.detail_options.as_deref()),
    ) {
        return value.to_string();
    }
    if let Some((value, lane)) = SkinLaneValue::decode(ref_id) {
        let score = draw_state.and_then(|state| state.result_lane_scores[lane]);
        return match value {
            SkinLaneValue::Rank => {
                score.and_then(|score| score.rank_label()).unwrap_or_default().to_owned()
            }
            SkinLaneValue::ExRate => {
                score.and_then(|score| score.ex_rate_label()).unwrap_or_default()
            }
            _ => String::new(),
        };
    }
    match ref_id {
        SKIN_REF_BMZ_RECENT_TIMING | SKIN_REF_BMZ_RECENT_STDDEV => draw_state
            .and_then(|state| recent_timing_stats(state, window))
            .map(|(mean, deviation)| {
                if ref_id == SKIN_REF_BMZ_RECENT_TIMING {
                    let sign = if mean < 0 { "-" } else { "+" };
                    let magnitude = mean.unsigned_abs();
                    format!("{sign}{}.{:02}ms", magnitude / 100, magnitude % 100)
                } else {
                    format!("{}.{:02}ms", deviation / 100, deviation % 100)
                }
            })
            .unwrap_or_default(),
        SKIN_TEXT_BMZ_SELECT_BATTLE_NAME..=SKIN_TEXT_BMZ_SELECT_BATTLE_DOUBLE => draw_state
            .filter(|state| state.select_screen)
            .and_then(|state| state.select_battle.as_ref())
            .map(|battle| match ref_id {
                SKIN_TEXT_BMZ_SELECT_BATTLE_NAME => battle.name.clone(),
                SKIN_TEXT_BMZ_SELECT_BATTLE_ARRANGE => battle.arrange.clone().unwrap_or_default(),
                SKIN_TEXT_BMZ_SELECT_BATTLE_ARRANGE_2P => {
                    battle.arrange_2p.clone().unwrap_or_default()
                }
                _ => battle.double_option.clone().unwrap_or_default(),
            })
            .unwrap_or_default(),
        SKIN_REF_BMZ_PLAYER2_BASE..=SKIN_REF_BMZ_PLAYER2_LAST => {
            draw_state.and_then(|draw| draw.local_player()?.skin_text(ref_id)).unwrap_or_default()
        }
        SKIN_TEXT_BMZ_PLAYER2_NAME => draw_state
            .and_then(|draw| draw.local_player())
            .map(|player| player.name.clone())
            .unwrap_or_default(),
        1 | 3 | 20742 if let Some(player) = draw_state.and_then(|s| s.local_player()) => {
            player.name.clone()
        }
        20743 if draw_state.is_some_and(|s| s.local_player().is_some()) => {
            state.player_name.to_string()
        }
        20748 | 20749 => draw_state
            .and_then(|s| {
                Some(s.local_player()?.comparison_line(
                    (ref_id - 20748) as usize,
                    state.player_name,
                    s.battle_scores(),
                ))
            })
            .unwrap_or_default(),
        1 => state.rival_or_target_name.unwrap_or_default().to_string(),
        2 => state.player_name.to_string(),
        3 => target_setting_name(state.target),
        60 if draw_state.is_some_and(|s| s.select_owned_keys) => state.select_mode.to_string(),
        10 | 12 => {
            let title = if ref_id == 10 {
                state.title.to_string()
            } else {
                full_label(state.title, state.subtitle)
            };
            let freq = draw_state
                .filter(|draw| draw.play_screen || draw.result_failed.is_some())
                .map_or(0, |draw| draw.freq_semitones);
            bmz_core::freq::freq_title(title, freq)
        }
        11 => state.subtitle.to_string(),
        13 => state.genre.to_string(),
        14 => state.artist.to_string(),
        15 => state.subartist.to_string(),
        16 => full_label(state.artist, state.subartist),
        17 => state.table_level.to_string(),
        30 => state.search_word.to_string(),
        86 => state.select_chart_replication.to_string(),
        120..=129 => ir_ranking_entry(state.ir_ranking, ref_id - 120)
            .map(|entry| entry.player_name.as_str().to_string())
            .unwrap_or_default(),
        150..=159 => state.course_titles[(ref_id - 150) as usize].to_string(),
        SKIN_TEXT_BMZ_CHART_TEXT => state.chart_text.to_string(),
        SKIN_TEXT_BMZ_DIFFICULTY_TABLES_TEXT => state.difficulty_tables.joined().to_string(),
        SKIN_TEXT_BMZ_DIFFICULTY_TABLE_1..=SKIN_TEXT_BMZ_DIFFICULTY_TABLE_10 => state
            .difficulty_tables
            .label((ref_id - SKIN_TEXT_BMZ_DIFFICULTY_TABLE_1) as usize)
            .to_string(),
        SKIN_TEXT_BMZ_CHART_MISS_TEXT => state.chart_miss_text.to_string(),
        SKIN_TEXT_BMZ_SYSTEM_MESSAGE => state.system_message.to_string(),
        LR2_TEXT_BASE..=LR2_TEXT_LAST => lr2_text(ref_id - LR2_TEXT_BASE, draw_state, state),
        190..=196 => {
            draw_state.map(|state| random_mix_option_text(ref_id, state)).unwrap_or_default()
        }
        SKIN_REF_BMZ_RESULT_IR_SCOPE => {
            draw_state.map(|state| state.ir_ranking.scope.label().to_string()).unwrap_or_default()
        }
        SKIN_REF_BMZ_BEST_SCORE_ARRANGE_1P..=SKIN_REF_BMZ_BEST_SCORE_DOUBLE_OPTION => draw_state
            .and_then(|state| state.skin_attempt.best_score_options)
            .map(|options| options.label(ref_id).to_string())
            .unwrap_or_default(),
        SKIN_REF_BMZ_SCORE_GRADE_CURRENT => draw_state
            .and_then(score_grade_facts)
            .map(|facts| facts.current_label().to_string())
            .unwrap_or_default(),
        SKIN_REF_BMZ_SCORE_GRADE_NEXT => draw_state
            .and_then(score_grade_facts)
            .map(|facts| facts.next_label().to_string())
            .unwrap_or_default(),
        SKIN_REF_BMZ_SCORE_GRADE_NEAREST => draw_state
            .and_then(score_grade_facts)
            .map(|facts| facts.nearest_label().to_string())
            .unwrap_or_default(),
        STRING_PRIMARY_SCORING_RULE..=STRING_PRIMARY_SCORING_DETAILS => draw_state
            .filter(|s| s.select_screen || s.play_screen || s.result_failed.is_some())
            .map(|s| {
                scoring_rule_text(
                    ref_id,
                    s.rule_mode_index,
                    s.skin_attempt.display_rule_index,
                    (s.result_failed.is_some() && s.course_result.stage_count == 0)
                        .then_some(s.result_gauge_graph_type.unwrap_or(s.gauge_type)),
                )
            })
            .unwrap_or_default(),
        SKIN_REF_BMZ_RULE_MODE => draw_state
            .map(|state| rule_mode_label(state.displayed_rule_mode_index()).to_string())
            .unwrap_or_default(),
        SKIN_REF_BMZ_LN_POLICY_SETTING => draw_state
            .and_then(|state| state.ln_policy_setting_index)
            .map(|index| ln_policy_label(index).to_string())
            .unwrap_or_default(),
        SKIN_REF_BMZ_LN_SCORE_POLICY => draw_state
            .and_then(|state| state.ln_score_policy_index)
            .map(|index| ln_policy_label(index).to_string())
            .unwrap_or_default(),
        SKIN_TEXT_BMZ_DAILY_RANK => draw_state
            .map(|state| daily_rank_label(&state.player_stats.daily).to_string())
            .unwrap_or_default(),
        SKIN_TEXT_BMZ_DAILY_RECENT_BASE..=SKIN_TEXT_BMZ_DAILY_RECENT_LAST => draw_state
            .map(|state| {
                state.player_stats.daily.recent_titles
                    [(ref_id - SKIN_TEXT_BMZ_DAILY_RECENT_BASE) as usize]
                    .clone()
            })
            .unwrap_or_default(),
        1900 => draw_state
            .filter(|state| !state.select_screen || state.duration_green_ms.is_some())
            .map(|state| {
                if skin_hispeed_mode_is_floating(state) {
                    "FHS"
                } else if skin_base_hispeed_index(state) == 1 {
                    "NHS"
                } else {
                    "CHS"
                }
                .to_string()
            })
            .unwrap_or_default(),
        SKIN_REF_BMZ_BASE_HISPEED => draw_state
            .map(|state| if skin_base_hispeed_index(state) == 1 { "NHS" } else { "CHS" })
            .unwrap_or_default()
            .to_string(),
        SKIN_REF_BMZ_HISPEED_CONFIG => draw_state
            .map(|state| match skin_hispeed_config_index(state) {
                0 => "NORMAL",
                1 => "CLASSIC",
                2 => "FLOATING",
                3 => "NORMAL+FLOATING",
                5 => "LR2",
                _ => "CLASSIC+FLOATING",
            })
            .unwrap_or_default()
            .to_string(),
        // beatoraja StringPropertyFactory: 1001=tablename, 1002=tablelevel,
        // 1003=tablefull.  Rm-skin's combined table label is handled above by
        // id/value_expr, so direct numeric refs follow the beatoraja mapping.
        1001 => state.table_text_primary.to_string(),
        1002 => state.table_level.to_string(),
        1003 => state.table_text_fallback.to_string(),
        1010 => format!("bmz-player {}", env!("CARGO_PKG_VERSION")),
        1020 => {
            if !state.ir_ranking.online {
                String::new()
            } else {
                state.ir_ranking.provider_name.as_str().to_string()
            }
        }
        1021 => state.ir_ranking.user_name.as_str().to_string(),
        1030 => skin_chart_hash_text(state.chart_md5),
        1031 => skin_chart_hash_text(state.chart_sha256),
        200..=209 => select_target_name_by_offset(state.target, ref_id - 210),
        210..=219 => select_target_name_by_offset(state.target, ref_id - 209),
        1000 => state.directory.to_string(),
        _ => String::new(),
    }
}

fn skin_chart_hash_text<const N: usize>(hash: Option<&[u8; N]>) -> String {
    let Some(hash) = hash else { return String::new() };
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(N * 2);
    for byte in hash {
        text.push(HEX[usize::from(byte >> 4)] as char);
        text.push(HEX[usize::from(byte & 15)] as char);
    }
    text
}

/// LR2 texts whose meaning differs from beatoraja (`LR2_TEXT_BASE + id`).
/// Labels of settings BMZ can change show BMZ's current values. Embedded skin
/// settings show the edited skin and ten customize rows from the scroll position; random
/// course settings (190..199) have no BMZ counterpart.
fn lr2_text(id: i32, draw_state: Option<&SkinDrawState>, state: &SkinTextState<'_>) -> String {
    if let Some(draw) = draw_state
        && let Some(label) = lr2_option_label(id, draw, state)
    {
        return label;
    }
    let Some(settings) = state.lr2_skin_settings else {
        return String::new();
    };
    let row = |offset: i32| settings.items.get(settings.scroll + offset as usize);
    match id {
        50 => settings.skin_name.clone(),
        51 => settings.skin_author.clone(),
        100..=109 => row(id - 100).map(|(name, _)| name.clone()).unwrap_or_default(),
        110..=119 => row(id - 110).map(|(_, value)| value.clone()).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Current values of settings BMZ can change, in BMZ's wording.
fn lr2_option_label(id: i32, draw: &SkinDrawState, state: &SkinTextState<'_>) -> Option<String> {
    Some(match id {
        60 => state.select_mode.to_string(),
        61 => state.select_sort.to_string(),
        62 => ["ALL", "BEGINNER", "NORMAL", "HYPER", "ANOTHER", "INSANE"]
            .get(draw.select_difficulty_filter_index)
            .map_or_else(String::new, |label| label.to_string()),
        63 => state.select_arrange.to_string(),
        64 => state.select_arrange_2p.to_string(),
        65 => state.select_gauge.to_string(),
        66 => draw.local_player()?.skin_text(20710)?,
        68 if let Some(player) = draw.local_player() => {
            if player.auto_scratch { "AUTO SCRATCH" } else { "OFF" }.to_string()
        }
        67 | 68 => if draw.auto_scratch_setting { "AUTO SCRATCH" } else { "OFF" }.to_string(),
        69 if draw.local_player().is_some() => "BATTLE".to_string(),
        69 => match draw.lr2_select_battle_index {
            1 => "BATTLE",
            2 => "D-BATTLE",
            3 => "SP-TO-DP",
            4 => "G-BATTLE",
            _ => "OFF",
        }
        .to_string(),
        // D-BATTLE uses DP OPTION, so FLIP itself is off.
        70 if matches!(draw.select_double_option_index, 2 | 3) => "OFF".to_string(),
        70 => state.select_double_option.to_string(),
        74 => state.select_hs_fix.to_string(),
        76 => state.select_bga.to_string(),
        80 => if draw.judge_timing_auto_adjust { "ON" } else { "OFF" }.to_string(),
        84 => ["OFF", "HIDDEN", "SUDDEN", "HID+SUD"]
            [usize::from(draw.hidden_enabled) + 2 * usize::from(draw.lanecover_enabled)]
        .to_string(),
        85 if let Some(player) = draw.local_player() => {
            ["OFF", "HIDDEN", "SUDDEN", "HID+SUD"][player.skin_number(20714)? as usize].to_string()
        }
        85 => ["OFF", "HIDDEN", "SUDDEN", "HID+SUD"]
            [usize::from(draw.hidden_enabled) + 2 * usize::from(draw.lanecover_enabled)]
        .to_string(),
        _ => return None,
    })
}
pub(super) fn lua_main_state_text_values(
    draw_state: &SkinDrawState,
    text_state: &SkinTextState<'_>,
) -> BTreeMap<i32, String> {
    let mut refs = vec![
        1,
        2,
        3,
        10,
        11,
        12,
        13,
        14,
        15,
        16,
        17,
        30,
        60,
        1000,
        1001,
        1002,
        1003,
        1010,
        1020,
        1021,
        1030,
        1031,
        1900,
        SKIN_REF_BMZ_BASE_HISPEED,
        SKIN_REF_BMZ_RECENT_TIMING,
        SKIN_REF_BMZ_RECENT_STDDEV,
        SKIN_REF_BMZ_HISPEED_CONFIG,
        SKIN_TEXT_BMZ_DAILY_RANK,
        SKIN_REF_BMZ_SCORE_GRADE_CURRENT,
        SKIN_REF_BMZ_SCORE_GRADE_NEXT,
        SKIN_REF_BMZ_SCORE_GRADE_NEAREST,
        SKIN_REF_BMZ_RULE_MODE,
        STRING_PRIMARY_SCORING_RULE,
        STRING_DISPLAY_SCORING_RULE,
        STRING_CONFIGURED_PRIMARY_SCORING_RULE,
        STRING_SCORING_RULE,
        STRING_PRIMARY_SCORING_DETAILS,
        SKIN_REF_BMZ_LN_POLICY_SETTING,
        SKIN_REF_BMZ_LN_SCORE_POLICY,
        SKIN_TEXT_BMZ_CHART_TEXT,
        SKIN_TEXT_BMZ_CHART_MISS_TEXT,
        SKIN_TEXT_BMZ_SYSTEM_MESSAGE,
        SKIN_TEXT_BMZ_PLAYER2_NAME,
    ];
    if draw_state.local_player().is_some() {
        refs.extend([20742, 20743, 20748, 20749]);
        refs.extend(SKIN_REF_BMZ_PLAYER2_BASE..=SKIN_REF_BMZ_PLAYER2_LAST);
    }
    refs.extend(120..=129);
    refs.extend(SKIN_TEXT_BMZ_DIFFICULTY_TABLES_TEXT..=SKIN_TEXT_BMZ_DIFFICULTY_TABLE_10);
    refs.extend(SKIN_TEXT_BMZ_SELECT_BATTLE_NAME..=SKIN_TEXT_BMZ_SELECT_BATTLE_DOUBLE);
    refs.extend(SKIN_REF_BMZ_BEST_SCORE_ARRANGE_1P..=SKIN_REF_BMZ_BEST_SCORE_DOUBLE_OPTION);
    refs.extend(150..=159);
    refs.extend(190..=196);
    refs.extend(200..=219);
    refs.extend(SKIN_TEXT_BMZ_DAILY_RECENT_BASE..=SKIN_TEXT_BMZ_DAILY_RECENT_LAST);
    for &lane in draw_state.skin_attempt.keys.input_key_mode().active_lanes() {
        if draw_state.result_lane_scores[lane.index()].is_some() {
            refs.push(SkinLaneValue::Rank.id(lane));
            refs.push(SkinLaneValue::ExRate.id(lane));
        }
    }
    if draw_state.detail_options.is_some() {
        refs.extend(SKIN_TEXT_DETAIL_OPTIONS_BASE..=SKIN_TEXT_DETAIL_OPTIONS_LAST);
        for slot in 0..crate::scene::detail_options::DETAIL_OPTION_DRAW_SLOTS as i32 {
            let base = SKIN_DETAIL_OPTIONS_ROW_BASE + slot * SKIN_DETAIL_OPTIONS_ROW_STRIDE;
            refs.extend(base..=base + 3);
            let base =
                SKIN_DETAIL_OPTIONS_CHOICE_BASE + slot * SKIN_DETAIL_OPTIONS_CHOICE_ITEM_STRIDE;
            refs.extend(
                (0..SKIN_DETAIL_OPTIONS_CHOICES as i32)
                    .map(|choice| base + choice * SKIN_DETAIL_OPTIONS_CHOICE_STRIDE),
            );
        }
    }
    refs.into_iter()
        .map(|ref_id| (ref_id, skin_main_state_text(ref_id, Some(draw_state), text_state)))
        .collect()
}

fn rule_mode_label(index: usize) -> &'static str {
    use bmz_gameplay::rule::RuleMode;
    // RuleMode::ALL keeps the skin's rule indices, including LR2 (3).
    RuleMode::ALL.get(index).copied().map_or("", RuleMode::display_name)
}

/// BMZ has no per-chart rule fallback or separate native scoring scale.
pub fn scoring_rule_text(
    id: i32,
    primary: usize,
    comparison: Option<usize>,
    result_gauge: Option<i32>,
) -> String {
    let primary = rule_mode_label(primary);
    let displayed = comparison.map(rule_mode_label).unwrap_or(primary);
    match id {
        STRING_PRIMARY_SCORING_RULE | STRING_CONFIGURED_PRIMARY_SCORING_RULE => primary.to_owned(),
        STRING_DISPLAY_SCORING_RULE => displayed.to_owned(),
        STRING_SCORING_RULE if let Some(gauge) = result_gauge => {
            let gauges = [
                "ASSIST EASY",
                "EASY",
                "NORMAL",
                "HARD",
                "EX-HARD",
                "HAZARD",
                "CLASS",
                "EX-CLASS",
                "EX-HARD CLASS",
            ];
            let gauge = gauges.get(gauge as usize).copied().unwrap_or("GAUGE");
            let kind = if comparison.is_some() { "Secondary" } else { "Primary" };
            format!("{kind}: {displayed} / {gauge}")
        }
        STRING_PRIMARY_SCORING_DETAILS if result_gauge.is_some() => {
            format!("{primary} → {primary}")
        }
        _ => String::new(),
    }
}

fn ln_policy_label(index: usize) -> &'static str {
    match index {
        0 => "AUTO(LN)",
        1 => "AUTO(CN)",
        2 => "AUTO(HCN)",
        3 => "FORCE(LN)",
        4 => "FORCE(CN)",
        5 => "FORCE(HCN)",
        6 => "FORCE(HLN)",
        _ => "",
    }
}

fn random_mix_option_text(ref_id: i32, state: &SkinDrawState) -> String {
    let value = state.random_mix_options[(ref_id - 190) as usize];
    match ref_id {
        190 => {
            if value == 0 {
                "OFF".to_string()
            } else {
                format!("LEVEL {value}")
            }
        }
        191 | 192 => {
            if value == 0 {
                "NO LIMIT".to_string()
            } else {
                format!("LEVEL {value}")
            }
        }
        193 => {
            if value == 0 {
                "NO LIMIT".to_string()
            } else {
                format!("+- {value}BPM")
            }
        }
        194 | 195 => {
            if value == 0 {
                "NO LIMIT".to_string()
            } else {
                format!("{value} BPM")
            }
        }
        196 => {
            if value == 0 {
                "RANDOM".to_string()
            } else {
                format!("{value} STAGE")
            }
        }
        _ => String::new(),
    }
}

pub fn lua_main_state_option(
    option_id: i32,
    enabled_options: &[i32],
    state: &SkinDrawState,
) -> bool {
    test_skin_op(option_id, enabled_options, state)
}

pub fn lua_main_state_number(ref_id: i32, state: &SkinDrawState) -> i64 {
    skin_state_number(ref_id, state)
        .or_else(|| lua_missing_number(ref_id, state))
        .unwrap_or_default()
}

/// 通常の数値描画では非表示のまま、Luaと数値式にはbeatoraja互換の欠損値を渡す。
pub(in crate::skin) fn lua_missing_number(ref_id: i32, state: &SkinDrawState) -> Option<i64> {
    if state.local_player().is_some()
        && crate::snapshot::LocalBattleSnapshot::score_ref(ref_id).is_some()
    {
        return Some(i64::from(i32::MIN));
    }
    // ScoreDataProperty initializes BEST_RATE to zero, even without ScoreData.
    if matches!(ref_id, 183 | 184) {
        return Some(0);
    }
    if matches!(ref_id, 1163 | 1164)
        && state.select_screen
        && state.select_row_kind == SelectRowKind::Song
        && !state.select_in_library
    {
        // beatorajaでは難易度表の未所持譜面にも譜面情報があり、譜面長の初期値は0。
        return Some(0);
    }
    (matches!(ref_id, 85..=89 | 102 | 103 | 115 | 116 | 122 | 123 | 135 | 136 | 155..=158 | 285..=289)
        || matches!(ref_id, 243..=249 | 380..=400 | 528..=533 | 1163 | 1164)
        || matches!(
            SkinLaneValue::decode(ref_id),
            Some((SkinLaneValue::Notes | SkinLaneValue::Rank | SkinLaneValue::Bp, _))
        )
        || (state.result_failed.is_some() && matches!(ref_id, 176 | 178)))
    .then_some(i64::from(i32::MIN))
}

pub fn lua_main_state_float(ref_id: i32, state: &SkinDrawState) -> f64 {
    f64::from(skin_state_float_number(ref_id, state).unwrap_or_default())
}

pub fn lua_main_state_timer(timer_id: i32, state: &SkinDrawState) -> Option<i32> {
    skin_timer_elapsed_ms(Some(timer_id), state)
}

pub fn lua_main_state_event_index(event_id: i32, state: &SkinDrawState) -> i32 {
    skin_state_event_index(event_id, state)
}

pub(super) const SELECT_TARGET_IDS: [&str; 13] = [
    "NONE",
    "RANK_A",
    "RANK_AA-",
    "RANK_AA",
    "RANK_AAA-",
    "RANK_AAA",
    "RANK_MAX-",
    "MAX",
    "RANK_NEXT",
    "IR_TOP",
    "IR_NEXT",
    "RIVAL TOP",
    "RIVAL NEXT",
];
pub(super) const SELECT_TARGET_NAMES: [&str; 13] = [
    "NO TARGET",
    "RANK A",
    "RANK AA-",
    "RANK AA",
    "RANK AAA-",
    "RANK AAA",
    "RANK MAX-",
    "MAX",
    "NEXT RANK",
    "IR TOP",
    "IR NEXT",
    "RIVAL TOP",
    "RIVAL NEXT",
];
