use crate::skin::*;

/// SkinTimingVisualizer uses a one-pixel-per-ms background stretched to
/// the destination, but positions history lines in the skin's design pixels.
pub(in crate::skin::document_render) fn play_timing_items(
    document: &SkinDocument,
    visualizer: &SkinTimingVisualizerDef,
    destination: &SkinDestinationDef,
    frame: ResolvedSkinFrame,
    state: &SkinDrawState,
) -> Vec<SkinRenderItem> {
    if frame.w == 0 || frame.h == 0 {
        return Vec::new();
    }
    let canvas_w = document.w.max(1) as f32;
    let canvas_h = document.h.max(1) as f32;
    let cx = frame.x as f32 + frame.w as f32 / 2.0;
    let cy = canvas_h - frame.y as f32 - frame.h as f32 / 2.0;
    let height = (frame.h as f32).abs();
    let blend = frame.blend(skin_blend_mode(destination.blend));
    let mut items = Vec::new();
    let mut stripe = |offset: f32, w: f32, h: f32, color: Color| {
        if color.a <= 0.0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let offset = if frame.w < 0 { -offset } else { offset };
        // k24m-wide rotates the entire strip onto the judgement line.
        let (x, y, w, h) = match frame.angle.rem_euclid(360) {
            90 => (cx, cy - offset, h, w),
            180 => (cx - offset, cy, w, h),
            270 => (cx, cy + offset, h, w),
            _ => (cx + offset, cy, w, h),
        };
        items.push(SkinRenderItem::Rect {
            rect: Rect {
                x: (x - w / 2.0) / canvas_w,
                y: (y - h / 2.0) / canvas_h,
                width: w / canvas_w,
                height: h / canvas_h,
            },
            color: Color::rgba(
                color.r * frame.r as f32 / 255.0,
                color.g * frame.g as f32 / 255.0,
                color.b * frame.b as f32 / 255.0,
                color.a * frame.destination_alpha(),
            ),
            blend,
        });
    };
    let color = |hex: &str| {
        if hex.is_ascii()
            && let Some(parsed) = skin_hex_color(hex)
        {
            parsed
        } else {
            Color::rgb(1.0, 0.0, 0.0)
        }
    };
    let center = visualizer.judge_width_millis.max(1) as f32;
    let columns = center * 2.0 + 1.0;
    let step = (frame.w as f32).abs() / columns;
    stripe(0., step, height, color(&visualizer.center_color));
    let colors = [
        &visualizer.pg_color,
        &visualizer.gr_color,
        &visualizer.gd_color,
        &visualizer.bd_color,
        &visualizer.pr_color,
    ];
    let mut left = 0.;
    let mut right = 0.;
    for (area, hex) in timing_judge_areas(state)
        .into_iter()
        .zip(colors)
        .take(if visualizer.transparent == 1 { 4 } else { 5 })
    {
        // BMZ windows are input minus note. beatoraja's recentJudges and
        // timingvisualizer use note minus input: SLOW left, FAST right.
        let slow = area.early_ms.trunc().clamp(0., center);
        let fast = (-area.late_ms).trunc().clamp(0., center);
        let band = color(hex);
        stripe(-(left + slow + 1.) * step / 2., (slow - left) * step, height, band);
        stripe((right + fast + 1.) * step / 2., (fast - right) * step, height, band);
        left = left.max(slow);
        right = right.max(fast);
    }
    // Bound the grid work even for an untrusted, oversized time range.
    let ticks = (center / 10.) as i32;
    if ticks <= 1024 {
        for tick in -ticks..=ticks {
            stripe(tick as f32 * 10. * step, step, height, Color::rgba(0., 0., 0., 0.25));
        }
    }

    let line = color(&visualizer.line_color);
    let width = visualizer.line_width.clamp(1, 4) as f32;
    let rate = visualizer.width.max(1) as f32 / columns;
    let ring = &state.hit_error_ring;
    let len = ring.len();
    let first = (state.hit_error_ring_index % len + 1) % len;
    for (i, &delta) in ring[first..].iter().chain(&ring[..first]).enumerate() {
        if delta == bmz_gameplay::hit_error::HIT_ERROR_EMPTY || (delta as f32).abs() > center {
            continue;
        }
        let h = if visualizer.draw_decay == 1 { height * i as f32 / len as f32 } else { height };
        stripe(
            -(delta as f32) * rate,
            width,
            h,
            line.with_alpha(line.a * (i + 1) as f32 / len as f32),
        );
    }
    items
}
