use crate::skin::*;

/// SkinTimingVisualizer uses a one-pixel-per-ms background stretched to
/// the destination, but positions history lines in the skin's design pixels.
pub(in crate::skin::document_render) fn play_timing_items(
    document: &SkinDocument,
    visualizer: &SkinTimingVisualizerDef,
    sources: &HashMap<String, SkinDocumentTexture>,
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
    let fx = &visualizer.effects;
    let effects = super::timing_effects::Effects::new(document, sources, fx, frame, destination);
    let reverse = fx.direction == Some(TimingDirection::FastLeft);
    let stripe = |items: &mut Vec<SkinRenderItem>, offset: f32, w: f32, h: f32, color: Color| {
        if color.a <= 0.0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let offset = if (frame.w < 0) != reverse { -offset } else { offset };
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
    stripe(&mut items, 0., step, height, color(&visualizer.center_color));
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
        stripe(&mut items, -(left + slow + 1.) * step / 2., (slow - left) * step, height, band);
        stripe(&mut items, (right + fast + 1.) * step / 2., (fast - right) * step, height, band);
        left = left.max(slow);
        right = right.max(fast);
    }
    let rate = visualizer.width.max(1) as f32 / columns;
    if fx.has_ticks() {
        effects.ticks(&mut items, center, rate, step, |ms| {
            ms as f32 * rate * if reverse { 1. } else { -1. }
        });
    } else {
        // Bound the grid work even for an untrusted, oversized time range.
        let ticks = (center / 10.) as i32;
        if ticks <= 1024 {
            for tick in -ticks..=ticks {
                stripe(
                    &mut items,
                    tick as f32 * 10. * step,
                    step,
                    height,
                    Color::rgba(0., 0., 0., 0.25),
                );
            }
        }
    }

    let line = color(&visualizer.line_color);
    let width = visualizer.line_width.clamp(1, 4) as f32;
    let ring = &state.hit_error_ring;
    let len = ring.len();
    let window = visualizer.window_length.clamp(1, 100) as usize;
    let first = (state.hit_error_ring_index % len + len + 1 - window) % len;
    for i in 0..window {
        let slot = (first + i) % len;
        let delta = ring[slot];
        if delta == bmz_gameplay::hit_error::HIT_ERROR_EMPTY || (delta as f32).abs() > center {
            continue;
        }
        let decay =
            if visualizer.draw_decay == 1 && window > 1 { i as f32 / window as f32 } else { 1. };
        let offset = -(delta as f32) * rate;
        if let Some(color) = effects.history(
            &mut items,
            if reverse { -offset } else { offset },
            state,
            slot,
            (i + 1) as f32 / window as f32,
            decay,
            line,
        ) {
            stripe(&mut items, offset, width, height * decay, color);
        }
    }
    if let Some(value) = state.timing_average.get(&visualizer.id) {
        let value = value.clamp(-center, center);
        effects.average(
            &mut items,
            if reverse { value * rate } else { -value * rate },
            width,
            line,
            state,
        );
    }
    items
}
