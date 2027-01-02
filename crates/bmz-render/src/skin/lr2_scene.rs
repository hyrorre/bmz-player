use super::*;

pub(super) fn bar_index(row: &SelectRowSnapshot) -> usize {
    match row.kind {
        SelectRowKind::Song | SelectRowKind::Course | SelectRowKind::RandomCourse
            if !row.in_library =>
        {
            // LR2 body 4 is a rival folder. BMZ uses the plain body for missing charts.
            5
        }
        SelectRowKind::NoSong => 5,
        // 非適用の設定行も未所持譜面と同じ本体。LR2 body 4 はライバルフォルダ。
        SelectRowKind::Config if row.setting_inactive => 5,
        SelectRowKind::Course => 8,
        SelectRowKind::CourseFolder => 6,
        SelectRowKind::NewCourse => 7,
        SelectRowKind::NewSongFolder => 3,
        SelectRowKind::RandomCourse => 9,
        SelectRowKind::TableFolder
        | SelectRowKind::Executable
        | SelectRowKind::Command
        | SelectRowKind::SearchFolder
        | SelectRowKind::Container => 2,
        // LR2: 設定カテゴリは通常フォルダ、入口・戻る・閉じるはライバルフォルダ。
        SelectRowKind::SettingsRoot
        | SelectRowKind::SettingsBack
        | SelectRowKind::SettingsClose => 4,
        SelectRowKind::SettingsFolder => 1,
        _ => select_row_bar_image_index(row),
    }
}

pub(super) fn button_index(button: i32, state: &SkinDrawState) -> i32 {
    let optional = |value: Option<usize>| value.map_or(-1, |v| v as i32);
    match button {
        20..=29 if state.select_screen => mixer::button(&state.mixer, button).unwrap_or_default(),
        1..=8 => i32::from(i32::from(state.select_option_panel) == button),
        40 if state.select_screen => optional(lr2_gauge_index(state.select_gauge_index)),
        40 if result_lamp_rounded_to_no_play(state) => -1,
        40 => lr2_played_gauge_cell(state.gauge_type),
        41 if state.select_screen && state.local_player().is_some() => {
            optional(state.opponent_gauge_type.and_then(|g| lr2_gauge_index(g as usize)))
        }
        41 => state.opponent_gauge_type.map_or(-1, lr2_played_gauge_cell),
        42 => optional(lr2_arrange_index(state.select_extended_arrange_index)),
        43 => optional(lr2_arrange_index(state.select_extended_arrange_2p_index)),
        45 if let Some(other) = state.local_player() => i32::from(other.auto_scratch),
        51 if let Some(other) = state.local_player() => {
            i32::from(other.hidden_enabled) + 2 * i32::from(other.sudden_enabled)
        }
        44 | 45 if state.select_screen => i32::from(state.auto_scratch_setting),
        56 if state.select_screen => state.lr2_select_battle_index,
        // FLIP is OFF while D-BATTLE (shown by button 56) uses DP OPTION.
        54 => match state.select_double_option_index {
            0 | 1 => state.select_double_option_index as i32,
            _ => 0,
        },
        55 => match state.skin_attempt.hsfix_index.unwrap_or(state.select_hs_fix_index) {
            0 => 0,
            2 => 1,
            4 => 2,
            // BMZ's MAIN BPM behavior occupies LR2's AVERAGE slot. The LR2-specific
            // MAINBPM slot is a separate setting and is not exposed by BMZ.
            3 => 3,
            _ => -1,
        },
        11 => state.lr2_select_mode_index,
        12 => match state.select_sort_index {
            0 => 2,
            4 => 1,
            5 => 3,
            6 => 4,
            _ => -1,
        },
        10 | 80 | 82 | 355 | 356 | 360 | 361 => skin_state_event_index(button, state),
        72 => match state.select_bga_index {
            0 => 1,
            1 => 2,
            2 => 0,
            _ => -1,
        },
        // LR2 EFFECT: OFF / HIDDEN / SUDDEN / HID+SUD.
        50 | 51 if state.select_screen => {
            i32::from(state.hidden_enabled) + 2 * i32::from(state.lanecover_enabled)
        }
        // LANE COVER: OFF / ON, the SUDDEN part of the lane effect (SUDDEN / HID+SUD).
        46 if state.select_screen => i32::from(state.lanecover_enabled),
        75 if state.select_screen => i32::from(state.judge_timing_auto_adjust),
        77 if state.select_screen => state.lr2_select_target_index,
        // Embedded skin settings: the edited skin type is lit, the other buttons stay plain.
        170..=185 | 386..=388 if state.select_screen => i32::from(state.lr2_skin_target == button),
        190 | 220..=229 if state.select_screen => 0,
        74 => 0,
        91..=96 => i32::from(state.select_difficulty_filter_index == (button - 91) as usize),
        13..=19 | 57 | 58 => 0,
        _ => -1,
    }
}

/// A passed course stage whose Result lamp is rounded to NoPlay. LR2 Result skins
/// (e.g. W-mix) draw the current lamp as "gauge button 40 + CLEAR" under option 90,
/// which follows the actual outcome, so the button is hidden instead.
fn result_lamp_rounded_to_no_play(state: &SkinDrawState) -> bool {
    state.result_failed == Some(false)
        && state.select_clear_index == bmz_core::clear::ClearType::NoPlay as i64
}

/// Button 40 / 41 cell of the gauge played on Play / Result. LR2 has only GROOVE /
/// HARD / HAZARD / EASY, so A-EASY is shown as EASY and EX-HARD and the class
/// gauges as HARD instead of an empty cell. Select keeps unknown values empty.
fn lr2_played_gauge_cell(gauge_type: i32) -> i32 {
    let folded = match gauge_type {
        0 => 1,
        4 | 6..=8 => 3,
        other => other.max(0) as usize,
    };
    lr2_gauge_index(folded).map_or(-1, |cell| cell as i32)
}

pub(super) fn chart_items(
    document: &SkinDocument,
    chart: &SkinLr2ChartDef,
    destination: &SkinDestinationDef,
    frame: ResolvedSkinFrame,
    context: &DestinationResolveContext<'_, '_>,
) -> Vec<SkinRenderItem> {
    let state = context.state;
    // A flipped single-player Result uses its 2P graph destination for the player.
    let player = i32::from(document.lr2_result.as_ref().is_some_and(|r| r.flip));
    let second = !chart.score && chart.player != player;
    let other = state.lr2_opponent.as_ref().filter(|other| other.local.is_some());
    if (second && other.is_none()) || (chart.score && chart.index != 0) {
        // No comparison curve is synthesized from a final score.
        return Vec::new();
    }
    let Some(image) = context.images.get(chart.id.as_str()) else {
        return Vec::new();
    };
    let Some(source) = resolve_document_source(context.sources, &image.src) else {
        return Vec::new();
    };
    let (points, gauge_type) = if second {
        let Some((graph, gauge_type)) =
            other.and_then(|other| Some((other.local.as_ref()?.graph.as_ref()?, other.gauge_type)))
        else {
            return Vec::new();
        };
        (graph.gauge_points.as_slice(), gauge_type)
    } else {
        (context.runtime_graphs.result_gauge_graph_points, state.gauge_type)
    };
    let gauges = points.iter().filter(|point| point.gauge_type == gauge_type).collect::<Vec<_>>();
    let judges = context.runtime_graphs.result_judge_graph_buckets;
    if chart.width <= 0
        || (chart.score && (judges.is_empty() || state.total_notes == 0))
        || (!chart.score && gauges.is_empty())
    {
        return Vec::new();
    }
    let end = state.result_graph_end_ms.map(|age| state.elapsed_ms - age).unwrap_or(chart.end);
    let progress = if end <= chart.start {
        1.0
    } else {
        ((state.elapsed_ms - chart.start) as f32 / (end - chart.start) as f32).clamp(0.0, 1.0)
    };
    let width = chart.width.min(16384);
    let step = frame.w.max(1);
    let Some(uv) = skin_image_texture_region(image, source.source_size, state.elapsed_ms) else {
        return Vec::new();
    };
    let mut cumulative = Vec::new();
    if chart.score {
        let mut score = 0_u64;
        for bucket in judges {
            score += u64::from(bucket.values[1]) * 2 + u64::from(bucket.values[2]);
            cumulative.push(score as f32 / (state.total_notes as f32 * 2.0));
        }
    }
    let mut items = Vec::new();
    let mut previous_y = None;
    let duration = state.result_duration_ms.max(gauges.last().map_or(0, |p| p.time_ms)).max(1);
    for x in (0..(width as f32 * progress).ceil() as i32).step_by(step as usize) {
        let ratio = (x as f32 / (width - step).max(1) as f32).clamp(0.0, 1.0);
        let value = if chart.score {
            cumulative[((ratio * cumulative.len() as f32) as usize).min(cumulative.len() - 1)]
                .clamp(0.0, 1.0)
        } else {
            let time = (ratio * duration as f32) as i32;
            let index = gauges.partition_point(|point| point.time_ms <= time).saturating_sub(1);
            let point = gauges[index];
            (point.value / point.max.max(1.0)).clamp(0.0, 1.0)
        };
        let y = (value * chart.height as f32).round() as i32;
        let old_y = previous_y.replace(y).unwrap_or(y);
        // OpenLR2 doesn't split course gauges at 80%. Their GROOVE / EASY
        // clear at 2, also between stages and in a stage replay.
        let below_border = state.course_result.stage_count == 0
            && gauge_type < 3
            && (second || state.gauge_border != 2.0)
            && value < 0.8;
        if !chart.score && chart.index != i32::from(!below_border) {
            continue;
        }
        let segment = ResolvedSkinFrame {
            x: frame.x + x,
            y: frame.y + y.min(old_y),
            h: frame.h.max(1) + (y - old_y).abs(),
            ..frame
        };
        items.push(skin_image_item_for_frame(
            source.texture,
            normalize_skin_frame_rect(segment, document.w, document.h),
            uv,
            segment,
            destination.center,
            skin_blend_mode(destination.blend),
            Some(source.source_size),
            destination.filter != 0,
        ));
    }
    items
}
