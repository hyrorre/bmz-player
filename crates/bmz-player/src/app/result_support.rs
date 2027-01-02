use super::*;
use bmz_render::snapshot::SkinKeyState;

/// Zero is the pending initial selection until the first IR task check.
pub(super) fn resolved_result_panel(
    current: i32,
    config: bmz_render::skin::ResultPanelConfig,
    available: bool,
) -> i32 {
    if available
        && (current == 1
            || (current == 0 && config.default == bmz_render::skin::ResultPanelDefault::Ranking))
    {
        1
    } else {
        2
    }
}

pub(super) fn result_panel_action(
    control: &ResolvedControl,
    config: bmz_render::skin::ResultPanelConfig,
) -> Option<ResultSkinClickAction> {
    use bmz_render::skin::{ResultPanelArrows, ResultPanelToggle};
    if let Some(panel) = result_panel_for_control(control) {
        return match config.arrows {
            ResultPanelArrows::Direct => Some(ResultSkinClickAction::SetPanel(panel)),
            ResultPanelArrows::Toggle => Some(ResultSkinClickAction::TogglePanel),
            ResultPanelArrows::None => None,
        };
    }
    (control.is_e2() && config.toggle == ResultPanelToggle::E2Press)
        .then_some(ResultSkinClickAction::TogglePanel)
}

pub(super) fn result_skin_click_action(event_id: i32) -> Option<ResultSkinClickAction> {
    match event_id {
        bmz_render::skin::SKIN_EVENT_SCORING_RULE => Some(ResultSkinClickAction::ChangeScoringRule),
        SKIN_EVENT_RESULT_PANEL_IR => Some(ResultSkinClickAction::SetPanel(1)),
        bmz_render::skin::SKIN_EVENT_RESULT_PANEL_TOGGLE => {
            Some(ResultSkinClickAction::TogglePanel)
        }
        SKIN_EVENT_RESULT_PANEL_GRAPH => Some(ResultSkinClickAction::SetPanel(2)),
        SKIN_EVENT_IR_SCOPE_GLOBAL => Some(ResultSkinClickAction::SelectIrScope(
            crate::screens::result_ir::ResultRankingTab::Global,
        )),
        SKIN_EVENT_IR_SCOPE_RIVAL => Some(ResultSkinClickAction::SelectIrScope(
            crate::screens::result_ir::ResultRankingTab::SelfAndRivals,
        )),
        SKIN_EVENT_IR_SCOPE_TOGGLE => Some(ResultSkinClickAction::ToggleIrScope),
        SKIN_EVENT_DAILY_STATISTICS_RESET => Some(ResultSkinClickAction::ResetDailyStatistics),
        89 => Some(ResultSkinClickAction::ToggleFavoriteSong),
        90 => Some(ResultSkinClickAction::ToggleFavoriteChart),
        19 => Some(ResultSkinClickAction::SaveReplay(0)),
        316..=318 => Some(ResultSkinClickAction::SaveReplay((event_id - 315) as u8)),
        _ => None,
    }
}

/// Result IR の相対スクロール量を返す。末尾方向を正とする。
pub(super) fn result_ir_scroll_rows_for_control(control: &ResolvedControl) -> Option<i32> {
    match control.standard() {
        Some(StandardKey::ArrowUp) => return Some(-1),
        Some(StandardKey::ArrowDown) => return Some(1),
        _ => {}
    }
    if control.is_scratch_down() {
        Some(1)
    } else if control.is_scratch_up() {
        Some(-1)
    } else {
        None
    }
}

/// 保存しないプレイのリザルトで、選曲キャッシュの IR ランキングを表示するか。
///
/// オートプレイとリプレイ再生が対象で、コース中の単曲リザルトも含む。
/// プラクティスや保存しない変換のプレイ、Viewer・latency 検証も対象外。
pub(super) fn cached_result_ir_applies(
    autoplay: bool,
    replay_playback: bool,
    viewer_or_validation: bool,
) -> bool {
    (autoplay || replay_playback) && !viewer_or_validation
}

/// コース曲間の中間リザルトかどうか。active_course を保持したまま finished_play
/// だけが立ち、finished_course はまだ無い状態を指す。中間リザルトでは retry を
/// 無効化し、次の曲へ進むだけにする (beatoraja MusicResult のコース分岐相当)。
pub(super) fn is_course_intermediate_result(
    active_course: bool,
    finished_course: bool,
    finished_play: bool,
) -> bool {
    active_course && finished_play && !finished_course
}

pub(super) fn toggled_result_panel(
    current: i32,
    supported: bool,
    ir_available: bool,
) -> Option<i32> {
    if !ir_available {
        return None;
    }
    let requested = match current {
        1 => 2,
        2 => 1,
        _ => return None,
    };
    selected_result_panel(current, requested, supported, ir_available)
}

pub(super) fn selected_result_panel(
    current: i32,
    requested: i32,
    supported: bool,
    ir_available: bool,
) -> Option<i32> {
    if !supported || current == requested {
        return None;
    }
    match requested {
        1 if ir_available => Some(1),
        2 if matches!(current, 1 | 2) => Some(2),
        _ => None,
    }
}

pub(super) fn result_failed_for_skin_ops(
    display_clear_type: ClearType,
    raw_clear_type: Option<ClearType>,
) -> bool {
    matches!(raw_clear_type.unwrap_or(display_clear_type), ClearType::Failed | ClearType::NoPlay)
}

pub(super) fn course_intermediate_exit_action_for_state(
    failed: bool,
    has_next_chart: bool,
) -> ResultExitAction {
    if failed || !has_next_chart {
        ResultExitAction::FinishCourse
    } else {
        ResultExitAction::AdvanceCourse
    }
}

pub(super) fn should_show_course_stage_result(
    failed: bool,
    has_next_entry: bool,
    has_next_chart: bool,
) -> bool {
    failed || has_next_chart || !has_next_entry
}

pub(super) fn result_skin_signature_for_config(
    skin: &crate::config::profile_config::SkinConfig,
    slot: ResultSkinSlot,
    mut runtime_state: bmz_skin::LuaLoadRuntimeState,
) -> ResultSkinSignature {
    match slot {
        ResultSkinSlot::Normal => {
            apply_skin_settings_to_lua_runtime_state(
                &mut runtime_state,
                &skin.result_offsets,
                skin.numeric(SkinSlot::Result),
            );
            (
                slot,
                skin.result.trim().to_string(),
                skin.result_options.clone(),
                skin.result_files.clone(),
                runtime_state,
            )
        }
        ResultSkinSlot::Course => {
            apply_skin_settings_to_lua_runtime_state(
                &mut runtime_state,
                &skin.course_result_offsets,
                skin.numeric(SkinSlot::CourseResult),
            );
            (
                slot,
                skin.course_result.trim().to_string(),
                skin.course_result_options.clone(),
                skin.course_result_files.clone(),
                runtime_state,
            )
        }
    }
}

pub(super) fn result_lua_runtime_number_values_for_summary(
    summary: &ResultSummary,
    autoplay: bool,
) -> BTreeMap<i32, i32> {
    let mut number_values = BTreeMap::new();
    number_values.extend(
        (243..=249).zip(bmz_render::skin::last_play_datetime_numbers(summary.last_played_at)),
    );
    let value = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    let difference = |current: u32, previous: u32| value(current).saturating_sub(value(previous));
    number_values.insert(71, value(summary.ex_score));
    number_values.insert(74, value(summary.total_notes));
    if let Some(last) = summary.graph.gauge_deaths.last_measure {
        number_values.insert(2302, value(last));
    }
    for (index, point) in summary.graph.gauge_deaths.points.iter().enumerate() {
        if let Some(point) = point {
            number_values.insert(2310 + index as i32, value(point.past_notes));
            number_values.insert(2320 + index as i32, value(point.measure));
        }
    }
    // Resolve judge values, rates and the next-rank sheet just like the Result draw state.
    let (judge_counts, fast_slow_counts) = super::scene_state::result_skin_counts(summary);
    let state = bmz_render::skin::SkinDrawState {
        ex_score: summary.ex_score,
        total_notes: summary.total_notes,
        past_notes: summary.total_notes,
        previous_best_ex_score: summary.previous_best_ex_score,
        lr2_opponent: summary.battle_opponent.clone(),
        target_ex_score: summary
            .target_ex_score
            .filter(|_| summary.skin_attempt.display_rule_index.is_none()),
        result_failed: Some(result_failed_for_skin_ops(summary.clear_type, None)),
        result_bp: Some(summary.bp),
        result_cb: Some(summary.cb),
        autoplay,
        judge_counts,
        fast_slow_counts: Some(fast_slow_counts),
        ..Default::default()
    };
    let target_ids = [108, 121, 122, 123, 128, 135, 136, 151, 153, 157, 158, 271];
    for id in [76, 102, 103, 154, 155, 156, 177, 183, 184]
        .into_iter()
        .chain(80..=89)
        .chain(110..=116)
        .chain(410..=427)
        .chain(target_ids.into_iter().filter(|_| state.target_ex_score.is_some()))
    {
        let number = bmz_render::skin::lua_main_state_number(id, &state);
        number_values.insert(id, number.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
    }
    number_values.insert(101, value(summary.ex_score));
    number_values.insert(171, value(summary.ex_score));
    number_values.insert(107, summary.gauge_value.floor().clamp(0.0, i32::MAX as f32) as i32);
    let previous_best_ex_score = summary.previous_best_ex_score.unwrap_or(0);
    number_values.insert(150, value(previous_best_ex_score));
    number_values.insert(170, value(previous_best_ex_score));
    number_values.insert(152, difference(summary.ex_score, previous_best_ex_score));
    number_values.insert(172, difference(summary.ex_score, previous_best_ex_score));
    number_values.insert(370, summary.clear_type as i32);
    number_values.insert(371, summary.previous_best_clear_type.unwrap_or(ClearType::NoPlay) as i32);
    if let Some((average_timing_ms, _)) = summary.graph.timing_distribution.stats() {
        number_values.insert(374, average_timing_ms as i32);
        number_values.insert(375, (average_timing_ms * 100.0) as i32 % 100);
    }
    if let Some(previous_best_bp) = summary.previous_best_bp {
        number_values.insert(176, value(previous_best_bp));
        if let (Ok(current), Ok(previous)) =
            (i32::try_from(summary.bp), i32::try_from(previous_best_bp))
        {
            number_values.insert(178, current.saturating_sub(previous));
        }
    } else {
        // beatorajaの空ScoreDataはminbp=Integer.MAX_VALUEを持ち、skin ref
        // 176/178ではInteger.MIN_VALUEへ変換される。Luaの`misscount < 0`
        // 判定を保ちつつ、rendererの通常number表示はNoneのまま非表示にする。
        number_values.insert(176, i32::MIN);
        number_values.insert(178, i32::MIN);
    }
    number_values
}

pub(super) fn apply_course_mode_lua_options(
    runtime_state: &mut bmz_skin::LuaLoadRuntimeState,
    stage: Option<CourseStageMarker>,
) {
    runtime_state.option_values.insert(290, true);
    for option in [280, 281, 282, 283, 289] {
        runtime_state.option_values.insert(option, false);
    }
    let option = match stage {
        Some(CourseStageMarker::Stage1) => Some(280),
        Some(CourseStageMarker::Stage2) => Some(281),
        Some(CourseStageMarker::Stage3) => Some(282),
        Some(CourseStageMarker::Stage4) => Some(283),
        Some(CourseStageMarker::Final) => Some(289),
        None => None,
    };
    if let Some(option) = option {
        runtime_state.option_values.insert(option, true);
    }
}

/// LR2 course stage levels (number 250..259). Like LR2, which reads the selected
/// course, stages left unplayed after a FAILED keep their library level.
pub(super) fn course_stage_levels(course: &CourseResultSummary) -> [Option<u16>; 10] {
    std::array::from_fn(|stage| {
        course.stage_charts.get(stage).and_then(|chart| chart.play_level.trim().parse().ok())
    })
}

/// LR2 course options: 580..589 (the course has more than N stages) and
/// 700..745 (stage N's difficulty, 0 = undefined, 1..5 = BEGINNER..INSANE).
fn insert_lr2_course_stage_options(
    runtime_state: &mut bmz_skin::LuaLoadRuntimeState,
    course: &CourseResultSummary,
) {
    for stage in 0..10 {
        runtime_state.option_values.insert(580 + stage as i32, course.total_entries > stage);
    }
    for stage in 0..5 {
        let difficulty = course
            .stage_charts
            .get(stage)
            .map_or(0, |chart| bmz_render::plan::skin_difficulty_code(&chart.difficulty_name));
        for code in 0..=5 {
            runtime_state
                .option_values
                .insert(700 + 10 * stage as i32 + code as i32, difficulty == code);
        }
    }
}

pub(super) fn apply_course_result_lua_load_state(
    runtime_state: &mut bmz_skin::LuaLoadRuntimeState,
    course: &CourseResultSummary,
) {
    for (index, title) in course.course_titles.iter().enumerate() {
        runtime_state.text_values.insert(150 + index as i32, title.clone());
    }
    insert_lr2_course_stage_options(runtime_state, course);
    for (index, level) in course_stage_levels(course).into_iter().enumerate() {
        if let Some(level) = level {
            runtime_state.number_values.insert(250 + index as i32, i32::from(level));
        }
    }
    let course_result = course_result_skin_snapshot(course);
    runtime_state.number_values.insert(
        bmz_render::skin::SKIN_REF_BMZ_COURSE_STAGE_COUNT,
        course_result.stage_count as i32,
    );
    for (index, stage) in course_result.stages.iter().enumerate() {
        let index = index as i32;
        runtime_state.number_values.insert(
            bmz_render::skin::SKIN_REF_BMZ_COURSE_STAGE_EX_BASE + index,
            i32::try_from(stage.ex_score).unwrap_or(i32::MAX),
        );
        runtime_state.number_values.insert(
            bmz_render::skin::SKIN_REF_BMZ_COURSE_STAGE_GAUGE_BASE + index,
            stage.gauge.floor() as i32,
        );
        runtime_state.number_values.insert(
            bmz_render::skin::SKIN_REF_BMZ_COURSE_STAGE_BP_BASE + index,
            i32::try_from(stage.bp).unwrap_or(i32::MAX),
        );
        runtime_state.number_values.insert(
            bmz_render::skin::SKIN_REF_BMZ_COURSE_STAGE_RATE_BASE + index,
            i32::try_from(stage.rate_basis_points).unwrap_or(i32::MAX),
        );
    }

    // WMII stores these values from each intermediate MusicResult in
    // `skin/WMII_FHD/result/courseData.json`, then reads them from CourseResult.
    // Lua filesystem writes are intentionally disabled in BMZ, so expose the
    // equivalent attempt data as an app-owned, read-only virtual file.
    let songs = course
        .entry_summaries
        .iter()
        .enumerate()
        .map(|(index, summary)| {
            let max_ex_score = summary.total_notes.saturating_mul(2);
            let rate = if max_ex_score > 0 {
                f64::from(summary.ex_score) / f64::from(max_ex_score)
            } else {
                0.0
            };
            serde_json::json!({
                "stage": index + 1,
                "score": summary.ex_score,
                "gauge": summary.gauge_value.floor(),
                "miss": summary.bp,
                "rate": rate,
            })
        })
        .collect::<Vec<_>>();
    let course_data = serde_json::json!({ "songs": songs }).to_string();
    runtime_state
        .virtual_io_files
        .insert("skin/WMII_FHD/result/courseData.json".to_string(), course_data);
}

pub(super) fn apply_scoring_rule_lua_load_state(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    primary: bmz_gameplay::rule::RuleMode,
    comparison: Option<bmz_gameplay::rule::RuleMode>,
    result_gauge: Option<i32>,
) {
    use bmz_render::skin::{
        SKIN_OPTION_BMZ_RULE_MODE_BASE, SKIN_OPTION_BMZ_RULE_MODE_LAST, SKIN_REF_BMZ_RULE_MODE,
        STRING_PRIMARY_SCORING_DETAILS, STRING_PRIMARY_SCORING_RULE, scoring_rule_text,
    };
    let displayed = comparison.unwrap_or(primary);
    let index = crate::skin_extension::rule_mode_index(displayed) as i32;
    state.number_values.insert(SKIN_REF_BMZ_RULE_MODE, index);
    state.event_index_values.insert(SKIN_REF_BMZ_RULE_MODE, index);
    state.text_values.insert(SKIN_REF_BMZ_RULE_MODE, displayed.display_name().into());
    for option in SKIN_OPTION_BMZ_RULE_MODE_BASE..=SKIN_OPTION_BMZ_RULE_MODE_LAST {
        let matches = option - SKIN_OPTION_BMZ_RULE_MODE_BASE == index;
        state.option_values.extend([(option, matches), (-option, !matches)]);
    }
    let primary = crate::skin_extension::rule_mode_index(primary);
    let comparison = comparison.map(crate::skin_extension::rule_mode_index);
    for id in STRING_PRIMARY_SCORING_RULE..=STRING_PRIMARY_SCORING_DETAILS {
        state.text_values.insert(id, scoring_rule_text(id, primary, comparison, result_gauge));
    }
}

pub(super) fn apply_result_summary_lua_load_state(
    runtime_state: &mut bmz_skin::LuaLoadRuntimeState,
    summary: &ResultSummary,
    table_primary: &str,
    table_level: &str,
    table_full: &str,
) {
    apply_chart_hashes_lua_load_state(runtime_state, summary.chart_md5, summary.chart_sha256);
    runtime_state.event_index_values.insert(40, summary.gauge_type as i32);
    for (index, point) in summary.graph.gauge_deaths.points.iter().enumerate() {
        runtime_state.option_values.insert(2310 + index as i32, point.is_some());
    }
    apply_local_battle_lua_load_state(
        runtime_state,
        SkinKind::Result,
        summary.battle_opponent.as_ref().and_then(|other| other.local.as_deref()),
        summary.arrange_2p.as_str(),
    );
    if let Some(other) = summary.battle_opponent.as_ref()
        && let Some(player) = other.local.as_deref()
    {
        apply_battle_scratch_options(
            runtime_state,
            player.primary_auto_scratch,
            player.auto_scratch,
        );
    }
    // Asset #IF branches must see the finished chart and score before decoding.
    // Share difficulty conversion and rank boundaries with Result rendering.
    let show_target = summary.skin_attempt.display_rule_index.is_none();
    let result_state = bmz_render::skin::SkinDrawState {
        difficulty: bmz_render::plan::skin_difficulty_code(&summary.difficulty_name),
        ex_score: summary.ex_score,
        total_notes: summary.total_notes,
        target_ex_score: summary.target_ex_score.filter(|_| show_target),
        skin_attempt: summary.skin_attempt,
        previous_best_ex_score: summary.previous_best_ex_score,
        previous_best_max_combo: summary.previous_best_max_combo,
        previous_best_bp: summary.previous_best_bp,
        max_combo: summary.max_combo,
        result_bp: Some(summary.bp),
        result_failed: Some(false),
        lr2_opponent: summary.battle_opponent.clone(),
        ..Default::default()
    };
    for option in (150..=155).chain(300..=308).chain([
        bmz_render::skin::SKIN_OPTION_BMZ_FIRST_PLAY,
        330,
        331,
        332,
        335,
        336,
        352,
        353,
        354,
        bmz_render::skin::SKIN_OPTION_BMZ_LOCAL_BATTLE_WIN,
        bmz_render::skin::SKIN_OPTION_BMZ_LOCAL_BATTLE_LOSE,
        bmz_render::skin::SKIN_OPTION_BMZ_LOCAL_BATTLE_DRAW,
        1330,
        1331,
        1332,
        1335,
        1336,
    ]) {
        runtime_state
            .option_values
            .insert(option, bmz_render::skin::lua_main_state_option(option, &[], &result_state));
    }
    for option in 320..=327 {
        runtime_state.option_values.insert(option, false);
    }
    if (summary.previous_best_ex_score.is_some()
        || summary.battle_opponent.as_ref().and_then(|o| o.local.as_ref()).is_none())
        && let Some(option) = result_best_rank_option_id(
            summary.previous_best_ex_score.unwrap_or(0),
            summary.total_notes,
        )
    {
        runtime_state.option_values.insert(option, true);
    }
    runtime_state.text_values.extend([
        (1, summary.effective_target_name.clone().filter(|_| show_target).unwrap_or_default()),
        (
            3,
            if show_target {
                bmz_render::skin::target_setting_name(&summary.target.as_string())
            } else {
                String::new()
            },
        ),
        (1001, table_primary.to_string()),
        (1002, table_level.to_string()),
        (1003, table_full.to_string()),
    ]);
    apply_chart_text_lua_load_state(
        runtime_state,
        &summary.title,
        &summary.subtitle,
        &summary.genre,
        &summary.artist,
        &summary.subartist,
    );
    apply_judge_rank_lua_load_state(runtime_state, summary.judge_rank);
    apply_chart_bpm_lua_load_state(
        runtime_state,
        summary.initial_bpm,
        result_min_bpm(summary),
        result_max_bpm(summary),
        result_main_bpm(summary),
    );
    runtime_state.event_index_values.insert(
        308,
        i32::try_from(result_long_note_mode_index(summary.long_note_mode)).unwrap_or_default(),
    );
    runtime_state.event_index_values.insert(
        42,
        i32::try_from(bmz_render::skin::select_arrange_index(&summary.arrange)).unwrap_or_default(),
    );
    runtime_state.event_index_values.insert(
        43,
        i32::try_from(bmz_render::skin::select_arrange_index(&summary.arrange_2p))
            .unwrap_or_default(),
    );
    runtime_state.event_index_values.insert(
        344,
        i32::try_from(bmz_render::skin::extended_arrange_index(&summary.arrange))
            .unwrap_or_default(),
    );
    runtime_state.event_index_values.insert(
        345,
        i32::try_from(bmz_render::skin::extended_arrange_index(&summary.arrange_2p))
            .unwrap_or_default(),
    );
    if let Some(other) = summary.battle_opponent.as_ref()
        && let Some(player) = other.local.as_deref()
    {
        apply_battle_score_refs(runtime_state, player, Some([summary.ex_score, other.ex_score]));
    }
}

fn result_best_rank_option_id(ex_score: u32, total_notes: u32) -> Option<i32> {
    let max_score = total_notes.checked_mul(2)?;
    if max_score == 0 {
        return None;
    }
    let score = u64::from(ex_score.min(max_score));
    let max = u64::from(max_score);
    let rank = if score * 9 >= max * 8 {
        0
    } else if score * 9 >= max * 7 {
        1
    } else if score * 9 >= max * 6 {
        2
    } else if score * 9 >= max * 5 {
        3
    } else if score * 9 >= max * 4 {
        4
    } else if score * 9 >= max * 3 {
        5
    } else if score * 9 >= max * 2 {
        6
    } else {
        7
    };
    Some(320 + rank)
}

pub(super) fn result_long_note_mode_index(mode: bmz_chart::model::LongNoteMode) -> usize {
    match mode {
        bmz_chart::model::LongNoteMode::Ln => 0,
        bmz_chart::model::LongNoteMode::Cn => 1,
        bmz_chart::model::LongNoteMode::Hcn => 2,
        bmz_chart::model::LongNoteMode::Hln => 3,
    }
}

pub(super) fn result_ir_skin_name(
    ir_config: &crate::config::profile_config::IrConfig,
) -> Option<&str> {
    let provider = crate::ir::provider_key::primary_provider_config(ir_config)?;
    crate::ir::provider_key::configured_provider_display_name(provider)
}

pub(super) fn lua_runtime_state_for_result(
    table_song: bool,
    ir_name: Option<&str>,
    score_save_enabled: bool,
    autoplay: bool,
    keys: SkinKeyState,
    mut number_values: BTreeMap<i32, i32>,
    lane_scores: [Option<bmz_render::scene::ResultLaneScore>; LANE_COUNT],
    player_name: &str,
) -> bmz_skin::LuaLoadRuntimeState {
    use bmz_render::skin::SkinLaneValue;

    let ir_online = ir_name.is_some();
    let mut option_values = BTreeMap::new();
    option_values.insert(1008, table_song);
    option_values.insert(50, !ir_online);
    option_values.insert(51, ir_online);
    option_values.insert(60, !score_save_enabled);
    option_values.insert(61, score_save_enabled);
    option_values.insert(32, !autoplay);
    option_values.insert(33, autoplay);
    // LR2 Result skins expose their own BGA Size option, which overrides these.
    // Keep the normal layout for skins that hide it with CUSTOMOPTION_ADDITION_SETTING
    // but still select their Result includes from it (e.g. 3R).
    option_values.insert(30, true);
    option_values.insert(31, false);
    // Preload a valid Result asset branch before a finished summary exists.
    // Entry into the actual Result overrides these with the recorded outcome.
    option_values.insert(90, true);
    option_values.insert(91, false);
    let rule = keys.rule_key_mode().raw();
    for option in 160..=164 {
        option_values.insert(option, result_key_mode_option_matches(option, rule));
    }
    extend_bmz_key_mode_lua_state(&mut number_values, &mut option_values, rule);
    let mut text_values = BTreeMap::from([
        (2, player_name.to_string()),
        (1020, ir_name.unwrap_or_default().to_string()),
    ]);
    let count = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    // Keep missing lane IDs at the Lua sentinel. The input board determines
    // the table size even if the skin's key-mode options describe other rules.
    for (lane, score) in
        Lane::ALL.into_iter().zip(lane_scores).take(keys.input_key_mode().pattern_len())
    {
        let rank = SkinLaneValue::Rank.id(lane);
        number_values.extend([
            (SkinLaneValue::Notes.id(lane), score.map_or(i32::MIN, |s| count(s.notes))),
            (rank, score.and_then(|s| s.rank_index()).map_or(i32::MIN, |n| n as i32)),
            (
                SkinLaneValue::Bp.id(lane),
                score.and_then(|s| s.displayed_bp()).map_or(i32::MIN, count),
            ),
        ]);
        if let Some(label) = score.and_then(|s| s.rank_label()) {
            text_values.insert(rank, label.to_string());
        }
        if let Some(rate) = score.and_then(|s| s.ex_rate_label()) {
            text_values.insert(SkinLaneValue::ExRate.id(lane), rate);
        }
    }
    bmz_skin::LuaLoadRuntimeState {
        number_values,
        text_values,
        option_values,
        ..Default::default()
    }
}

pub(super) fn apply_lr2_best_clear_load_options(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    clear: Option<ClearType>,
) {
    let index = [0, 1, 2, 2, 2, 3, 4, 4, 5, 5, 5][clear.unwrap_or(ClearType::NoPlay) as usize];
    for option in 100..=105 {
        state.option_values.insert(option, option - 100 == index);
    }
}

fn apply_chart_text_lua_load_state(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    title: &str,
    subtitle: &str,
    genre: &str,
    artist: &str,
    subartist: &str,
) {
    state.text_values.extend([
        (10, bmz_core::freq::freq_title(title.to_string(), state.freq_semitones)),
        (11, subtitle.to_string()),
        (
            12,
            bmz_core::freq::freq_title(
                bmz_render::skin::full_label(title, subtitle),
                state.freq_semitones,
            ),
        ),
        (13, genre.to_string()),
        (14, artist.to_string()),
        (15, subartist.to_string()),
        (16, bmz_render::skin::full_label(artist, subartist)),
    ]);
}

pub(super) fn apply_judge_rank_lua_load_state(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    judge_rank: Option<i32>,
) {
    for option in 180..=184 {
        state.option_values.insert(option, false);
    }
    state.number_values.insert(400, judge_rank.unwrap_or(i32::MIN));
    if let Some(option) = bmz_render::chart_graph::judge_rank_option_id(judge_rank) {
        state.option_values.insert(option, true);
    }
}

/// Difficulty options 150..155 and play level, by the Decide / Play render rules.
fn apply_chart_difficulty_lua_load_state(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    difficulty_name: &str,
    play_level: &str,
) {
    let draw_state = bmz_render::skin::SkinDrawState {
        difficulty: bmz_render::plan::skin_difficulty_code(difficulty_name),
        play_level: bmz_render::plan::skin_level_number(play_level),
        ..Default::default()
    };
    for option in 150..=155 {
        state
            .option_values
            .insert(option, bmz_render::skin::lua_main_state_option(option, &[], &draw_state));
    }
    state.number_values.insert(
        96,
        bmz_render::skin::lua_main_state_number(96, &draw_state)
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
    );
}

/// beatoraja loads the Play skin with the parsed chart. ModernChic reads the
/// title, difficulty color and LN effect part while loading, and keeps the
/// title it read as the key of its consecutive-play log.
pub(super) fn apply_play_chart_facts_lua_load_state(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    facts: &crate::screens::play_snapshot::PlaySkinChartFacts,
) {
    apply_chart_length_lua_load_state(state, Some(facts.length_ms));
    apply_chart_text_lua_load_state(
        state,
        &facts.title,
        &facts.subtitle,
        &facts.genre,
        &facts.artist,
        &facts.subartist,
    );
    apply_chart_difficulty_lua_load_state(state, &facts.difficulty_name, &facts.play_level);
    apply_judge_rank_lua_load_state(state, facts.judge_rank);
    state.option_values.extend([
        (172, !facts.has_long_notes),
        (173, facts.has_long_notes),
        (176, facts.min_bpm >= facts.max_bpm),
        (177, facts.min_bpm < facts.max_bpm),
    ]);
    apply_chart_bpm_lua_load_state(
        state,
        facts.main_bpm,
        facts.min_bpm,
        facts.max_bpm,
        facts.main_bpm,
    );
}

fn apply_chart_bpm_lua_load_state(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    initial: f64,
    min: f64,
    max: f64,
    main: f64,
) {
    let rate = bmz_core::freq::freq_playback_rate_percent(state.freq_semitones);
    state.number_values.extend(
        [(90, max), (91, min), (92, main), (160, initial)]
            .map(|(id, bpm)| (id, bmz_core::freq::bpm_at_playback_rate(bpm, rate) as i32)),
    );
}

pub(super) fn apply_chart_length_lua_load_state(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    length_ms: Option<i64>,
) {
    let [minute, second] = bmz_render::skin::chart_length_numbers(length_ms);
    state.number_values.extend([(1163, minute), (1164, second)]);
}

pub(super) fn apply_chart_hashes_lua_load_state(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    md5: Option<[u8; 16]>,
    sha256: Option<[u8; 32]>,
) {
    state.text_values.extend([
        (1030, md5.map(|hash| crate::storage::common::hash_to_hex(&hash)).unwrap_or_default()),
        (1031, sha256.map(|hash| crate::storage::common::hash_to_hex(&hash)).unwrap_or_default()),
    ]);
}

pub(super) fn lua_runtime_state_for_play(
    options: &PlayStartOptions,
    previous_best_ex_score: Option<u32>,
    player_name: &str,
    registered: bmz_core::key_mode::SourceKeyMode,
    skin_attempt: bmz_render::snapshot::SkinAttemptState,
) -> bmz_skin::LuaLoadRuntimeState {
    let replay_playback = options.replay_player.is_some();
    let practice_mode = options.session_mode.is_practice();
    let autoplay = !replay_playback
        && !practice_mode
        && (options.session_mode.primary_autoplay() || options.autoplay);
    let score_save_enabled = options.session_mode.score_save_enabled()
        && !autoplay
        && !replay_playback
        && !options.score_save_disabled;
    let option_values = BTreeMap::from([
        (32, !autoplay),
        (33, autoplay),
        (60, !score_save_enabled),
        (61, score_save_enabled),
        (82, !autoplay && !replay_playback),
        (84, replay_playback),
        (1080, practice_mode),
        (bmz_render::skin::SKIN_OPTION_BMZ_FIRST_PLAY, previous_best_ex_score.is_none()),
    ]);
    // beatorajaのPracticePlayerは保存済みベストを読まず、highscoreを0にする。
    // 初回判定optionは実際の保存履歴から独立して保持する。
    let displayed_best = if practice_mode { 0 } else { previous_best_ex_score.unwrap_or(0) };
    let number_values = BTreeMap::from([
        (150, i32::try_from(displayed_best).unwrap_or(i32::MAX)),
        (170, i32::try_from(displayed_best).unwrap_or(i32::MAX)),
    ]);
    let mut runtime_state = bmz_skin::LuaLoadRuntimeState {
        number_values,
        text_values: BTreeMap::from([
            (
                1,
                ResolvedTarget::prepared_chart_name(
                    options.resolved_target.as_ref(),
                    options.target,
                )
                .unwrap_or_default(),
            ),
            (2, player_name.to_string()),
            (3, bmz_render::skin::target_setting_name(&options.target.as_string())),
        ]),
        option_values,
        freq_semitones: options.freq_semitones,
        ..Default::default()
    };
    apply_skin_attempt_lua_load_state(&mut runtime_state, skin_attempt);
    let player = options.local_battle.as_ref().map(|p| {
        let mut local = p.snapshot_for_source(
            registered,
            skin_attempt.keys.modes().map(|modes| modes.input()).unwrap_or_default(),
            options.assist.auto_scratch,
        );
        local.bests[0] = previous_best_ex_score;
        local
    });
    if let Some(player) = &player {
        for id in [11, 15, 317] {
            if let Some(value) = player.skin_number(id) {
                runtime_state.number_values.insert(id, value);
            }
        }
        apply_battle_scratch_options(
            &mut runtime_state,
            options.assist.auto_scratch,
            player.auto_scratch,
        );
    }
    apply_local_battle_lua_load_state(
        &mut runtime_state,
        SkinKind::Play,
        player.as_ref(),
        options.arrange_2p.as_str(),
    );
    runtime_state
}

// LR2 can conditionally load images with #IF before the first draw-time op.
fn apply_battle_scratch_options(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    left: bool,
    right: bool,
) {
    state.option_values.extend([(54, !left), (55, left), (56, !right), (57, right)]);
}

pub(super) fn apply_battle_score_refs(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    player: &bmz_render::snapshot::LocalBattleSnapshot,
    scores: Option<[u32; 2]>,
) {
    let host = state.text_values.get(&2).cloned().unwrap_or_default();
    for id in [1, 3, 20742] {
        state.text_values.insert(id, player.name.clone());
    }
    state.text_values.insert(20743, host.clone());
    for side in 0..2 {
        state.text_values.insert(20748 + side as i32, player.comparison_line(side, &host, scores));
    }
    for id in (20740..=20747).chain([150, 170, 121, 151, 271, 152, 172, 108, 128, 153]) {
        let value = player.score_number(id, scores).unwrap_or(i64::from(i32::MIN));
        state
            .number_values
            .insert(id, value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
    }
}

pub(super) fn apply_local_battle_lua_load_state(
    state: &mut bmz_skin::LuaLoadRuntimeState,
    kind: SkinKind,
    player: Option<&bmz_render::snapshot::LocalBattleSnapshot>,
    arrange: &str,
) {
    use bmz_render::skin::*;
    state.option_values.insert(SKIN_OPTION_BMZ_LOCAL_BATTLE, player.is_some());
    state.option_values.insert(SKIN_OPTION_BMZ_PLAYER2_GUEST, player.is_some_and(|p| p.guest));
    state
        .text_values
        .insert(SKIN_TEXT_BMZ_PLAYER2_NAME, player.map(|p| p.name.clone()).unwrap_or_default());
    let Some(player) = player else {
        return;
    };
    state.option_values.extend([
        (SKIN_OPTION_BMZ_LOCAL_BATTLE_FAILED_1P, player.primary_failed),
        (SKIN_OPTION_BMZ_LOCAL_BATTLE_FAILED_2P, player.failed),
        (SKIN_OPTION_BMZ_LOCAL_BATTLE_ABORTED, player.aborted),
        (SKIN_OPTION_BMZ_LOCAL_BATTLE_AUTO_SCRATCH_1P, player.primary_auto_scratch),
        (SKIN_OPTION_BMZ_LOCAL_BATTLE_AUTO_SCRATCH_2P, player.auto_scratch),
    ]);
    if kind != SkinKind::Result {
        apply_battle_score_refs(state, player, (kind == SkinKind::Play).then_some([0; 2]));
    }
    // The default Select skin reads the target score at 41, even in battle.
    let index41 = if kind == SkinKind::Select { 0 } else { player.gauge_type };
    state
        .event_index_values
        .extend([(41, index41), (51, player.skin_number(20714).unwrap_or_default())]);
    for id in (SKIN_REF_BMZ_PLAYER2_BASE..=SKIN_REF_BMZ_PLAYER2_LAST)
        .chain([3310, 3311, 3312, 3313, 3314, 3316, 43, 345])
    {
        let value = match id {
            43 => select_arrange_index(arrange) as i32,
            345 => extended_arrange_index(arrange) as i32,
            _ => player.skin_number(id).unwrap_or_default(),
        };
        if let Some(label) = player.skin_text(id) {
            state.text_values.insert(id, label);
        }
        state.number_values.insert(id, value);
        state.event_index_values.insert(id, value);
    }
}

// Select and Decide also read the session mode, but keep their own key
// conversion buttons and must not receive Play's GHOST options.
pub(super) fn apply_session_mode_lua_load_state(
    runtime_state: &mut bmz_skin::LuaLoadRuntimeState,
    session_mode_index: Option<usize>,
) {
    use bmz_render::skin::{SKIN_REF_BMZ_SELECT_SESSION_MODE, SKIN_REF_BMZ_SESSION_MODE};
    let Some(mode) = session_mode_index.and_then(|v| i32::try_from(v).ok()) else { return };
    // Ref 1970 has five cells in existing skins. Ref 20702 adds LOCAL BATTLE.
    for (id, value) in [
        (SKIN_REF_BMZ_SELECT_SESSION_MODE, if mode == 5 { 0 } else { mode }),
        (SKIN_REF_BMZ_SESSION_MODE, mode),
    ] {
        runtime_state.number_values.insert(id, value);
        runtime_state.event_index_values.insert(id, value);
    }
}

pub(super) fn apply_skin_attempt_lua_load_state(
    runtime_state: &mut bmz_skin::LuaLoadRuntimeState,
    attempt: bmz_render::snapshot::SkinAttemptState,
) {
    use bmz_render::skin::*;
    use bmz_render::snapshot::{
        SKIN_SOURCE_LN_DEFINED_CN_BIT, SKIN_SOURCE_LN_DEFINED_HCN_BIT,
        SKIN_SOURCE_LN_DEFINED_LN_BIT, SKIN_SOURCE_LN_UNDEFINED_BIT,
    };
    runtime_state.event_index_values.insert(71, i32::from(attempt.ghost_display));
    for id in 34..=37 {
        runtime_state.option_values.insert(id, id == 34 + i32::from(attempt.ghost_display));
    }
    runtime_state
        .option_values
        .insert(SKIN_OPTION_BMZ_BEST_SCORE_OPTIONS_AVAILABLE, attempt.best_score_options.is_some());
    for ref_id in SKIN_REF_BMZ_BEST_SCORE_ARRANGE_1P..=SKIN_REF_BMZ_BEST_SCORE_DOUBLE_OPTION {
        let index = attempt
            .best_score_options
            .and_then(|options| options.index(ref_id))
            .map_or(-1, |index| index as i32);
        runtime_state.number_values.insert(ref_id, index);
        runtime_state.event_index_values.insert(ref_id, index);
        runtime_state.text_values.insert(
            ref_id,
            attempt
                .best_score_options
                .map(|options| options.label(ref_id).to_string())
                .unwrap_or_default(),
        );
    }

    apply_attempt_key_lua_load_state(runtime_state, attempt);

    if let Some(bits) = attempt.source_ln_profile_bits {
        runtime_state.number_values.insert(SKIN_REF_BMZ_SOURCE_LN_PROFILE, i32::from(bits));
        runtime_state.event_index_values.insert(SKIN_REF_BMZ_SOURCE_LN_PROFILE, i32::from(bits));
        runtime_state
            .option_values
            .insert(SKIN_OPTION_BMZ_SOURCE_LN_UNDEFINED, bits & SKIN_SOURCE_LN_UNDEFINED_BIT != 0);
        runtime_state.option_values.insert(
            SKIN_OPTION_BMZ_SOURCE_LN_DEFINED_LN,
            bits & SKIN_SOURCE_LN_DEFINED_LN_BIT != 0,
        );
        runtime_state.option_values.insert(
            SKIN_OPTION_BMZ_SOURCE_LN_DEFINED_CN,
            bits & SKIN_SOURCE_LN_DEFINED_CN_BIT != 0,
        );
        runtime_state.option_values.insert(
            SKIN_OPTION_BMZ_SOURCE_LN_DEFINED_HCN,
            bits & SKIN_SOURCE_LN_DEFINED_HCN_BIT != 0,
        );
        runtime_state.option_values.insert(SKIN_OPTION_BMZ_SOURCE_LN_MIXED, bits.count_ones() > 1);
        runtime_state.option_values.insert(SKIN_OPTION_BMZ_SOURCE_LN_PROFILE_AVAILABLE, true);
    }

    apply_session_mode_lua_load_state(runtime_state, attempt.session_mode_index);
    for (ref_id, value) in [
        (55, attempt.hsfix_index),
        (78, attempt.gauge_auto_shift_index),
        (308, attempt.ln_mode_index),
        (340, attempt.judge_algorithm_index),
        (341, attempt.bottom_shiftable_gauge_index),
    ] {
        if let Some(value) = value.and_then(|value| i32::try_from(value).ok()) {
            runtime_state.number_values.insert(ref_id, value);
            runtime_state.event_index_values.insert(ref_id, value);
        }
    }
    if let Some(has_bga) = attempt.has_bga {
        runtime_state.option_values.insert(170, !has_bga);
        runtime_state.option_values.insert(171, has_bga);
    }
    if let Some(has_random) = attempt.has_random_sequence {
        runtime_state.option_values.insert(178, !has_random);
        runtime_state.option_values.insert(179, has_random);
    }
}

/// Decide shares the attempt's key refs without inheriting Play-only options.
pub(super) fn apply_attempt_key_lua_load_state(
    runtime_state: &mut bmz_skin::LuaLoadRuntimeState,
    attempt: bmz_render::snapshot::SkinAttemptState,
) {
    use bmz_render::skin::*;
    if let Some(mode) = attempt.keys.effective_key_mode() {
        runtime_state.event_index_values.insert(SKIN_REF_BMZ_KEY_MODE, bmz_key_mode_number(mode));
        extend_bmz_key_mode_lua_state(
            &mut runtime_state.number_values,
            &mut runtime_state.option_values,
            mode,
        );
    }
    if let Some(source) = attempt.keys.source_key_mode() {
        let mode = source.raw();
        let value = bmz_key_mode_number(mode);
        runtime_state.number_values.insert(SKIN_REF_BMZ_SOURCE_KEY_MODE, value);
        runtime_state.event_index_values.insert(SKIN_REF_BMZ_SOURCE_KEY_MODE, value);
        runtime_state.option_values.extend([
            (bmz_render::skin::SKIN_OPTION_BMZ_SOURCE_KEY_MODE_24K, mode == KeyMode::K24),
            (bmz_render::skin::SKIN_OPTION_BMZ_SOURCE_KEY_MODE_48K, mode == KeyMode::K48),
        ]);
        for option in SKIN_OPTION_BMZ_SOURCE_KEY_MODE_BASE..=SKIN_OPTION_BMZ_SOURCE_KEY_MODE_LAST {
            let effective_option =
                SKIN_OPTION_BMZ_KEY_MODE_BASE + option - SKIN_OPTION_BMZ_SOURCE_KEY_MODE_BASE;
            runtime_state
                .option_values
                .insert(option, bmz_key_mode_option_matches(effective_option, mode));
        }
    }
    runtime_state.option_values.insert(SKIN_OPTION_BMZ_SEVEN_TO_SIX, attempt.keys.seven_to_six());
    runtime_state
        .option_values
        .insert(SKIN_OPTION_BMZ_SEVEN_TO_EIGHT, attempt.keys.seven_to_eight());

    if let Some(index) = attempt.keys.double_option_index() {
        runtime_state.event_index_values.insert(54, index as i32);
        runtime_state.number_values.insert(54, index as i32);
    }
    let buttons = attempt.keys.buttons();
    runtime_state.event_index_values.insert(355, i32::from(buttons.index));
    runtime_state.event_index_values.insert(356, i32::from(buttons.auto_scratch));
    for (ref_id, value) in
        [(360, i32::from(buttons.pattern)), (361, i32::from(buttons.scratch_type))]
    {
        runtime_state.number_values.insert(ref_id, value);
        runtime_state.event_index_values.insert(ref_id, value);
    }
}

/// Selected-chart values that Decide skins read while loading.
///
/// beatoraja loads the Decide skin with the selected song, so skins such as
/// ModernChic and mz-select pick difficulty colors and labels at load time.
/// The difficulty options and play level use the Decide plan's render-time
/// rules; the table texts are the snapshot's 1001..1003 values. Loads without
/// a chart (startup, a skin-panel reload on a folder) pass an empty snapshot:
/// option 150 (undefined difficulty), level 0 and empty table texts, so
/// ModernChic's load-time color lookup does not index nil.
pub(super) fn apply_decide_chart_lua_load_state(
    runtime_state: &mut bmz_skin::LuaLoadRuntimeState,
    snapshot: &RenderSnapshot,
) {
    apply_chart_hashes_lua_load_state(runtime_state, snapshot.chart_md5, snapshot.chart_sha256);
    apply_judge_rank_lua_load_state(runtime_state, snapshot.judge_rank);
    apply_chart_difficulty_lua_load_state(
        runtime_state,
        &snapshot.difficulty_name,
        &snapshot.play_level,
    );
    let duration_ms = snapshot.note_display_duration_ms;
    if duration_ms > 0 {
        runtime_state.number_values.extend([
            (312, duration_ms),
            (313, bmz_render::skin::duration_to_green_number_ms(duration_ms)),
        ]);
    }
    // Without these, a skin that concatenates the table text at load would
    // embed the unresolved text-ref sentinel instead of the table label.
    runtime_state.text_values.extend([
        (1, snapshot.effective_target_name.clone().unwrap_or_default()),
        (1001, snapshot.table_text_primary.clone()),
        (1002, snapshot.table_text_secondary.clone()),
        (1003, snapshot.table_text_fallback.clone()),
    ]);
}

/// Profile-wide player statistics refs that frontend skins read while loading.
const PLAYER_STATS_LUA_LOAD_REFS: [i32; 12] = [17, 18, 19, 30, 31, 32, 33, 34, 35, 36, 37, 333];

/// beatoraja keeps the player data loaded for every scene, so skins such as
/// mz-select's player rank panel compute exp and rank from the play time,
/// play/clear counts and judge totals at load time. The values use the
/// render-time rules of the same refs.
pub(super) fn apply_player_stats_lua_load_state(
    runtime_state: &mut bmz_skin::LuaLoadRuntimeState,
    player_stats: &PlayerStatsSnapshot,
) {
    let state = bmz_render::skin::SkinDrawState {
        player_stats: player_stats.clone(),
        ..Default::default()
    };
    for ref_id in PLAYER_STATS_LUA_LOAD_REFS {
        runtime_state.number_values.insert(
            ref_id,
            bmz_render::skin::lua_main_state_number(ref_id, &state)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        );
    }
}

#[cfg(test)]
pub(super) fn lua_runtime_state_for_frontend(
    player_name: &str,
    ir_name: Option<&str>,
) -> bmz_skin::LuaLoadRuntimeState {
    lua_runtime_state_for_frontend_last_play(player_name, ir_name, None)
}

pub(super) fn lua_runtime_state_for_frontend_last_play(
    player_name: &str,
    ir_name: Option<&str>,
    last_played_at: Option<i64>,
) -> bmz_skin::LuaLoadRuntimeState {
    bmz_skin::LuaLoadRuntimeState {
        number_values: (243..=249)
            .zip(bmz_render::skin::last_play_datetime_numbers(last_played_at))
            .collect(),
        text_values: BTreeMap::from([
            (2, player_name.to_string()),
            (1020, ir_name.unwrap_or_default().to_string()),
        ]),
        option_values: BTreeMap::from([(50, ir_name.is_none()), (51, ir_name.is_some())]),
        ..bmz_skin::LuaLoadRuntimeState::default()
    }
}

pub(super) fn result_key_mode_option_matches(option: i32, key_mode: KeyMode) -> bool {
    match option {
        160 => matches!(key_mode, KeyMode::K7 | KeyMode::K8),
        161 => key_mode == KeyMode::K5,
        162 => key_mode == KeyMode::K14,
        163 => key_mode == KeyMode::K10,
        164 => key_mode == KeyMode::K9,
        1160 => key_mode == KeyMode::K24,
        1161 => key_mode == KeyMode::K48,
        _ => false,
    }
}

pub(super) fn extend_bmz_key_mode_lua_state(
    number_values: &mut BTreeMap<i32, i32>,
    option_values: &mut BTreeMap<i32, bool>,
    key_mode: KeyMode,
) {
    number_values.insert(SKIN_REF_BMZ_KEY_MODE, bmz_key_mode_number(key_mode));
    number_values.insert(SKIN_REF_BMZ_ACTIVE_LANE_COUNT, key_mode.lane_count() as i32);
    option_values.extend([
        (1160, key_mode == KeyMode::K24),
        (1161, key_mode == KeyMode::K48),
        (bmz_render::skin::SKIN_OPTION_BMZ_KEY_MODE_24K, key_mode == KeyMode::K24),
        (bmz_render::skin::SKIN_OPTION_BMZ_KEY_MODE_48K, key_mode == KeyMode::K48),
    ]);
    for option in SKIN_OPTION_BMZ_KEY_MODE_BASE
        ..SKIN_OPTION_BMZ_KEY_MODE_BASE + SKIN_OPTION_BMZ_KEY_MODE_COUNT as i32
    {
        option_values.insert(option, bmz_key_mode_option_matches(option, key_mode));
    }
    for option in
        [SKIN_OPTION_BMZ_NO_SCRATCH, SKIN_OPTION_BMZ_SINGLE_PLAY, SKIN_OPTION_BMZ_DOUBLE_PLAY]
    {
        option_values.insert(option, bmz_key_mode_option_matches(option, key_mode));
    }
}

pub(super) fn bmz_key_mode_number(key_mode: KeyMode) -> i32 {
    match key_mode {
        KeyMode::K4 => 4,
        KeyMode::K5 => 5,
        KeyMode::K6 => 6,
        KeyMode::K7 => 7,
        KeyMode::K8 => 8,
        KeyMode::K9 => 9,
        KeyMode::K10 => 10,
        KeyMode::K14 => 14,
        KeyMode::K24 => 24,
        KeyMode::K48 => 48,
    }
}

pub(super) fn bmz_key_mode_option_matches(option: i32, key_mode: KeyMode) -> bool {
    match option - SKIN_OPTION_BMZ_KEY_MODE_BASE {
        0 => key_mode == KeyMode::K4,
        1 => key_mode == KeyMode::K5,
        2 => key_mode == KeyMode::K6,
        3 => key_mode == KeyMode::K7,
        4 => key_mode == KeyMode::K8,
        5 => key_mode == KeyMode::K9,
        6 => key_mode == KeyMode::K10,
        7 => key_mode == KeyMode::K14,
        _ if option == SKIN_OPTION_BMZ_NO_SCRATCH => {
            matches!(key_mode, KeyMode::K4 | KeyMode::K6 | KeyMode::K8 | KeyMode::K9)
        }
        _ if option == SKIN_OPTION_BMZ_SINGLE_PLAY => {
            matches!(key_mode, KeyMode::K5 | KeyMode::K7 | KeyMode::K24)
        }
        _ if option == SKIN_OPTION_BMZ_DOUBLE_PLAY => key_mode.is_double(),
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResultLaneAction {
    Confirm,
    RetryDifferent,
    RetrySame,
    Graph,
    Ignore,
}

impl ResultLaneAction {
    /// 24K / 48K はプレイに使った割り当てを優先する。ホイールが選曲側の
    /// 操作に重なっても、リザルトの決定やリトライには使わない。
    pub(super) fn keyboard(play: &ResolvedControl) -> Option<Self> {
        let resolved = play.lane().filter(|lane| lane.mode.is_keyboard())?;
        Some(match resolved.lane.keyboard_pitch() {
            Some(1) => Self::RetryDifferent,
            Some(2) => Self::Graph,
            Some(3) => Self::RetrySame,
            Some(_) => Self::Confirm,
            None => Self::Ignore,
        })
    }

    pub(super) fn from_scene(control: &ResolvedControl) -> Self {
        match control.ui_lane() {
            Some(Lane::Key5) => Self::RetryDifferent,
            Some(Lane::Key7) => Self::RetrySame,
            Some(Lane::Key6) => Self::Graph,
            Some(lane) if lane_starts_result_exit(lane) => Self::Confirm,
            _ => Self::Ignore,
        }
    }

    pub(super) fn starts_exit(self) -> bool {
        matches!(self, Self::Confirm | Self::RetryDifferent | Self::RetrySame)
    }
}

/// 単曲・コースとも奇数鍵だけで退出を開始する。比較結果がなくてもKey4は退出に使わない。
pub(super) fn lane_starts_result_exit(lane: Lane) -> bool {
    matches!(lane, Lane::Key1 | Lane::Key3 | Lane::Key5 | Lane::Key7)
}

pub(super) fn lane_skips_result_exit(lane: Lane) -> bool {
    matches!(
        lane,
        Lane::Key1
            | Lane::Key3
            | Lane::Key5
            | Lane::Key7
            | Lane::Key8
            | Lane::Key10
            | Lane::Key12
            | Lane::Key14
    )
}

pub(super) fn retry_preload_kind(mode: ResultRetryMode, reusable_chart: bool) -> RetryPreloadKind {
    match mode {
        ResultRetryMode::SameArrange if reusable_chart => {
            RetryPreloadKind::CachedChartWithFreshAudio
        }
        ResultRetryMode::SameArrange | ResultRetryMode::DifferentArrange => {
            RetryPreloadKind::ReimportedChartWithFreshAudio
        }
    }
}

/// フェードアウト終了時の Key5/Key7 押下状態から遷移を決める。
/// beatoraja 準拠: Key5=別配置 (REPLAY_DIFFERENT)、Key7=同配置 (REPLAY_SAME)。
/// - Key7 押下 (両押し含む) → 同配置 (SameArrange)
/// - Key5 のみ押下 → 別配置 (DifferentArrange)
/// - どちらも非押下 → None (選曲へ戻る)
///
/// beatoraja は両押し時に index の若い Key5 (DIFFERENT) を優先するが、
/// 本実装はユーザー仕様として両押しを SameArrange とする。
pub(super) fn result_action_for_held_lanes(
    key5_held: bool,
    key7_held: bool,
) -> Option<ResultRetryMode> {
    match (key5_held, key7_held) {
        (_, true) => Some(ResultRetryMode::SameArrange),
        (true, false) => Some(ResultRetryMode::DifferentArrange),
        (false, false) => None,
    }
}
pub(super) fn apply_result_ir_lua_load_numbers(
    runtime: &mut bmz_skin::LuaLoadRuntimeState,
    ir: bmz_render::scene::ResultIrSnapshot,
) {
    let state = bmz_render::skin::SkinDrawState { ir_ranking: ir, ..Default::default() };
    for id in [179, 180, 181, 182, 200].into_iter().chain(380..400) {
        let value = bmz_render::skin::lua_main_state_number(id, &state)
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        runtime.number_values.insert(id, value);
    }
}
