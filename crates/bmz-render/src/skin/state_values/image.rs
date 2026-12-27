use super::*;

pub(super) fn skin_image_texture_region(
    image: &SkinImageDef,
    source_size: SkinImageSize,
    elapsed_ms: i32,
) -> Option<TextureRegion> {
    skin_image_texture_region_with_elapsed(
        image,
        source_size,
        elapsed_ms,
        None,
        (image.x, image.y, image.w, image.h),
    )
}

pub(super) fn pre_ready_lane_cover_value_destination(
    destination: &SkinDestinationDef,
    value: &SkinValueDef,
    state: &SkinDrawState,
) -> bool {
    destination.timer == Some(40)
        && state.ready_timer_ms.is_none()
        && state.lane_cover_changing
        && destination.op.contains(&270)
        && skin_value_is_lane_cover_number(value)
}

pub(super) fn skin_value_is_lane_cover_number(value: &SkinValueDef) -> bool {
    matches!(value.ref_id, 14 | 312 | 313 | 1312..=1327)
        || skin_expr_references_lane_cover_number(&value.expr)
        || skin_expr_references_lane_cover_number(&value.value_expr)
}

pub(super) fn skin_expr_references_lane_cover_number(expr: &str) -> bool {
    ["number(14)", "number(312)", "number(313)"].iter().any(|needle| expr.contains(needle))
        || (1312..=1327).any(|ref_id| expr.contains(&format!("number({ref_id})")))
}

pub(super) fn skin_image_pixel_rect(image: &SkinImageDef) -> (i32, i32, i32, i32) {
    (image.x, image.y, image.w, image.h)
}

/// `image.ref_id` が指定されている場合、`SkinDrawState` から ref 値を引いて
/// 行インデックス（divy 方向）として使う。divx 方向は cycle 経過時間でアニメ。
/// ref 未指定なら従来通り全フレームを cycle で順次再生する。
pub(super) fn skin_image_texture_region_for_state(
    image: &SkinImageDef,
    source_size: SkinImageSize,
    state: &SkinDrawState,
    pixel_rect: (i32, i32, i32, i32),
) -> Option<TextureRegion> {
    // beatoraja の SkinImage は destination timer を座標補間だけに使い、
    // source image の cycle は scene 全体の時刻または image.timer で進める。
    // image.timer が off の間も画像自体は隠さず、先頭フレームを表示する。
    let elapsed_ms = skin_timer_elapsed_ms(image.timer, state).unwrap_or(0);
    skin_image_texture_region_with_elapsed(image, source_size, elapsed_ms, Some(state), pixel_rect)
}

pub(super) fn skin_image_texture_region_for_destination(
    image: &SkinImageDef,
    destination: &SkinDestinationDef,
    source_size: SkinImageSize,
    state: &SkinDrawState,
    pixel_rect: (i32, i32, i32, i32),
) -> Option<TextureRegion> {
    if !destination.lr2_timing {
        return skin_image_texture_region_for_state(image, source_size, state, pixel_rect);
    }
    let elapsed = lr2_source_elapsed(image.timer, destination, state);
    skin_image_texture_region_with_elapsed(image, source_size, elapsed, Some(state), pixel_rect)
}

pub(super) fn lr2_source_elapsed(
    timer: Option<i32>,
    destination: &SkinDestinationDef,
    state: &SkinDrawState,
) -> i32 {
    let elapsed = skin_timer_elapsed_ms(timer, state).unwrap_or(0);
    let start = if timer.unwrap_or(0) == destination.timer.unwrap_or(0) {
        // LR2 destination rows are unconditional after CSV preprocessing.
        destination_animation_frames(&destination.dst, &[])
            .next()
            .and_then(|frame| frame.time)
            .unwrap_or(0)
    } else {
        0
    };
    elapsed.saturating_sub(start).max(0)
}

fn skin_image_texture_region_with_elapsed(
    image: &SkinImageDef,
    source_size: SkinImageSize,
    elapsed_ms: i32,
    state: Option<&SkinDrawState>,
    pixel_rect: (i32, i32, i32, i32),
) -> Option<TextureRegion> {
    let source_width = source_size.width.max(1.0);
    let source_height = source_size.height.max(1.0);
    let (px, py, pw, ph) =
        resolve_beatoraja_image_pixel_rect(pixel_rect, source_width, source_height);
    let divx = image.divx.max(1);
    let divy = image.divy.max(1);
    let frame_count = divx * divy;
    // Qwilight atlases store each distinct image once; logical frames map to cells.
    let cells = &image.qwilight_frame_cells;
    let logical_frames = if cells.is_empty() { frame_count } else { cells.len() as i32 };

    // ref_id / act が指定されている画像は「状態値 = 行」「cycle = 列のサブアニメ」と解釈する。
    // 値が解決できない場合 (state 未提供 or 値 None) は行 0 にフォールバックし、
    // 全フレームを順次再生する cycle モードへは落とさない（高速点滅を防ぐため）。
    let frame_index = if image.lr2_button {
        let index = state
            .and_then(|s| {
                if image.ref_id != 0 {
                    skin_image_ref_number(image.ref_id, s)
                } else {
                    image.act.map(|id| i64::from(skin_state_event_index(id, s)))
                }
            })
            .unwrap_or(0);
        index.clamp(0, i64::from(frame_count - 1)) as i32
    } else if image.ref_id != 0 || image.act.is_some_and(|id| lua_act_callback_id(id).is_none()) {
        // A Lua `act` only handles clicks; it does not select the image row.
        let row = state
            .and_then(|s| {
                if image.ref_id != 0 {
                    skin_image_ref_number(image.ref_id, s)
                } else {
                    image.act.map(|event_id| skin_state_event_index(event_id, s) as i64)
                }
            })
            .unwrap_or(0);
        let max_row = if image.len > 0 { image.len.min(divy) } else { divy };
        let row = row.clamp(0, (max_row - 1).max(0) as i64) as i32;
        let col = if image.cycle > 0 && divx > 1 {
            (elapsed_ms.rem_euclid(image.cycle) * divx / image.cycle).min(divx - 1)
        } else {
            0
        };
        row * divx + col
    } else if let Some(animation) =
        image.qwilight_animation.as_ref().filter(|a| a.sources.is_empty())
    {
        crate::skin::qwilight_animation::image_frame(image, animation, state, elapsed_ms)
            .min(logical_frames as usize - 1) as i32
    } else if image.cycle > 0 && logical_frames > 1 {
        skin_source_image_animation_frame_index(i64::from(logical_frames), image.cycle, elapsed_ms)
            as i32
    } else {
        0
    };
    let frame_index = cells
        .get(frame_index as usize)
        .map_or(frame_index, |cell| i32::from(*cell))
        .min(frame_count - 1);

    let source_column = frame_index % divx;
    let source_row = frame_index / divx;
    if image.lr2_clip {
        let width = pw / divx;
        let height = ph / divy;
        return lr2_cell_texture_region(
            (
                px.saturating_add(width * source_column),
                py.saturating_add(height * source_row),
                width,
                height,
            ),
            source_size,
        );
    }
    Some(skin_image_texture_region_for_pixel_bounds(
        px as f32 + pw as f32 / divx as f32 * source_column as f32,
        py as f32 + ph as f32 / divy as f32 * source_row as f32,
        pw as f32 / divx as f32,
        ph as f32 / divy as f32,
        source_width,
        source_height,
    ))
}

/// beatoraja `SkinSourceImage` が `timer/cycle` から選ぶ画像配列 index。
pub(super) fn skin_source_image_animation_frame_index(
    frame_count: i64,
    cycle: i32,
    elapsed_ms: i32,
) -> i64 {
    if cycle <= 0 || frame_count <= 1 {
        return 0;
    }
    let elapsed_in_cycle = i64::from(elapsed_ms.rem_euclid(cycle));
    elapsed_in_cycle
        .saturating_mul(frame_count)
        .checked_div(i64::from(cycle))
        .unwrap_or(0)
        .clamp(0, frame_count - 1)
}

pub(super) fn skin_image_texture_region_for_pixel_bounds(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    source_width: f32,
    source_height: f32,
) -> TextureRegion {
    TextureRegion {
        x: x / source_width,
        y: y / source_height,
        width: width / source_width,
        height: height / source_height,
    }
}

/// LR2 clips each cell after splitting the source rectangle. A cell entirely
/// outside the texture takes up its usual time in the cycle without drawing.
pub(super) fn lr2_cell_texture_region(
    pixel_rect: (i32, i32, i32, i32),
    source_size: SkinImageSize,
) -> Option<TextureRegion> {
    let source_width = source_size.width.max(1.0);
    let source_height = source_size.height.max(1.0);
    let (x, y, w, h) = resolve_skin_image_pixel_rect(pixel_rect, source_width, source_height);
    (w > 0 && h > 0).then(|| {
        skin_image_texture_region_for_pixel_bounds(
            x as f32,
            y as f32,
            w as f32,
            h as f32,
            source_width,
            source_height,
        )
    })
}

pub(super) fn skin_image_ref_number(ref_id: i32, state: &SkinDrawState) -> Option<i64> {
    skin_image_index_number(ref_id, state)
}

pub(super) fn arrange_ref_index(state: &SkinDrawState) -> usize {
    if state.result_failed.is_some() {
        state.result_arrange_index
    } else {
        state.select_arrange_index
    }
}

pub(super) fn arrange_2p_ref_index(state: &SkinDrawState) -> usize {
    if state.result_failed.is_some() {
        state.result_arrange_2p_index
    } else {
        state.select_arrange_2p_index
    }
}

pub(super) fn extended_arrange_ref_index(state: &SkinDrawState) -> usize {
    if state.result_failed.is_some() {
        state.result_extended_arrange_index
    } else {
        state.select_extended_arrange_index
    }
}

pub(super) fn extended_arrange_2p_ref_index(state: &SkinDrawState) -> usize {
    if state.result_failed.is_some() {
        state.result_extended_arrange_2p_index
    } else {
        state.select_extended_arrange_2p_index
    }
}

pub(super) fn random_lane_ref_slot(ref_id: i32) -> Option<usize> {
    match ref_id {
        450..=466 | 469 => Some((ref_id - SKIN_RANDOM_LANE_REF_BASE) as usize),
        _ => None,
    }
}

pub(super) fn skin_random_lane_ref_number(ref_id: i32, state: &SkinDrawState) -> Option<i64> {
    let slot = random_lane_ref_slot(ref_id)?;
    Some(state.random_lane_refs[slot] as i64)
}

pub(super) fn resolve_skin_image_pixel_rect(
    pixel_rect: (i32, i32, i32, i32),
    source_width: f32,
    source_height: f32,
) -> (i32, i32, i32, i32) {
    let (px, py, pw, ph) = pixel_rect;
    let source_width = source_width.round().max(0.0) as i32;
    let source_height = source_height.round().max(0.0) as i32;
    let resolved_x = px.clamp(0, source_width);
    let resolved_y = py.clamp(0, source_height);
    let requested_w = if pw < 0 { source_width.saturating_sub(px).max(0) } else { pw.max(0) };
    let requested_h = if ph < 0 { source_height.saturating_sub(py).max(0) } else { ph.max(0) };
    let rect_end_x = px.saturating_add(requested_w).clamp(0, source_width);
    let rect_end_y = py.saturating_add(requested_h).clamp(0, source_height);
    let resolved_w = rect_end_x.saturating_sub(resolved_x);
    let resolved_h = rect_end_y.saturating_sub(resolved_y);
    (resolved_x, resolved_y, resolved_w, resolved_h)
}

/// beatoraja's `TextureRegion` keeps the requested rectangle even past the
/// image; the part outside samples the image's edge pixels (libGDX's default
/// ClampToEdge, as the renderer's sampler). ModernChic's option panel slides a
/// 240 px window down to 204 px below its 3000 px sheet, leaving a
/// transparent edge; clipping and stretching it instead lit six list rows.
/// A negative size keeps the remaining extent, as [`resolve_skin_image_pixel_rect`].
pub(super) fn resolve_beatoraja_image_pixel_rect(
    pixel_rect: (i32, i32, i32, i32),
    source_width: f32,
    source_height: f32,
) -> (i32, i32, i32, i32) {
    let (px, py, pw, ph) = pixel_rect;
    let source_width = source_width.round().max(0.0) as i32;
    let source_height = source_height.round().max(0.0) as i32;
    let width = if pw < 0 { source_width.saturating_sub(px).max(0) } else { pw };
    let height = if ph < 0 { source_height.saturating_sub(py).max(0) } else { ph };
    (px, py, width, height)
}

pub(super) fn gauge_after_dot(gauge: f32) -> u32 {
    if gauge > 0.0 && gauge < 0.1 { 1 } else { ((gauge.max(0.0) * 10.0) as u32) % 10 }
}

pub(super) fn timing_afterdot(value: f32) -> i64 {
    let afterdot = ((value.abs() * 100.0) as i64) % 100;
    if value < 0.0 { -afterdot } else { afterdot }
}

pub(super) fn decimal_afterdot(value: f32) -> i64 {
    ((value.abs() * 100.0) as i64) % 100
}

pub(super) fn select_chart_normal_notes(state: &SkinDrawState) -> u32 {
    if state.select_chart_normal_notes > 0
        || state.select_chart_long_notes > 0
        || state.select_chart_scratch_notes > 0
        || state.select_chart_long_scratch_notes > 0
    {
        state.select_chart_normal_notes
    } else {
        state.select_total_notes
    }
}

pub(super) fn select_chart_main_bpm(state: &SkinDrawState) -> Option<f64> {
    (state.select_chart_main_bpm > 0.0).then_some(state.select_chart_main_bpm)
}

pub(super) fn current_bp(state: &SkinDrawState) -> u32 {
    if state.result_failed.is_some()
        && let Some(bp) = state.result_bp
    {
        return bp;
    }
    state.judge_counts.bad.saturating_add(state.judge_counts.poor)
}

pub(super) fn current_cb(state: &SkinDrawState) -> u32 {
    if state.result_failed.is_some()
        && let Some(cb) = state.result_cb
    {
        return cb;
    }
    state.judge_counts.bad.saturating_add(state.judge_counts.poor)
}

pub(super) fn result_mybest_bp(state: &SkinDrawState) -> Option<u32> {
    if state.result_failed.is_some() { state.previous_best_bp } else { state.best_bp }
}

pub(super) fn result_diff_misscount(state: &SkinDrawState) -> Option<i64> {
    state.result_failed?;
    let previous = result_mybest_bp(state)?;
    Some(i64::from(current_bp(state)) - i64::from(previous))
}

pub(super) fn result_mybest_ex_score(state: &SkinDrawState) -> Option<u32> {
    if state.result_failed.is_some() {
        state.previous_best_ex_score
    } else if state.play_screen && state.practice_mode {
        // beatoraja PracticePlayerはsetTargetScoreのbestを0で初期化する。
        Some(0)
    } else {
        state.best_ex_score
    }
}

pub(super) fn result_mybest_clear_index(state: &SkinDrawState) -> Option<i64> {
    if state.result_failed.is_some() {
        state.previous_best_clear_index
    } else {
        state.best_clear_index
    }
}

/// Result 画面の MYBEST 表示用。過去ベストが無い初プレイは 0 (NOPLAY) を返す。
pub(super) fn result_mybest_ex_score_display(state: &SkinDrawState) -> Option<u32> {
    result_mybest_ex_score(state).or_else(|| state.result_failed.is_some().then_some(0))
}

pub(super) fn result_mybest_clear_index_display(state: &SkinDrawState) -> Option<i64> {
    result_mybest_clear_index(state).or_else(|| state.result_failed.is_some().then_some(0))
}

/// The normal SCORE under the LR2 rule: OpenLR2's one formula for every key mode, shown as the LR2
/// skin shows it (`keymode == 7 || keymode == 14` as it is), halved in 10-point steps on every
/// other key mode (5, 10, 9 keys, ...).
pub(super) fn lr2_rule_point_score(
    state: &SkinDrawState,
    pgreat: u32,
    great: u32,
    good: u32,
    total_notes: u32,
) -> u32 {
    let raw = bmz_gameplay::score::lr2_point_score(pgreat, great, good, total_notes);
    if matches!(state.rule_key_mode(), RuleKeyMode::K7 | RuleKeyMode::K14) {
        raw
    } else {
        raw / 20 * 10
    }
}

pub(super) fn skin_point_score(state: &SkinDrawState) -> u32 {
    let total_notes = state.total_notes;
    if total_notes == 0 {
        return 0;
    }
    let counts = state.judge_counts;
    if state.displayed_rule_mode_index() == crate::snapshot::LR2_RULE_MODE_INDEX {
        return lr2_rule_point_score(state, counts.pgreat, counts.great, counts.good, total_notes);
    }
    let numerator = match state.rule_key_mode() {
        RuleKeyMode::K5 | RuleKeyMode::K10 => {
            100_000_u64 * u64::from(counts.pgreat)
                + 100_000_u64 * u64::from(counts.great)
                + 50_000_u64 * u64::from(counts.good)
        }
        RuleKeyMode::K7
        | RuleKeyMode::K14
        | RuleKeyMode::K4
        | RuleKeyMode::K6
        | RuleKeyMode::K8 => {
            150_000_u64 * u64::from(counts.pgreat)
                + 100_000_u64 * u64::from(counts.great)
                + 20_000_u64 * u64::from(counts.good)
                + 50_000_u64 * u64::from(state.max_combo)
        }
        RuleKeyMode::K24 | RuleKeyMode::K48 => {
            1_000_000_u64 * u64::from(counts.pgreat)
                + 700_000_u64 * u64::from(counts.great)
                + 400_000_u64 * u64::from(counts.good)
        }
        RuleKeyMode::K9 => {
            100_000_u64 * u64::from(counts.pgreat)
                + 70_000_u64 * u64::from(counts.great)
                + 40_000_u64 * u64::from(counts.good)
        }
    };
    (numerator / u64::from(total_notes)).min(u64::from(u32::MAX)) as u32
}

pub(super) fn score_rate_cmp_value(ex_score: u32, total_notes: u32) -> u32 {
    if total_notes == 0 { 0 } else { ex_score.saturating_mul(1000) / total_notes.max(1) }
}
