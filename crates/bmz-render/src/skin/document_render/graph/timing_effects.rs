use crate::skin::*;

struct Sheet<'a> {
    image: &'a SkinImageDef,
    source: &'a SkinDocumentTexture,
    cell: TextureRegion,
}
impl<'a> Sheet<'a> {
    fn resolve(
        doc: &'a SkinDocument,
        sources: &'a HashMap<String, SkinDocumentTexture>,
        id: &str,
    ) -> Option<Self> {
        let image = doc.image.iter().find(|v| v.id == id)?;
        let source = sources.get(&image.src)?;
        let size = source.source_size;
        let (x, y, w, h) = resolve_beatoraja_image_pixel_rect(
            (image.x, image.y, image.w, image.h),
            size.width,
            size.height,
        );
        if x < 0
            || y < 0
            || image.divx < 1
            || image.divy < 1
            || w < image.divx
            || h < image.divy
            || i64::from(x) + i64::from(w) > size.width as i64
            || i64::from(y) + i64::from(h) > size.height as i64
        {
            return None;
        }
        let cell = skin_image_texture_region_for_pixel_bounds(
            x as f32,
            y as f32,
            w as f32 / image.divx as f32,
            h as f32 / image.divy as f32,
            size.width,
            size.height,
        );
        Some(Self { image, source, cell })
    }
    fn uv(&self, age: i64, mode: Option<TimingAnimation>) -> Option<TextureRegion> {
        let cycle = i64::from(self.image.cycle);
        let cols = i64::from(self.image.divx);
        let count = cols * i64::from(self.image.divy);
        let index = match mode.unwrap_or(TimingAnimation::Static) {
            TimingAnimation::Static => 0,
            _ if cycle <= 0 => 0,
            TimingAnimation::Once if age >= cycle => return None,
            TimingAnimation::Hold if age >= cycle => count - 1,
            _ => skin_source_image_animation_frame_index(
                count,
                self.image.cycle,
                age.rem_euclid(cycle) as i32,
            ),
        };
        let mut uv = self.cell;
        uv.x += (index % cols) as f32 * uv.width;
        uv.y += (index / cols) as f32 * uv.height;
        Some(uv)
    }
}

// Resolve once per visualizer, never search the document for each hit.
fn history_styles(fx: &TimingEffects) -> [(&Option<String>, &Option<String>); 7] {
    [
        (&fx.history_pgreat_image, &fx.history_pgreat_color),
        (&fx.history_great_image, &fx.history_great_color),
        (&fx.history_good_image, &fx.history_good_color),
        (&fx.history_bad_image, &fx.history_bad_color),
        (&fx.history_fast_image, &fx.history_fast_color),
        (&fx.history_slow_image, &fx.history_slow_color),
        (&fx.latest_image, &fx.latest_color),
    ]
}

struct HitStyle<'a> {
    image: Option<Sheet<'a>>,
    color: Option<Color>,
}

pub(in crate::skin) fn validate(
    doc: &SkinDocument,
    sources: &HashMap<String, SkinDocumentTexture>,
) {
    for fx in doc
        .timingvisualizer
        .iter()
        .map(|v| &v.effects)
        .chain(doc.hiterror_visualizer.iter().map(|v| &v.effects))
    {
        for id in [&fx.history_image, &fx.marker_image]
            .into_iter()
            .chain(history_styles(fx).map(|(id, _)| id))
            .flatten()
        {
            if Sheet::resolve(doc, sources, id).is_none() {
                tracing::warn!(%id,"invalid timing visualizer image, using built-in shape");
            }
        }
    }
}

/// Local coordinates are skin pixels relative to the middle of the strip.
pub(super) struct Effects<'a> {
    fx: &'a TimingEffects,
    frame: ResolvedSkinFrame,
    dst: &'a SkinDestinationDef,
    canvas: (f32, f32),
    history: Option<Sheet<'a>>,
    styles: Option<[HitStyle<'a>; 7]>,
    marker: Option<Sheet<'a>>,
}
impl<'a> Effects<'a> {
    pub(super) fn new(
        doc: &'a SkinDocument,
        sources: &'a HashMap<String, SkinDocumentTexture>,
        fx: &'a TimingEffects,
        frame: ResolvedSkinFrame,
        dst: &'a SkinDestinationDef,
    ) -> Self {
        let sheet = |id: &String| Sheet::resolve(doc, sources, id);
        let styles = history_styles(fx);
        Self {
            fx,
            frame,
            dst,
            canvas: (doc.w.max(1) as f32, doc.h.max(1) as f32),
            history: fx.history_image.as_ref().and_then(sheet),
            styles: styles.iter().any(|(id, color)| id.is_some() || color.is_some()).then(|| {
                styles.map(|(image, color)| HitStyle {
                    image: image.as_ref().and_then(sheet),
                    color: color.as_deref().and_then(skin_hex_color),
                })
            }),
            marker: fx.marker_image.as_ref().and_then(sheet),
        }
    }
    pub(super) fn rect(&self, x: f32, y: f32, w: f32, h: f32, rotate_size: bool) -> Rect {
        let f = self.frame;
        let x = if f.w < 0 { -x } else { x };
        let y = if f.h < 0 { -y } else { y };
        let angle = f.angle.rem_euclid(360);
        let (x, y) = match angle {
            90 => (y, -x),
            180 => (-x, -y),
            270 => (-y, x),
            _ => (x, y),
        };
        let (w, h) = if rotate_size && matches!(angle, 90 | 270) { (h, w) } else { (w, h) };
        Rect {
            x: (f.x as f32 + (f.w as f32 - w) * 0.5 + x) / self.canvas.0,
            y: 1. - (f.y as f32 + (f.h as f32 + h) * 0.5 - y) / self.canvas.1,
            width: w / self.canvas.0,
            height: h / self.canvas.1,
        }
    }
    fn image(
        &self,
        items: &mut Vec<SkinRenderItem>,
        sheet: &Sheet,
        uv: TextureRegion,
        rect: Rect,
        alpha: f32,
        tint: Option<Color>,
    ) {
        let mut frame = self.frame;
        let mut alpha = alpha;
        if let Some(color) = tint {
            frame.r = (frame.r as f32 * color.r).round() as i32;
            frame.g = (frame.g as f32 * color.g).round() as i32;
            frame.b = (frame.b as f32 * color.b).round() as i32;
            alpha *= color.a;
        }
        frame.a = (frame.a as f32 * alpha).round() as i32;
        items.push(skin_image_item_for_frame(
            sheet.source.texture,
            rect,
            uv,
            frame,
            0,
            skin_blend_mode(self.dst.blend),
            Some(sheet.source.source_size),
            self.dst.filter != 0,
        ));
    }
    pub(super) fn solid(&self, items: &mut Vec<SkinRenderItem>, rect: Rect, color: Color) {
        let f = self.frame;
        items.push(SkinRenderItem::Rect {
            rect,
            color: Color::rgba(
                color.r * f.r as f32 / 255.,
                color.g * f.g as f32 / 255.,
                color.b * f.b as f32 / 255.,
                color.a * f.destination_alpha(),
            ),
            blend: f.blend(skin_blend_mode(self.dst.blend)),
        });
    }
    pub(super) fn ticks(
        &self,
        items: &mut Vec<SkinRenderItem>,
        range: f32,
        step: f32,
        default_width: f32,
        offset: impl Fn(i64) -> f32,
    ) {
        let fx = self.fx;
        let interval = fx.tick_interval.unwrap_or(10);
        if interval == 0 {
            return;
        }
        let count = (range as u32) / interval;
        if count > 1024 {
            return;
        }
        let length = fx.tick_length.map_or(self.frame.h.unsigned_abs() as f32, |v| v as f32);
        let width = fx.tick_width.map_or(default_width, |v| v as f32);
        let color = fx
            .tick_color
            .as_deref()
            .and_then(skin_hex_color)
            .unwrap_or(Color::rgba(0., 0., 0., 0.25));
        let size = fx.tick_label_size.unwrap_or(12).clamp(1, 1024) as f32;
        let label = fx
            .tick_label_color
            .as_deref()
            .and_then(skin_hex_color)
            .unwrap_or(Color::rgba(1., 1., 1., 1.));
        for i in -(count as i64)..=count as i64 {
            let ms = i * i64::from(interval);
            let x = offset(ms);
            if width > 0. && length > 0. {
                self.solid(items, self.rect(x, 0., width, length, true), color);
            }
            if fx.tick_labels == Some(true) {
                let pos =
                    self.rect(x, (self.frame.h.unsigned_abs() as f32 + size) * 0.5, 0., 0., false);
                let f = self.frame;
                items.push(SkinRenderItem::Text {
                    origin: Point { x: pos.x, y: pos.y - size * 0.5 / self.canvas.1 },
                    text: if ms == 0 { "0".into() } else { format!("{ms:+}") },
                    style: TextStyle {
                        font_id: None,
                        size: size / self.canvas.1,
                        bitmap_size: None,
                        color: Color::rgba(
                            label.r * f.r as f32 / 255.,
                            label.g * f.g as f32 / 255.,
                            label.b * f.b as f32 / 255.,
                            label.a * f.destination_alpha(),
                        ),
                        layer: TextLayer::Ui,
                        align: TextAlign::Center,
                        max_width: interval as f32 * step / self.canvas.0,
                        overflow: TextOverflow::Shrink,
                        wrapping: false,
                        outline: None,
                        shadow: None,
                        gradient: None,
                    },
                    caret: None,
                    blend: f.blend(skin_blend_mode(self.dst.blend)),
                    post_scale: Point { x: 1., y: 1. },
                });
            }
        }
    }

    pub(super) fn history(
        &self,
        items: &mut Vec<SkinRenderItem>,
        x: f32,
        state: &SkinDrawState,
        slot: usize,
        opacity: f32,
        decay: f32,
        base: Color,
    ) -> Option<Color> {
        use bmz_core::judge::Judge;
        let fx = self.fx;
        let age = state.hit_clock_ms.saturating_sub(state.hit_times_ms[slot]);
        let (sheet, tint) = if let Some(styles) = &self.styles {
            let detail = state.hit_details[slot];
            let latest = (slot == state.hit_error_ring_index % 100).then_some(&styles[6]);
            let judge = match detail.judge {
                Some(Judge::PGreat) => Some(&styles[0]),
                Some(Judge::Great) => Some(&styles[1]),
                Some(Judge::Good) => Some(&styles[2]),
                Some(Judge::Bad) => Some(&styles[3]),
                _ => None,
            };
            let side = match state.hit_error_ring[slot].cmp(&0).then(detail.remainder_us.cmp(&0)) {
                std::cmp::Ordering::Less => Some(&styles[4]),
                std::cmp::Ordering::Greater => Some(&styles[5]),
                _ => None,
            };
            let mut styles = [latest, judge, side].into_iter().flatten();
            let sheet = styles.clone().find_map(|s| s.image.as_ref()).or(self.history.as_ref());
            let tint = styles.find_map(|s| s.color);
            (sheet, tint)
        } else {
            (self.history.as_ref(), None)
        };
        if (age < 0 && (fx.history_lifetime.is_some() || sheet.is_some()))
            || fx.history_lifetime.is_some_and(|life| age >= i64::from(life))
        {
            return None;
        }
        let alpha = match fx.history_fade {
            Some(HistoryFade::None) => 1.,
            Some(HistoryFade::Linear) => {
                fx.history_lifetime.map_or(opacity, |life| 1. - age as f32 / life as f32)
            }
            None => opacity,
        };
        if let Some(sheet) = sheet {
            let uv = sheet.uv(age, fx.history_animation)?;
            let rect = self.rect(
                x,
                0.,
                fx.history_width.unwrap_or(2) as f32,
                fx.history_height.unwrap_or(self.frame.h.unsigned_abs()) as f32 * decay,
                false,
            );
            self.image(items, sheet, uv, rect, alpha, tint);
            return None;
        }
        let color = tint.unwrap_or(base);
        Some(color.with_alpha(color.a * alpha))
    }
    pub(super) fn average(
        &self,
        items: &mut Vec<SkinRenderItem>,
        x: f32,
        width: f32,
        color: Color,
        state: &SkinDrawState,
    ) {
        if self.fx.average_line.unwrap_or(true) {
            self.solid(
                items,
                self.rect(x, 0., width, self.frame.h.unsigned_abs() as f32, true),
                color,
            );
        }
        self.marker(items, x, color, state, None);
    }

    pub(super) fn has_marker_image(&self) -> bool {
        self.marker.is_some()
    }

    pub(super) fn marker(
        &self,
        items: &mut Vec<SkinRenderItem>,
        x: f32,
        color: Color,
        state: &SkinDrawState,
        legacy_size: Option<(f32, f32)>,
    ) {
        let fx = self.fx;
        if fx.marker_image.is_none() && fx.marker_shape != Some(MarkerShape::Triangle) {
            return;
        }
        let height = self.frame.h.unsigned_abs() as f32;
        let pos = fx.marker_position.unwrap_or(if legacy_size.is_some() {
            MarkerPosition::TopInside
        } else {
            MarkerPosition::Top
        });
        let top = matches!(pos, MarkerPosition::Top | MarkerPosition::TopInside);
        let inside = matches!(pos, MarkerPosition::TopInside | MarkerPosition::BottomInside);
        let sign = if top { -1. } else { 1. };
        let (default_w, default_h) = legacy_size.unwrap_or((16., 10.));
        let h = fx.marker_height.map_or(default_h, |v| v.clamp(1, 1024) as f32);
        let w = fx.marker_width.map_or(default_w, |v| v as f32);
        let y = sign
            * (height * 0.5
                + (if inside { -1. } else { 1. }) * (fx.marker_gap.unwrap_or(0) as f32 + h * 0.5));
        if let Some(sheet) = &self.marker {
            let age = match fx.marker_trigger.unwrap_or(MarkerTrigger::Scene) {
                MarkerTrigger::Scene => state.elapsed_ms.max(0) as i64,
                MarkerTrigger::Average => {
                    let slot = state.hit_error_ring_index % state.hit_error_ring.len();
                    if state.hit_error_ring[slot] == bmz_gameplay::hit_error::HIT_ERROR_EMPTY
                        || state.hit_times_ms[slot] > state.hit_clock_ms
                    {
                        return;
                    }
                    state.hit_clock_ms.saturating_sub(state.hit_times_ms[slot])
                }
            };
            if let Some(uv) = sheet.uv(age, fx.marker_animation) {
                self.image(items, sheet, uv, self.rect(x, y, w, h, false), 1., None);
            }
        } else {
            let h = h as u32;
            let color = fx.marker_color.as_deref().and_then(skin_hex_color).unwrap_or(color);
            for row in 0..h {
                let dy = sign * ((h as f32 - 1.) * 0.5 - row as f32);
                self.solid(
                    items,
                    self.rect(x, y + dy, w * (1. - row as f32 / h as f32), 1., true),
                    color,
                );
            }
        }
    }
}
