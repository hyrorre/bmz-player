use super::*;

pub(super) fn songlist_destination_at<'a>(
    entries: &'a [DestinationListEntry],
    index: usize,
    enabled_options: &[i32],
    state: &SkinDrawState,
    lr2: bool,
) -> Option<&'a SkinDestinationDef> {
    if !lr2 {
        return destination_entry_at(entries, index, enabled_options);
    }
    // LR2 indexes slots before evaluating variants; an inactive part must not
    // shift later bars or lamp types into its slot.
    match entries.get(index)? {
        DestinationListEntry::Single(destination) => {
            destination_ops_match(destination, enabled_options, state).then_some(destination)
        }
        DestinationListEntry::Conditional { if_ops, destinations } => {
            if !test_skin_dst_if(if_ops, enabled_options) {
                return None;
            }
            destinations.iter().find(|d| destination_ops_match(d, enabled_options, state))
        }
    }
}

pub(super) fn destination_entry_at<'a>(
    entries: &'a [DestinationListEntry],
    mut index: usize,
    enabled_options: &[i32],
) -> Option<&'a SkinDestinationDef> {
    for entry in entries {
        match entry {
            DestinationListEntry::Single(destination) => {
                if index == 0 {
                    return Some(destination);
                }
                index -= 1;
            }
            DestinationListEntry::Conditional { if_ops, destinations }
                if test_skin_dst_if(if_ops, enabled_options) =>
            {
                if index < destinations.len() {
                    return destinations.get(index);
                }
                index -= destinations.len();
            }
            DestinationListEntry::Conditional { .. } => {}
        }
    }
    None
}

pub(super) fn destination_entries<'a>(
    entries: &'a [DestinationListEntry],
    enabled_options: &[i32],
) -> Vec<&'a SkinDestinationDef> {
    let mut result = Vec::new();
    for entry in entries {
        match entry {
            DestinationListEntry::Single(destination) => result.push(destination.as_ref()),
            DestinationListEntry::Conditional { if_ops, destinations } => {
                if test_skin_dst_if(if_ops, enabled_options) {
                    result.extend(destinations);
                }
            }
        }
    }
    result
}

/// Expands a dst entry list into animation frames, filtering conditional entries by `enabled_options`.
pub(super) fn flatten_dst_entries(
    dst: &[SkinDstEntry],
    enabled_options: &[i32],
) -> Vec<SkinAnimationDef> {
    destination_animation_frames(dst, enabled_options).copied().collect()
}

struct DestinationAnimationMetadata {
    first_time: Option<i32>,
    last_time: i32,
    cycle: Option<i32>,
    acc: i32,
    fixed_color: bool,
}

impl DestinationAnimationMetadata {
    fn from_frames<'a>(frames: impl Iterator<Item = &'a SkinAnimationDef>) -> Self {
        let mut result =
            Self { first_time: None, last_time: 0, cycle: None, acc: 0, fixed_color: true };
        let defaults = ResolvedSkinFrame::default();
        let mut color = (defaults.r, defaults.g, defaults.b, defaults.a);
        let mut previous = None;
        for frame in frames {
            result.last_time = frame.time.unwrap_or(result.last_time);
            result.first_time.get_or_insert(result.last_time);
            if let Some(time) = frame.time {
                result.cycle = Some(result.cycle.map_or(time, |cycle| cycle.max(time)));
            }
            if result.acc == 0 {
                result.acc = frame.acc.unwrap_or(0);
            }
            color = (
                frame.r.unwrap_or(color.0),
                frame.g.unwrap_or(color.1),
                frame.b.unwrap_or(color.2),
                frame.a.unwrap_or(color.3),
            );
            if previous.is_some_and(|old| old != color) {
                result.fixed_color = false;
            }
            previous = Some(color);
        }
        result
    }
}

/// Local play only. LR2 judge lines and BMZ destinations can explicitly
/// identify a side. Older skins share refs/offsets across the two lanes.
pub(super) fn destination_is_player2(
    destination: &SkinDestinationDef,
    frame: &ResolvedSkinFrame,
    state: &SkinDrawState,
) -> bool {
    if state.local_player().is_none() {
        return false;
    }
    match destination.bmz_battle_side {
        1 => false,
        2 => true,
        _ if matches!(destination.offset, 6 | 3003..=3005)
            || destination.offsets.iter().any(|id| matches!(id, 6 | 3003..=3005)) =>
        {
            true
        }
        _ => state.battle_lane_centres.is_some_and(|[left, right]| {
            let pos = if state.lr2_horizontal {
                frame.y as f32 + frame.h as f32 * 0.5
            } else {
                frame.x as f32 + frame.w as f32 * 0.5
            };
            (pos - right).abs() < (pos - left).abs()
        }),
    }
}

pub(super) fn destination_lift_px(
    destination: &SkinDestinationDef,
    frame: &ResolvedSkinFrame,
    state: &SkinDrawState,
) -> i32 {
    if destination_is_player2(destination, frame, state) {
        state.second_offsets_px[0]
    } else {
        state.offset_lift_px
    }
}

pub(super) fn apply_skin_offset_to_frame(
    destination: &SkinDestinationDef,
    frame: &mut ResolvedSkinFrame,
    state: &SkinDrawState,
    include_hidden_cover_offsets: bool,
) {
    apply_skin_offset_to_frame_inner(destination, frame, state, include_hidden_cover_offsets, false)
}

/// beatoraja の `SkinObject.setRelative(true)` 相当 (SkinNumber 等で使用)。
/// 相対配置では親から平行移動を継承し、明示した拡縮基準点だけは子にも適用する。
pub(super) fn apply_skin_offset_to_frame_relative(
    destination: &SkinDestinationDef,
    frame: &mut ResolvedSkinFrame,
    state: &SkinDrawState,
) {
    apply_skin_offset_to_frame_inner(destination, frame, state, false, true)
}

pub(super) fn apply_skin_offset_to_frame_inner(
    destination: &SkinDestinationDef,
    frame: &mut ResolvedSkinFrame,
    state: &SkinDrawState,
    include_hidden_cover_offsets: bool,
    relative: bool,
) {
    let second = destination_is_player2(destination, frame, state);
    let mut ids = destination_offset_ids_for_side(destination, second);
    if include_hidden_cover_offsets {
        let base = if second { 3000 } else { 0 };
        push_unique_skin_offset_id(&mut ids, base + 3);
        push_unique_skin_offset_id(&mut ids, base + 5);
    }

    apply_skin_offset_ids_to_frame(&ids, frame, state, relative, destination.offset_center);
    if state.detail_options.is_some() && !relative {
        let scroll = state.detail_options_scroll.clamp(-1.0, 1.0);
        let x = (destination.bmz_detail_scroll[0] as f32 * scroll).round() as i32;
        let y = (destination.bmz_detail_scroll[1] as f32 * scroll).round() as i32;
        frame.x += x;
        frame.y += y;
        frame.clip.offset(x as f32, y as f32, 0.0, 0.0);
        let [column, raise] = destination.bmz_detail_raise;
        if raise != 0 {
            // The column currently shown at `column + scroll`; full raise at the centre.
            let centre = destination
                .detail_menu_center
                .unwrap_or(crate::scene::detail_options::DETAIL_OPTION_CENTER)
                as f32;
            let weight = (1.0 - (column as f32 + scroll - centre).abs()).max(0.0);
            let y = (raise as f32 * weight).round() as i32;
            frame.y += y;
            frame.clip.offset(0.0, y as f32, 0.0, 0.0);
        }
    }
}

pub(super) fn apply_skin_offset_ids_to_frame(
    ids: &[i32],
    frame: &mut ResolvedSkinFrame,
    state: &SkinDrawState,
    relative: bool,
    center: i32,
) {
    let anchor = skin_offset_anchor(center).unwrap_or_else(|| {
        let default = if relative { 0.0 } else { 0.5 };
        Point { x: default, y: default }
    });
    for &offset_id in ids {
        if offset_id == 6 && state.local_player().is_some() && ids.contains(&3004) {
            continue;
        }
        let Some(offset) = effective_skin_offset(offset_id, state) else {
            continue;
        };
        let (x, y) = if relative { (0, 0) } else { (offset.x, offset.y) };
        let dx = offset.w as f32 * anchor.x;
        let dy = offset.h as f32 * anchor.y;
        frame.x += x - dx as i32;
        frame.y += y - dy as i32;
        // SkinObject's clip uses float offsets, including half-pixel centers.
        frame.clip.offset(x as f32 - dx, y as f32 - dy, offset.w as f32, offset.h as f32);
        frame.w += offset.w;
        frame.h += offset.h;
        frame.angle += offset.r;
        if frame.apply_offset_alpha {
            frame.a = (frame.a + offset.a).clamp(0, 255);
        }
    }
}

pub(super) fn normalized_destination_offset_ids(destination: &SkinDestinationDef) -> Vec<i32> {
    destination_offset_ids_for_side(destination, false)
}

pub(super) fn destination_offset_ids_for_side(
    destination: &SkinDestinationDef,
    second: bool,
) -> Vec<i32> {
    let mut ids =
        Vec::with_capacity(destination.offsets.len() + usize::from(destination.offset != 0));
    for &id in destination.offsets.iter().chain(std::iter::once(&destination.offset)) {
        let id = if second && matches!(id, 3..=5) { id + 3000 } else { id };
        push_unique_skin_offset_id(&mut ids, id);
    }
    ids
}

pub(super) fn push_unique_skin_offset_id(ids: &mut Vec<i32>, id: i32) {
    if ((1..=BEATORAJA_SKIN_OFFSET_MAX).contains(&id) || (3003..=3005).contains(&id))
        && !ids.contains(&id)
    {
        ids.push(id);
    }
}

pub(super) fn effective_skin_offset(id: i32, state: &SkinDrawState) -> Option<SkinOffsetValue> {
    let id = if id == 6 && state.local_player().is_some() { 3004 } else { id };
    if (3003..=3005).contains(&id) && state.local_player().is_some() {
        let player = state.local_player()?;
        let delta = state.second_offsets_px[(id - 3003) as usize];
        return Some(SkinOffsetValue {
            x: if state.lr2_horizontal { delta } else { 0 },
            y: if state.lr2_horizontal { 0 } else { delta },
            a: if id == 3005 && !player.hidden_enabled { -255 } else { 0 },
            ..Default::default()
        });
    }
    if id == 3004 && state.has_gauge_2p && state.lr2_opponent.is_some() {
        return Some(SkinOffsetValue { y: state.offset_lanecover_px, ..Default::default() });
    }
    if !(1..=BEATORAJA_SKIN_OFFSET_MAX).contains(&id) {
        return None;
    }
    let mut offset = state.skin_offsets.get(id).unwrap_or_default();
    match id {
        3 => offset.y = state.offset_lift_px,
        4 => offset.y = state.offset_lanecover_px,
        5 => {
            offset.y = state.offset_hidden_cover_px;
            offset.a = if state.hidden_enabled { 0 } else { -255 };
        }
        _ => {}
    }
    if state.lr2_horizontal && matches!(id, 3..=5) {
        offset.x = offset.x.saturating_add(offset.y);
        offset.y = 0;
    }
    Some(offset)
}

/// `note_y` progress (0=判定ライン, 1=最奥) を `note.dst` エリア内の正規化 Y に変換する。
/// LIFT (`offset_lift_px`) により判定ラインを上げ、スクロール範囲を縮める。
pub(super) fn note_progress_to_y(
    area: Rect,
    progress: f32,
    state: &SkinDrawState,
    canvas_h: f32,
) -> f32 {
    let judge_bottom = note_judge_bottom_y(area, state, canvas_h);
    let progress = progress.clamp(0.0, 1.0);
    judge_bottom - progress * (judge_bottom - area.y)
}

pub(super) fn note_judge_bottom_y(area: Rect, state: &SkinDrawState, canvas_h: f32) -> f32 {
    let lift_norm = state.offset_lift_px as f32 / canvas_h.max(1.0);
    let scroll_top = area.y;
    (area.y + area.height - lift_norm).max(scroll_top)
}

/// Play progress includes the inverse LIFT fraction. Undo it so LIFT
/// translates the LR2 scroll origin without changing the displacement.
pub(super) fn lr2_visible_scroll_distance(lane_height: f32, state: &SkinDrawState) -> f32 {
    lane_height * (1.0 - state.lift.clamp(0.0, 1.0))
}

/// beatoraja LaneRenderer の PMS 見逃し POOR と同じく、1小節で判定ラインから
/// レーン上端までの高さぶん落とす。`fall` は落下開始からの小節数。
pub(super) fn missed_note_bottom_y(area: Rect, judge_bottom: f32, fall: f32) -> f32 {
    judge_bottom + fall.max(0.0) * (judge_bottom - area.y)
}

/// 見逃しノーツが消える下端。beatoraja は `DST_NOTE2` を -レーン高さ〜判定ラインに収める。
pub(super) fn missed_note_target_bottom_y(
    area: Rect,
    judge_bottom: f32,
    dst2: i32,
    canvas_h: f32,
) -> f32 {
    let canvas_h = canvas_h.max(1.0);
    ((canvas_h - dst2 as f32) / canvas_h).min(1.0 + area.height).max(judge_bottom)
}

/// 小節線 (`note.group`) 向けオフセット適用。Notes offset (30) はノーツ専用のため除外する。
pub(super) fn apply_bar_line_skin_offsets_to_frame(
    destination: &SkinDestinationDef,
    frame: &mut ResolvedSkinFrame,
    state: &SkinDrawState,
) {
    let ids = destination_offset_ids_for_side(destination, state.second_guide_lines);
    apply_skin_offset_ids_to_frame(&ids, frame, state, false, destination.offset_center);
    apply_bar_line_offset_to_frame(frame, state);
}

pub(super) fn apply_bar_line_offset_to_frame(frame: &mut ResolvedSkinFrame, state: &SkinDrawState) {
    if let Some(offset) = state.skin_offsets.get(SKIN_OFFSET_BAR_LINE) {
        frame.h = (frame.h + offset.h).max(0);
    }
}

pub(super) fn apply_all_offset_to_render_item(
    item: SkinRenderItem,
    state: &SkinDrawState,
) -> SkinRenderItem {
    let Some(offset) = state.skin_offsets.get(OFFSET_ALL) else {
        return item;
    };
    if offset.x == 0 && offset.y == 0 && offset.w == 0 && offset.h == 0 {
        return item;
    }
    let scale_x = (offset.w + 100) as f32 / 100.0;
    let scale_y = (offset.h + 100) as f32 / 100.0;
    let translate_x = offset.x as f32 / 100.0;
    let translate_y = offset.y as f32 / 100.0;
    match item {
        SkinRenderItem::PushClip { rect } => SkinRenderItem::PushClip {
            rect: apply_all_offset_to_rect(rect, scale_x, scale_y, translate_x, translate_y),
        },
        SkinRenderItem::PopClip => SkinRenderItem::PopClip,
        SkinRenderItem::Ambient { rect, blur, fade_edges, layers } => SkinRenderItem::Ambient {
            rect: apply_all_offset_to_rect(rect, scale_x, scale_y, translate_x, translate_y),
            blur,
            fade_edges,
            layers: layers
                .into_iter()
                .map(|item| apply_all_offset_to_render_item(item, state))
                .collect(),
        },
        SkinRenderItem::Image {
            texture,
            rect,
            uv,
            tint,
            blend,
            scale,
            border,
            source_size,
            sampling,
        } => SkinRenderItem::Image {
            texture,
            rect: apply_all_offset_to_rect(rect, scale_x, scale_y, translate_x, translate_y),
            uv,
            tint,
            blend,
            scale,
            border,
            source_size,
            sampling,
        },
        SkinRenderItem::RotatedImage {
            texture,
            rect,
            uv,
            tint,
            blend,
            source_size,
            sampling,
            angle_deg,
            center,
            post_scale,
        } => SkinRenderItem::RotatedImage {
            texture,
            rect: apply_all_offset_to_rotated_rect(
                rect,
                center,
                scale_x,
                scale_y,
                translate_x,
                translate_y,
            ),
            uv,
            tint,
            blend,
            source_size,
            sampling,
            angle_deg,
            center,
            post_scale: Point { x: post_scale.x * scale_x, y: post_scale.y * scale_y },
        },
        SkinRenderItem::Text { origin, text, style, caret, blend, post_scale } => {
            SkinRenderItem::Text {
                origin: apply_all_offset_to_point(
                    origin,
                    scale_x,
                    scale_y,
                    translate_x,
                    translate_y,
                ),
                text,
                style,
                caret,
                blend,
                post_scale: Point { x: post_scale.x * scale_x, y: post_scale.y * scale_y },
            }
        }
        SkinRenderItem::Rect { rect, color, blend } => SkinRenderItem::Rect {
            rect: apply_all_offset_to_rect(rect, scale_x, scale_y, translate_x, translate_y),
            color,
            blend,
        },
        SkinRenderItem::RectBatch { rects, cache } => SkinRenderItem::RectBatch {
            rects: rects
                .iter()
                .map(|command| RectCommand {
                    rect: apply_all_offset_to_rect(
                        command.rect,
                        scale_x,
                        scale_y,
                        translate_x,
                        translate_y,
                    ),
                    color: command.color,
                })
                .collect::<Vec<_>>()
                .into(),
            cache: cache.map(|cache| RectBatchCache {
                bounds: apply_all_offset_to_rect(
                    cache.bounds,
                    scale_x,
                    scale_y,
                    translate_x,
                    translate_y,
                ),
                ..cache
            }),
        },
    }
}

pub(super) fn apply_all_offset_to_rotated_rect(
    rect: Rect,
    center: Point,
    scale_x: f32,
    scale_y: f32,
    translate_x: f32,
    translate_y: f32,
) -> Rect {
    let pivot = Point { x: rect.x + center.x * rect.width, y: rect.y + center.y * rect.height };
    let transformed_pivot =
        apply_all_offset_to_point(pivot, scale_x, scale_y, translate_x, translate_y);
    Rect {
        x: transformed_pivot.x - center.x * rect.width,
        y: transformed_pivot.y - center.y * rect.height,
        width: rect.width,
        height: rect.height,
    }
}

pub(super) fn apply_all_offset_to_rect(
    rect: Rect,
    scale_x: f32,
    scale_y: f32,
    translate_x: f32,
    translate_y: f32,
) -> Rect {
    Rect {
        x: rect.x * scale_x + translate_x,
        // beatoraja の SpriteBatch transform は左下原点。BMZ の左上原点へ
        // 変換すると、縦拡縮には原点差の `1 - scale_y` が加わる。
        y: rect.y * scale_y + 1.0 - scale_y - translate_y,
        width: rect.width * scale_x,
        height: rect.height * scale_y,
    }
}

pub(super) fn apply_all_offset_to_point(
    point: Point,
    scale_x: f32,
    scale_y: f32,
    translate_x: f32,
    translate_y: f32,
) -> Point {
    Point { x: point.x * scale_x + translate_x, y: point.y * scale_y + 1.0 - scale_y - translate_y }
}

pub(super) fn result_judge_pie_segment_color(
    destination: &SkinDestinationDef,
    image: &SkinImageDef,
    frame: ResolvedSkinFrame,
    state: &SkinDrawState,
) -> Option<(i32, i32, i32)> {
    if state.result_failed.is_none()
        || destination.id != "judge_graph"
        || image.id != "judge_graph"
        || image.w != 140
        || image.h != 8
        || frame.w != 140
        || frame.h != 8
        || frame.angle == 0
    {
        return None;
    }

    let counts = state.judge_counts;
    let total = counts.pgreat + counts.great + counts.good + counts.bad + counts.poor;
    if total == 0 {
        return None;
    }
    let total = total as f32;
    let sweep = (frame.angle - 90).clamp(0, 360) as f32;
    let poor = 360.0 * counts.poor as f32 / total;
    let bad = 360.0 * (counts.poor + counts.bad) as f32 / total;
    let good = 360.0 * (counts.poor + counts.bad + counts.good) as f32 / total;
    let great = 360.0 * (counts.poor + counts.bad + counts.good + counts.great) as f32 / total;

    Some(if sweep < poor {
        (217, 68, 35)
    } else if sweep < bad {
        (226, 135, 42)
    } else if sweep <= good {
        (240, 190, 15)
    } else if sweep <= great {
        (240, 239, 10)
    } else {
        (8, 179, 239)
    })
}

pub(super) fn skin_image_item_for_frame(
    texture: SkinTextureId,
    rect: Rect,
    mut uv: TextureRegion,
    frame: ResolvedSkinFrame,
    center: i32,
    blend: BlendMode,
    source_size: Option<SkinImageSize>,
    linear_filter: bool,
) -> SkinRenderItem {
    let blend = frame.blend(blend);
    let linear_filter = frame.linear_filter(linear_filter);
    let center = frame.center(center);
    // beatoraja forwards signed destination sizes to SpriteBatch. BMZ keeps
    // rectangles normalized for hit testing and clipping, so preserve the sign
    // as a reversed UV extent instead. This reproduces `w = -101`/`h < 0`
    // image mirroring without emitting a negative on-screen rectangle.
    if frame.w < 0 {
        uv.x += uv.width;
        uv.width = -uv.width;
    }
    if frame.h < 0 {
        uv.y += uv.height;
        uv.height = -uv.height;
    }
    let tint = Color::rgba(
        frame.r as f32 / 255.0,
        frame.g as f32 / 255.0,
        frame.b as f32 / 255.0,
        // LR2 blend 0 disables destination-alpha blending. WMIX charts use
        // a=0 with this mode; texture transparency still applies normally.
        frame.destination_alpha(),
    );
    if frame.angle == 0 {
        return SkinRenderItem::Image {
            texture,
            rect,
            uv,
            tint,
            blend,
            scale: SkinImageScale::Stretch,
            border: None,
            source_size,
            sampling: linear_filter.into(),
        };
    }
    SkinRenderItem::RotatedImage {
        texture,
        rect,
        uv,
        tint,
        blend,
        source_size,
        sampling: linear_filter.into(),
        // beatoraja/LibGDX rotates in bottom-origin coordinates, where a
        // positive angle is counter-clockwise. BMZ renders in top-origin
        // coordinates, so negate the destination angle to preserve the same
        // on-screen direction.
        angle_deg: -frame.angle as f32,
        center: skin_rotation_center(center),
        post_scale: Point { x: 1.0, y: 1.0 },
    }
}

pub(super) fn skin_rotation_center(center: i32) -> Point {
    let anchor = skin_offset_anchor(center).unwrap_or(Point { x: 0.5, y: 0.5 });
    Point { x: anchor.x, y: 1.0 - anchor.y }
}

/// beatoraja's 3x3 grid is numbered like a keypad, with a bottom-left origin.
pub(super) fn skin_offset_anchor(center: i32) -> Option<Point> {
    if !(1..=9).contains(&center) {
        return None;
    }
    let index = center - 1;
    Some(Point { x: (index % 3) as f32 * 0.5, y: (index / 3) as f32 * 0.5 })
}

pub(super) fn resolve_destination_frame(
    destination: &SkinDestinationDef,
    elapsed_ms: i32,
    enabled_options: &[i32],
    state: &SkinDrawState,
) -> Option<ResolvedSkinFrame> {
    if let [SkinDstEntry::Frame(animation)] = destination.dst.as_slice() {
        return resolve_single_destination_frame(destination, *animation, elapsed_ms, state);
    }
    let animations = destination_animation_frames(&destination.dst, enabled_options);
    let metadata = DestinationAnimationMetadata::from_frames(animations.clone());
    // `cycle` はアニメーション終端（最後のキーフレーム時刻）。
    let cycle = metadata.cycle.unwrap_or(0);
    let loop_point = destination.loop_time.unwrap_or(0);
    let elapsed_ms = if destination.lr2_timing {
        resolve_lr2_loop_elapsed(loop_point, elapsed_ms, metadata.first_time?, metadata.last_time)?
    } else {
        match loop_point {
            // loop:負値 → ループせず、終端を過ぎたら描画しない（READY やボム等の単発演出）。
            loop_point if loop_point < 0 => {
                if elapsed_ms > cycle {
                    return None;
                }
                elapsed_ms
            }
            // loop未指定または0以上 → 終端到達後 loop_point 時刻へループバック。
            loop_point => resolve_loop_elapsed(loop_point, elapsed_ms, cycle),
        }
    };
    let has_frames = animations.clone().next().is_some();
    let mut frame = initial_destination_frame(destination);
    let mut previous = None;
    for animation in animations {
        apply_skin_animation(&mut frame, animation, state, destination.detail_menu_origin);
        if frame.time <= elapsed_ms {
            previous = Some(frame);
            continue;
        }
        // previous=None は最初のキーフレーム時刻より前 → destination はまだ表示開始
        // していない。beatoraja 同様、開始時刻前のオブジェクトは描画しない。
        if previous.is_none() && destination.lr2_timing {
            // LR2 checks activation before looping. A loop-back before the
            // first frame clamps to that frame instead of hiding the object.
            return Some(frame);
        }
        return previous.map(|previous| {
            let mut interpolated = if destination.lr2_timing {
                interpolate_lr2_frame(previous, frame, elapsed_ms)
            } else {
                interpolate_skin_frame(previous, frame, elapsed_ms, metadata.acc)
            };
            interpolated.apply_offset_alpha = metadata.fixed_color || elapsed_ms == previous.time;
            interpolated
        });
    }
    previous.or_else(|| has_frames.then_some(frame))
}

pub(super) fn resolve_single_destination_frame(
    destination: &SkinDestinationDef,
    animation: SkinAnimationDef,
    elapsed_ms: i32,
    state: &SkinDrawState,
) -> Option<ResolvedSkinFrame> {
    let cycle = animation.time.unwrap_or(0);
    let loop_point = destination.loop_time.unwrap_or(0);
    let elapsed_ms = if destination.lr2_timing {
        resolve_lr2_loop_elapsed(loop_point, elapsed_ms, cycle, cycle)?
    } else {
        match loop_point {
            loop_point if loop_point < 0 => {
                if elapsed_ms > cycle {
                    return None;
                }
                elapsed_ms
            }
            loop_point => resolve_loop_elapsed(loop_point, elapsed_ms, cycle),
        }
    };
    let mut frame = initial_destination_frame(destination);
    apply_skin_animation(&mut frame, &animation, state, destination.detail_menu_origin);
    (frame.time <= elapsed_ms).then_some(frame)
}

/// Returns the fully inherited terminal frame without applying destination
/// loop-back. Editable text actors in beatoraja use the skin destination as an
/// input anchor, while the entered text itself is drawn by a separate
/// `TextField`. The input overlay therefore needs the settled destination
/// geometry rather than the repeating animation time.
pub(super) fn resolve_destination_terminal_frame(
    destination: &SkinDestinationDef,
    enabled_options: &[i32],
    state: &SkinDrawState,
) -> Option<ResolvedSkinFrame> {
    let animations = destination_animation_frames(&destination.dst, enabled_options);
    let mut frame = initial_destination_frame(destination);
    let mut resolved = false;
    for animation in animations {
        apply_skin_animation(&mut frame, animation, state, destination.detail_menu_origin);
        resolved = true;
    }
    resolved.then_some(frame)
}

pub(super) fn resolve_destination_frame_until_end(
    destination: &SkinDestinationDef,
    elapsed_ms: i32,
    enabled_options: &[i32],
    state: &SkinDrawState,
) -> Option<ResolvedSkinFrame> {
    if destination.lr2_timing || matches!(destination.loop_time, Some(loop_point) if loop_point > 0)
    {
        return resolve_destination_frame(destination, elapsed_ms, enabled_options, state);
    }
    let last_time = destination_animation_frames(&destination.dst, enabled_options)
        .filter_map(|a| a.time)
        .max()?;
    if elapsed_ms > last_time {
        return None;
    }
    resolve_destination_frame(destination, elapsed_ms, enabled_options, state)
}

/// beatoraja の `loop` セマンティクスでアニメーション内の経過時刻を求める。
///
/// `loop` フィールドはループ「周期」ではなく、終端到達後に戻る「ループバック地点」。
/// - `loop_point >= 0` かつ `elapsed >= cycle`: `[loop_point, cycle)` 区間を繰り返す。
///   `loop_point >= cycle`（`loop == 終端` を含む）の場合は終端で停止し、
///   アニメーションは1回再生して最終フレームを保持する。
/// - `loop_point < 0`: ループしない（終端後の非表示は呼び出し側で判定）。
pub(super) fn resolve_loop_elapsed(loop_point: i32, elapsed_ms: i32, cycle: i32) -> i32 {
    if loop_point >= 0 && elapsed_ms >= cycle {
        let span = cycle - loop_point;
        if span > 0 { (elapsed_ms - loop_point).rem_euclid(span) + loop_point } else { cycle }
    } else {
        elapsed_ms
    }
}

/// LR2 DST timing: gate using the original clock, then map it.
/// A single timestamp holds after activation; the terminal timestamp is shown
/// before wrapping. Use wide arithmetic for the full signed skin time range.
fn resolve_lr2_loop_elapsed(loop_point: i32, elapsed: i32, start: i32, end: i32) -> Option<i32> {
    if start > end || elapsed < start || (loop_point < 0 && elapsed > end) {
        return None;
    }
    Some(if start == end || loop_point == end {
        elapsed.min(end)
    } else if loop_point < end {
        if elapsed > end {
            let loop_point = i64::from(loop_point);
            ((i64::from(elapsed) - loop_point) % (i64::from(end) - loop_point) + loop_point) as i32
        } else {
            elapsed
        }
    } else {
        0
    })
}

pub(super) fn interpolate_skin_frame(
    start: ResolvedSkinFrame,
    end: ResolvedSkinFrame,
    elapsed_ms: i32,
    acc: i32,
) -> ResolvedSkinFrame {
    let duration = end.time - start.time;
    if duration <= 0 {
        return end;
    }
    let t = eased_skin_frame_rate(
        ((elapsed_ms - start.time) as f32 / duration as f32).clamp(0.0, 1.0),
        acc,
    );
    interpolate_skin_frame_at_rate(start, end, elapsed_ms, t)
}

fn interpolate_lr2_frame(
    start: ResolvedSkinFrame,
    end: ResolvedSkinFrame,
    elapsed_ms: i32,
) -> ResolvedSkinFrame {
    let span = i64::from(end.time) - i64::from(start.time);
    if span <= 0 {
        return end;
    }
    let t = ((i64::from(elapsed_ms) - i64::from(start.time)) as f32 / span as f32).clamp(0.0, 1.0);
    let t = match start.acc {
        0 => t,
        1 => t * t * t,
        2 => 1.0 - (1.0 - t).powi(3),
        _ => 0.0,
    };
    interpolate_skin_frame_at_rate(start, end, elapsed_ms, t)
}

fn interpolate_skin_frame_at_rate(
    start: ResolvedSkinFrame,
    end: ResolvedSkinFrame,
    elapsed_ms: i32,
    t: f32,
) -> ResolvedSkinFrame {
    ResolvedSkinFrame {
        lr2_style: start.lr2_style,
        time: elapsed_ms,
        x: interpolate_i32(start.x, end.x, t),
        y: interpolate_i32(start.y, end.y, t),
        w: interpolate_i32(start.w, end.w, t),
        h: interpolate_i32(start.h, end.h, t),
        clip: start.clip.interpolate(end.clip, t),
        acc: end.acc,
        a: interpolate_i32(start.a, end.a, t),
        r: interpolate_i32(start.r, end.r, t),
        g: interpolate_i32(start.g, end.g, t),
        b: interpolate_i32(start.b, end.b, t),
        angle: interpolate_i32(start.angle, end.angle, t),
        apply_offset_alpha: start.apply_offset_alpha,
    }
}

#[cfg(test)]
pub(super) fn destination_frames_have_fixed_color(animations: &[SkinAnimationDef]) -> bool {
    let defaults = ResolvedSkinFrame::default();
    let mut current = (defaults.r, defaults.g, defaults.b, defaults.a);
    let mut previous = None;
    for animation in animations {
        current = (
            animation.r.unwrap_or(current.0),
            animation.g.unwrap_or(current.1),
            animation.b.unwrap_or(current.2),
            animation.a.unwrap_or(current.3),
        );
        if previous.is_some_and(|color| color != current) {
            return false;
        }
        previous = Some(current);
    }
    true
}

#[cfg(test)]
pub(super) fn destination_interpolation_acc_from_frames(animations: &[SkinAnimationDef]) -> i32 {
    // Only acc is relevant here; resolving geometry constructed a full default
    // draw state per keyframe and also evaluated unrelated height expressions.
    animations.iter().filter_map(|animation| animation.acc).find(|&acc| acc != 0).unwrap_or(0)
}

pub(super) fn eased_skin_frame_rate(t: f32, acc: i32) -> f32 {
    match acc {
        1 => t * t,
        2 => 1.0 - (t - 1.0) * (t - 1.0),
        3 => 0.0,
        _ => t,
    }
}

pub(super) fn interpolate_i32(start: i32, end: i32, t: f32) -> i32 {
    (start as f32 + (end - start) as f32 * t).round() as i32
}

fn initial_destination_frame(destination: &SkinDestinationDef) -> ResolvedSkinFrame {
    let [x, y] = destination.detail_menu_origin;
    ResolvedSkinFrame { x, y, ..Default::default() }
}

pub(super) fn apply_skin_animation(
    frame: &mut ResolvedSkinFrame,
    animation: &SkinAnimationDef,
    state: &SkinDrawState,
    origin: [i32; 2],
) {
    frame.clip.inherit(animation, origin);
    if let Some(style) = animation.lr2_style {
        frame.lr2_style = Some(style);
    }
    if let Some(time) = animation.time {
        frame.time = time;
    }
    if let Some(x) = animation.x {
        frame.x = x.saturating_add(origin[0]);
    }
    if let Some(y) = animation.y {
        frame.y = y.saturating_add(origin[1]);
    }
    if let Some(w) = animation.w {
        frame.w = w;
    }
    if let Some(h) = animation.h {
        frame.h = h;
    }
    if let Some(expr) = animation.h_expr
        && let Some(h) = skin_frame_expr_value(expr, state)
    {
        frame.h = h;
    }
    if let Some(acc) = animation.acc {
        frame.acc = acc;
    }
    if let Some(a) = animation.a {
        frame.a = a;
    }
    if let Some(r) = animation.r {
        frame.r = r;
    }
    if let Some(g) = animation.g {
        frame.g = g;
    }
    if let Some(b) = animation.b {
        frame.b = b;
    }
    if let Some(angle) = animation.angle {
        frame.angle = angle;
    }
}

pub(super) fn destination_uses_skin_offset(
    destination: &SkinDestinationDef,
    offset_id: i32,
) -> bool {
    destination.offset == offset_id || destination.offsets.contains(&offset_id)
}

pub(super) fn destination_uses_lift_offset_only(destination: &SkinDestinationDef) -> bool {
    (destination_uses_skin_offset(destination, 3)
        || destination_uses_skin_offset(destination, 3003))
        && ![4, 5, 6, 3004, 3005].iter().any(|&id| destination_uses_skin_offset(destination, id))
}

#[cfg(test)]
mod borrowed_animation_tests {
    use super::*;

    #[test]
    fn borrowed_frames_follow_option_changes_and_metadata_inheritance() {
        for seed in 0..128 {
            let frames: Vec<SkinAnimationDef> = (0..4)
                .map(|i| SkinAnimationDef {
                    time: (seed & (1 << i) != 0).then_some(i * 100 - 50),
                    acc: (seed & (1 << (i + 1)) != 0).then_some(i - 1),
                    r: (seed & (1 << (i + 2)) != 0).then_some(40),
                    a: (seed & (1 << (i + 3)) != 0).then_some(128),
                    ..serde_json::from_str("{}").unwrap()
                })
                .collect();
            let entries = [
                SkinDstEntry::Frame(frames[0]),
                SkinDstEntry::Conditional { if_ops: vec![920], frames: vec![frames[1], frames[2]] },
                SkinDstEntry::Conditional { if_ops: vec![-920], frames: vec![frames[3]] },
            ];
            for enabled in [vec![], vec![920], vec![]] {
                let expected = if enabled.is_empty() {
                    vec![frames[0], frames[3]]
                } else {
                    frames[..3].to_vec()
                };
                let actual = destination_animation_frames(&entries, &enabled);
                assert_eq!(actual.clone().copied().collect::<Vec<_>>(), expected);
                let metadata = DestinationAnimationMetadata::from_frames(actual);
                assert_eq!(metadata.cycle, expected.iter().filter_map(|f| f.time).max());
                assert_eq!(metadata.acc, destination_interpolation_acc_from_frames(&expected));
                assert_eq!(metadata.fixed_color, destination_frames_have_fixed_color(&expected));
            }
        }
        let metadata = DestinationAnimationMetadata::from_frames(std::iter::empty());
        assert_eq!(metadata.cycle, None);
        assert_eq!(metadata.acc, 0);
        assert!(metadata.fixed_color);
    }
}
