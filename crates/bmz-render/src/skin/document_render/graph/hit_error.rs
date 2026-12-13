use crate::skin::*;

pub(in crate::skin::document_render) fn hiterror_visualizer_items(
    document: &SkinDocument,
    visualizer: &SkinHitErrorVisualizerDef,
    sources: &HashMap<String, SkinDocumentTexture>,
    destination: &SkinDestinationDef,
    frame: ResolvedSkinFrame,
    state: &SkinDrawState,
) -> Vec<SkinRenderItem> {
    let window = visualizer.window_length.clamp(1, 100) as usize;
    let layout = HitErrorLayout {
        rect: normalize_skin_frame_rect(frame, document.w, document.h),
        width: visualizer.width.max(1) as f32,
        height: (window * 2) as f32,
        flip_x: frame.w < 0,
        flip_y: frame.h < 0,
        frame,
        blend: frame.blend(skin_blend_mode(destination.blend)),
    };
    if layout.rect.width == 0.0 || layout.rect.height == 0.0 {
        return Vec::new();
    }
    let line_width = visualizer.line_width.clamp(1, 4) as f32;
    let center_ms = visualizer.judge_width_millis.max(1) as f32;
    // All geometry is in SkinHitErrorVisualizer's internal pixmap until push().
    // Both line width and horizontal timing offsets scale with the destination.
    let center_x = ((layout.width - line_width) / 2.0).trunc();
    let fx = &visualizer.effects;
    let effects = super::timing_effects::Effects::new(document, sources, fx, frame, destination);
    let direction = if fx.direction == Some(TimingDirection::FastRight) { -1. } else { 1. };
    let timing_x = |sample: i64| {
        // BMZ records input minus note time (FAST < 0), opposite to beatoraja's
        // recentJudges. Preserve FAST on the left and SLOW on the right.
        center_x
            + direction
                * (sample.clamp(-center_ms as i64, center_ms as i64) as f32 * layout.width
                    / (center_ms * 2.0 + 1.0))
                    .trunc()
    };
    let mut items = Vec::new();
    if fx.has_ticks() {
        effects.ticks(
            &mut items,
            center_ms,
            frame.w.unsigned_abs() as f32 / (center_ms * 2. + 1.),
            1.,
            direction > 0.,
        );
    }
    let mut latest = None;
    if visualizer.hiterror_mode == 1 {
        let areas = timing_judge_areas(state);
        let recent = &state.hit_error_ring;
        let index = state.hit_error_ring_index % recent.len();
        // Keep the original stacking order except for the explicitly highlighted hit.
        let highlight = fx.latest_color.is_some() || fx.latest_image.is_some();
        for age in (1..=window).rev() {
            let slot = (index + recent.len() - window + age) % recent.len();
            let sample = recent[slot];
            if sample == bmz_gameplay::hit_error::HIT_ERROR_EMPTY {
                continue;
            }
            let color = if visualizer.color_mode == 1 {
                let judge = areas
                    .iter()
                    .take(4)
                    .position(|area| {
                        sample as f32 > area.late_ms && (sample as f32) < area.early_ms
                    })
                    .unwrap_or(4);
                if judge == 4 && visualizer.transparent == 1 {
                    continue;
                }
                hit_error_color(
                    [
                        &visualizer.pg_color,
                        &visualizer.gr_color,
                        &visualizer.gd_color,
                        &visualizer.bd_color,
                        &visualizer.pr_color,
                    ][judge],
                )
            } else {
                hit_error_color(&visualizer.line_color)
            };
            let (y, height) = if visualizer.draw_decay == 1 {
                ((window - age) as f32, (age * 2) as f32)
            } else {
                (0.0, layout.height)
            };
            let opacity = if visualizer.color_mode == 1 {
                1.
            } else {
                (2. * age as f32 / window as f32).min(1.)
            };
            let x = timing_x(sample);
            let offset =
                ((x + line_width * 0.5) / layout.width - 0.5) * frame.w.unsigned_abs() as f32;
            let before = items.len();
            if let Some(color) = effects.history(
                &mut items,
                offset,
                state,
                slot,
                opacity,
                height / layout.height,
                color,
            ) {
                layout.push(&mut items, x, y, line_width, height, color);
            }
            if highlight && age == window && items.len() > before {
                latest = items.pop();
            }
        }
    }
    // Draw a highlighted hit even at zero, where the centre would hide it.
    layout.push(
        &mut items,
        center_x,
        0.0,
        line_width,
        layout.height,
        hit_error_color(&visualizer.center_color),
    );
    items.extend(latest);
    let ema_x = match fx.average_method {
        Some(AverageMethod::None) => return items,
        Some(AverageMethod::Ema) => {
            let Some(value) = state.timing_average.get(&visualizer.id) else {
                return items;
            };
            (layout.width - line_width) * 0.5
                + direction * value.clamp(-center_ms, center_ms) * layout.width
                    / (center_ms * 2. + 1.)
        }
        None => timing_x(state.hit_error_ema.get(&visualizer.id).copied().unwrap_or(0)),
    };
    let ema_color = hit_error_color(&visualizer.ema_color);
    let line = matches!(visualizer.ema_mode, 1 | 3);
    let triangle = matches!(visualizer.ema_mode, 2 | 3);
    // Keep the line in pixmap coordinates even when the marker is customized.
    if fx.average_line.unwrap_or(line) {
        layout.push(&mut items, ema_x, 0.0, line_width, layout.height, ema_color);
    }
    let scale_x = frame.w.unsigned_abs() as f32 / layout.width;
    if !triangle {
        let x = (ema_x + (line_width - layout.width) * 0.5) * scale_x;
        effects.marker(&mut items, x, ema_color, state, None);
        return items;
    }

    let mut half_width = (layout.width * 0.01).trunc();
    if half_width as i64 % 2 != 0 {
        half_width += 1.0;
    }
    let tip_x = ema_x + (line_width / 2.0).trunc();
    let height = (layout.height / 3.0).trunc();
    let scale_y = frame.h.unsigned_abs() as f32 / layout.height;
    if effects.has_marker_image() {
        effects.marker(
            &mut items,
            (tip_x - layout.width * 0.5) * scale_x,
            ema_color,
            state,
            Some((2. * half_width * scale_x, height * scale_y)),
        );
        return items;
    }
    if fx.marker_shape == Some(MarkerShape::None) && fx.marker_image.is_none() {
        return items;
    }

    // Preserve the original raster and clipping. Convert only explicit sizes
    // and distances from skin pixels back into the internal pixmap.
    let color = fx.marker_color.as_deref().and_then(skin_hex_color).unwrap_or(ema_color);
    let half_width = fx.marker_width.map_or(half_width, |w| w as f32 * 0.5 / scale_x);
    let rows = fx.marker_height.map_or(height as u32, |h| h.clamp(1, 1024));
    let step = if fx.marker_height.is_some() { 1. / scale_y } else { 1. };
    let gap = fx.marker_gap.unwrap_or(0) as f32 / scale_y;
    let pos = fx.marker_position.unwrap_or(MarkerPosition::TopInside);
    for row in 0..rows {
        let radius = half_width * (1. - row as f32 / rows as f32);
        let offset = row as f32 * step;
        let y = match pos {
            MarkerPosition::TopInside => gap + offset,
            MarkerPosition::BottomInside => layout.height - gap - offset - step,
            MarkerPosition::Top => offset - rows as f32 * step - gap,
            MarkerPosition::Bottom => layout.height + gap + (rows - row - 1) as f32 * step,
        };
        layout.push(&mut items, tip_x - radius, y, radius * 2., step, color);
    }
    items
}

fn hit_error_color(value: &str) -> Color {
    skin_hex_color(value).unwrap_or(Color::rgba(1.0, 0.0, 0.0, 1.0))
}

struct HitErrorLayout {
    rect: Rect,
    width: f32,
    height: f32,
    flip_x: bool,
    flip_y: bool,
    frame: ResolvedSkinFrame,
    blend: BlendMode,
}

impl HitErrorLayout {
    fn push(
        &self,
        items: &mut Vec<SkinRenderItem>,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: Color,
    ) {
        // Clip horizontally. Marker rows may extend above or below the strip.
        let right = (x + width).min(self.width);
        let bottom = y + height;
        let x = x.max(0.0);
        if right <= x || bottom <= y || color.a == 0.0 {
            return;
        }
        let offset_x = if self.flip_x { self.width - right } else { x };
        let offset_y = if self.flip_y { self.height - bottom } else { y };
        items.push(SkinRenderItem::Rect {
            rect: Rect {
                x: self.rect.x + self.rect.width * offset_x / self.width,
                y: self.rect.y + self.rect.height * offset_y / self.height,
                width: self.rect.width * (right - x) / self.width,
                height: self.rect.height * (bottom - y) / self.height,
            },
            color: Color::rgba(
                color.r * self.frame.r as f32 / 255.0,
                color.g * self.frame.g as f32 / 255.0,
                color.b * self.frame.b as f32 / 255.0,
                color.a * self.frame.a as f32 / 255.0,
            ),
            blend: self.blend,
        });
    }
}
