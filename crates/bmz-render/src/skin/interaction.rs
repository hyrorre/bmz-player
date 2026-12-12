use super::*;

pub(super) fn skin_image_for_destination_id<'a>(
    destination_id: &str,
    images: &'a SkinImageLookup<'_>,
) -> Option<&'a SkinImageDef> {
    images.get(destination_id)
}

pub(super) fn beatoraja_direct_image_source_id(destination_id: &str) -> Option<String> {
    let id = destination_id.parse::<i32>().ok()?;
    (id < 0).then(|| (-id).to_string())
}

pub(super) fn is_lift_lane_cover_id(id: &str) -> bool {
    id.eq_ignore_ascii_case("liftcover")
        || id.eq_ignore_ascii_case("lift-cover")
        || id.eq_ignore_ascii_case("lift_cover")
        || id
            .as_bytes()
            .windows(b"liftcover".len())
            .any(|part| part.eq_ignore_ascii_case(b"liftcover"))
}

/// beatoraja `SkinHidden` 準拠: `disappear_line` より下 (y が小さい側) を切り、上側だけ残す。
/// 上端が消失ライン以下のときは描画しない。
pub(super) fn clip_skin_cover_to_disappear_line(
    frame: &mut ResolvedSkinFrame,
    uv: &mut TextureRegion,
    disappear_line: i32,
    link_lift: bool,
    state: &SkinDrawState,
    destination: &SkinDestinationDef,
) {
    let lift = if link_lift { destination_lift_px(destination, frame, state) } else { 0 };
    clip_skin_cover_with_lift(frame, uv, disappear_line, lift);
}

pub(super) fn clip_skin_cover_with_lift(
    frame: &mut ResolvedSkinFrame,
    uv: &mut TextureRegion,
    disappear_line: i32,
    lift: i32,
) {
    if disappear_line <= 0 || frame.h <= 0 {
        return;
    }
    let disappear_y = disappear_line.saturating_add(lift);
    let bottom = frame.y;
    let top = bottom.saturating_add(frame.h);
    if top <= disappear_y {
        frame.h = 0;
        return;
    }
    // 下端が消失ライン以上なら加工不要 (SUDDEN+ の全開など)
    if bottom >= disappear_y {
        return;
    }
    // 消失ラインより下 (y が小さい側) だけ切り、上側を残す
    let original_h = frame.h.max(1);
    let new_h = top - disappear_y;
    let ratio = new_h as f32 / original_h as f32;
    frame.y = disappear_y;
    frame.h = new_h;
    uv.height *= ratio;
}

pub(super) fn normalize_skin_frame_rect(
    frame: ResolvedSkinFrame,
    canvas_width: u32,
    canvas_height: u32,
) -> Rect {
    let canvas_width = canvas_width.max(1) as f32;
    let canvas_height = canvas_height.max(1) as f32;
    let x0 = frame.x as f32;
    let x1 = (frame.x + frame.w) as f32;
    let y0 = frame.y as f32;
    let y1 = (frame.y + frame.h) as f32;
    Rect {
        x: x0.min(x1) / canvas_width,
        y: (canvas_height - y0.max(y1)) / canvas_height,
        width: (x1 - x0).abs() / canvas_width,
        height: (y1 - y0).abs() / canvas_height,
    }
}

pub(super) fn rect_contains(rect: Rect, x: f32, y: f32) -> bool {
    rect.x <= x && x <= rect.x + rect.width && rect.y <= y && y <= rect.y + rect.height
}

pub(super) fn skin_text_destination_rect(
    text: &SkinTextDef,
    frame: ResolvedSkinFrame,
    canvas_width: u32,
    canvas_height: u32,
) -> (Rect, f32) {
    let mut rect = normalize_skin_frame_rect(frame, canvas_width, canvas_height);
    // LR2 measures width at the declared font size, then scales by DST height / FONT size.
    let lr2_scale =
        text.lr2_system_font.map_or(1.0, |font| frame.h.abs() as f32 / font.size.max(1) as f32);
    rect.width *= lr2_scale;
    // Skin coordinates are the text anchor. Rendering and hits use its left edge.
    rect.x -= match text.align {
        1 => rect.width / 2.0,
        2 => rect.width,
        _ => 0.0,
    };
    (rect, lr2_scale)
}

pub(super) fn destination_mouse_rect_contains(
    destination: &SkinDestinationDef,
    frame: ResolvedSkinFrame,
    state: &SkinDrawState,
) -> bool {
    let Some(mouse_rect) = destination.mouse_rect else {
        return true;
    };
    let (Some(mouse_x), Some(mouse_y)) = (state.mouse_x, state.mouse_y) else {
        return false;
    };
    let relative_x = mouse_x - frame.x as f32;
    let relative_y = mouse_y - frame.y as f32;
    let x0 = mouse_rect.x as f32;
    let x1 = (mouse_rect.x + mouse_rect.w) as f32;
    let y0 = mouse_rect.y as f32;
    let y1 = (mouse_rect.y + mouse_rect.h) as f32;
    x0.min(x1) <= relative_x
        && relative_x <= x0.max(x1)
        && y0.min(y1) <= relative_y
        && relative_y <= y0.max(y1)
}

pub(super) fn slider_value_at(
    slider: &SkinSliderDef,
    frame: ResolvedSkinFrame,
    x: f32,
    y: f32,
    dragging: bool,
) -> Option<f32> {
    // beatoraja SkinSlider.mousePressed: hit track is based on destination origin +
    // range along the movement axis (not the thumb center / half size).
    let range = slider.range.unsigned_abs() as f32;
    if range <= f32::EPSILON {
        return None;
    }
    let frame_x = frame.x as f32;
    let frame_y = frame.y as f32;
    let frame_w = frame.w as f32;
    let frame_h = frame.h as f32;
    let within_width = frame_x <= x && x <= frame_x + frame_w;
    let within_height = frame_y <= y && y <= frame_y + frame_h;
    let (within_cross_axis, distance) = match slider.angle {
        0 => (within_width, y - frame_y),
        1 => (within_height, x - frame_x),
        2 => (within_width, frame_y - y),
        3 => (within_height, frame_x - x),
        _ => return None,
    };
    (dragging || (within_cross_axis && (0.0..=range).contains(&distance)))
        .then(|| (distance / range).clamp(0.0, 1.0))
}

/// LR2 `SliderByTime`: the hit area is the handle plus its travel, and the value
/// follows the handle's center. While dragging, the cursor may leave the area and
/// the value is clamped to the ends. `x` / `y` use the canvas' bottom-up axis.
pub(super) fn lr2_slider_value_at(
    slider: &SkinSliderDef,
    frame: ResolvedSkinFrame,
    x: f32,
    y: f32,
    dragging: bool,
) -> Option<f32> {
    let range = slider.range.unsigned_abs() as f32;
    if range <= f32::EPSILON {
        return None;
    }
    let (fx, fy, fw, fh) = (frame.x as f32, frame.y as f32, frame.w as f32, frame.h as f32);
    let (inside, value) = match slider.angle {
        // Up / right / down / left, as LR2's direction.
        0 => (fx <= x && x <= fx + fw && fy <= y && y <= fy + fh + range, y - (fy + fh / 2.0)),
        1 => (fx <= x && x <= fx + fw + range && fy <= y && y <= fy + fh, x - (fx + fw / 2.0)),
        2 => (fx <= x && x <= fx + fw && fy - range <= y && y <= fy + fh, fy + fh / 2.0 - y),
        3 => (fx - range <= x && x <= fx + fw && fy <= y && y <= fy + fh, fx + fw / 2.0 - x),
        _ => return None,
    };
    (dragging || inside).then(|| (value / range).clamp(0.0, 1.0))
}
