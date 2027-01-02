use super::*;
use std::cell::OnceCell;

#[derive(Clone, Copy)]
enum NotePart {
    Tap,
    Processed,
    Cap { mode: LongNoteMode, end: bool, active: bool },
    Body(LongNoteMode, LongBodyState),
    Mine,
    Potion,
}

/// Geometry and lazily resolved tap sprites shared within one draw plan. Rebuilt
/// each frame so skin/source, option, LIFT and user-offset changes take effect.
pub(crate) struct PreparedNoteLayout<'a> {
    skin: &'a SkinContext,
    key_mode: LayoutKeyMode,
    tap_sprites: [OnceCell<Option<NoteSprite>>; LANE_COUNT],
    processed_sprites: [OnceCell<Option<NoteSprite>>; LANE_COUNT],
    areas: [Option<Rect>; LANE_COUNT],
    heights: [Option<f32>; LANE_COUNT],
    frames: [Option<ResolvedSkinFrame>; LANE_COUNT],
    horizontal: bool,
    scroll_distances_px: [f32; LANE_COUNT],
    lr2_vertical_scroll_distance: Option<f32>,
    offset: NoteOffset,
    canvas_w: f32,
    canvas_h: f32,
    dst2: i32,
    state: &'a SkinDrawState,
}

impl SkinContext {
    pub(crate) fn prepare_note_layout<'a>(
        &'a self,
        key_mode: LayoutKeyMode,
        state: &'a SkinDrawState,
    ) -> PreparedNoteLayout<'a> {
        let mut layout = PreparedNoteLayout {
            skin: self,
            key_mode,
            tap_sprites: std::array::from_fn(|_| OnceCell::new()),
            processed_sprites: std::array::from_fn(|_| OnceCell::new()),
            areas: [None; LANE_COUNT],
            heights: [None; LANE_COUNT],
            frames: [None; LANE_COUNT],
            horizontal: false,
            scroll_distances_px: [0.0; LANE_COUNT],
            lr2_vertical_scroll_distance: None,
            offset: NoteOffset::default(),
            canvas_w: 1.0,
            canvas_h: 1.0,
            dst2: i32::MIN,
            state,
        };
        if let Some(document) = &self.document {
            layout.horizontal = document.note.as_ref().is_some_and(|note| note.lr2_horizontal);
            let options = document.enabled_options();
            if document.lr2 && !layout.horizontal {
                let lane_height = document
                    .note_lane_area(Lane::Key1, key_mode, &options)
                    .map_or(1.0, |area| area.height);
                // Play progress already divides by the visible fraction. Use one
                // distance for all lanes while keeping their individual DST origins.
                layout.lr2_vertical_scroll_distance =
                    Some(lr2_visible_scroll_distance(lane_height, state));
            }
            for &lane in key_mode.active_lanes() {
                if layout.horizontal {
                    layout.scroll_distances_px[lane.index()] = document
                        .note_lane_area(lane, key_mode, &options)
                        .map_or(0.0, |area| (1.0 - area.x).max(0.0) * document.w.max(1) as f32);
                }
                // LR2 imports have no Lua sidecar. Reuse their pure frame
                // resolution, but keep existing callback calls/order for Lua.
                if state.lua_runtime.is_some() {
                    layout.areas[lane.index()] =
                        note_lane_area_for_state(document, lane, key_mode, &options, state);
                }
                layout.frames[lane.index()] =
                    lr2_note_frame(document, lane, key_mode, &options, state);
                if state.lua_runtime.is_none() {
                    layout.areas[lane.index()] = note_lane_area_for_frame(
                        document,
                        lane,
                        key_mode,
                        &options,
                        layout.frames[lane.index()],
                    );
                }
                layout.heights[lane.index()] = document.note_height_for_lane(lane, key_mode);
                if let Some(frame) = layout.frames[lane.index()] {
                    layout.heights[lane.index()] =
                        Some(frame.h.abs() as f32 / document.h.max(1) as f32);
                }
            }
            layout.offset = document.notes_destination_offset(state);
            layout.canvas_w = document.w.max(1) as f32;
            layout.canvas_h = document.h.max(1) as f32;
            layout.dst2 = document.note.as_ref().map_or(i32::MIN, |note| note.dst2);
        }
        layout
    }
}

impl PreparedNoteLayout<'_> {
    pub(crate) fn tap_item(
        &self,
        lane: Lane,
        rect: Rect,
        processed: bool,
    ) -> Option<SkinRenderItem> {
        let slots = if processed { &self.processed_sprites } else { &self.tap_sprites };
        let sprite = slots[lane.index()].get_or_init(|| {
            self.part_sprite(lane, if processed { NotePart::Processed } else { NotePart::Tap })
        });
        sprite.map(|sprite| sprite.render_item(rect))
    }

    /// Ignore malformed orders as a whole so a bad skin cannot hide or duplicate a lane.
    pub(crate) fn ordered_lanes(&self, lanes: &[Lane]) -> Option<[Lane; LANE_COUNT]> {
        let doc = self.skin.document.as_ref()?;
        let order = &doc.note.as_ref()?.draw_order;
        if order.is_empty() || order.len() != lanes.len() || order.len() > LANE_COUNT {
            return None;
        }
        let mut result = [Lane::Scratch; LANE_COUNT];
        let mut seen = [false; LANE_COUNT];
        for (slot, &one_based) in order.iter().enumerate() {
            let index = usize::try_from(one_based).ok()?.checked_sub(1)?;
            let lane =
                *lanes.iter().find(|&&lane| skin_note_index(doc, lane, self.key_mode) == index)?;
            if std::mem::replace(&mut seen[lane.index()], true) {
                return None;
            }
            result[slot] = lane;
        }
        Some(result)
    }

    pub(crate) fn cap_item(
        &self,
        lane: Lane,
        rect: Rect,
        mode: LongNoteMode,
        end: bool,
    ) -> Option<SkinRenderItem> {
        self.cap_item_for_state(lane, rect, mode, end, LongBodyState::Inactive)
    }

    pub(crate) fn cap_item_for_state(
        &self,
        lane: Lane,
        mut rect: Rect,
        mode: LongNoteMode,
        end: bool,
        state: LongBodyState,
    ) -> Option<SkinRenderItem> {
        if let Some(geometry) = self.qwilight_geometry(lane) {
            let anchor = rect.y + rect.height;
            let (height, offset) = if end {
                (geometry.tail_height, -geometry.tail_height.max(0.0) - geometry.tail_offset)
            } else {
                (geometry.front_height, -(-geometry.front_height).max(0.0) + geometry.front_offset)
            };
            rect.y = anchor + offset / self.canvas_h;
            rect.height = height.abs() / self.canvas_h;
        }
        let active = matches!(state, LongBodyState::Processing | LongBodyState::HcnActive);
        self.part_sprite(lane, NotePart::Cap { mode, end, active })
            .map(|sprite| sprite.render_item(rect))
    }

    fn qwilight_geometry(&self, lane: Lane) -> Option<&bmz_skin_document::QwilightNoteGeometry> {
        self.skin
            .document
            .as_ref()?
            .note
            .as_ref()?
            .qwilight_geometry
            .get(beatoraja_note_index(lane, self.key_mode))
    }

    pub(crate) fn show_front_cap(&self, lane: Lane, processing: bool) -> bool {
        self.qwilight_geometry(lane).is_none_or(|g| !processing || g.maintain_front)
    }

    pub(crate) fn has_independent_tail_cap(&self, lane: Lane) -> bool {
        self.qwilight_geometry(lane).is_some()
    }

    pub(crate) fn body_item(
        &self,
        lane: Lane,
        rect: Rect,
        mode: LongNoteMode,
        state: LongBodyState,
    ) -> Option<SkinRenderItem> {
        self.part_sprite(lane, NotePart::Body(mode, state)).map(|sprite| sprite.render_item(rect))
    }

    pub(crate) fn mine_item(&self, lane: Lane, rect: Rect) -> Option<SkinRenderItem> {
        self.part_sprite(lane, NotePart::Mine).map(|sprite| sprite.render_item(rect))
    }

    pub(crate) fn potion_item(&self, lane: Lane, rect: Rect) -> Option<SkinRenderItem> {
        if let Some(sprite) = self.part_sprite(lane, NotePart::Potion) {
            return Some(sprite.render_item(rect));
        }
        let mut item = self.mine_item(lane, rect)?;
        if let SkinRenderItem::Image { blend, .. } | SkinRenderItem::RotatedImage { blend, .. } =
            &mut item
        {
            *blend = BlendMode::InvertRgb;
        }
        Some(item)
    }

    fn part_sprite(&self, lane: Lane, part: NotePart) -> Option<NoteSprite> {
        let document = self.skin.document.as_ref()?;
        let note = document.note.as_ref()?;
        let index = skin_note_index(document, lane, self.key_mode);
        fn select<'a>(
            document: &SkinDocument,
            note: &'a SkinNoteSetDef,
            index: usize,
            part: NotePart,
        ) -> Option<&'a str> {
            let id = match part {
                NotePart::Tap => note.note.get(index),
                NotePart::Processed => note.processed.get(index),
                NotePart::Cap { mode, end, active } => {
                    document.long_cap_image_id(note, index, mode, end, active)
                }
                NotePart::Body(mode, state) => {
                    document.long_body_image_id(note, index, mode, state)
                }
                NotePart::Mine => note.mine.get(index),
                NotePart::Potion => note.potion.get(index),
            };
            id.filter(|id| !id.is_empty()).map(String::as_str)
        }
        let auto =
            self.state.auto_note_lanes[lane.index()].then_some(note.auto.as_deref()).flatten();
        let id = auto
            .and_then(|auto| select(document, auto, index, part))
            .or_else(|| select(document, note, index, part))?;
        let image = document.image.iter().find(|image| image.id == id)?;
        // Cache lasts only this frame, so advancing the source timer cannot freeze tap sprites.
        let destination = lr2_note_destination(document, lane, self.key_mode);
        let elapsed = if let Some(destination) = destination {
            let inactive_cap =
                matches!(part, NotePart::Cap { .. }) && self.state.hold_ms[lane.index()].is_none();
            if inactive_cap { 0 } else { lr2_source_elapsed(image.timer, destination, self.state) }
        } else if matches!(part, NotePart::Body(..)) || !note.qwilight_geometry.is_empty() {
            skin_timer_elapsed_ms(image.timer, self.state).unwrap_or(0)
        } else {
            0
        };
        let mut sprite = document.note_part_sprite(id, elapsed, &self.skin.document_sources)?;
        if destination.is_some() {
            let mut frame = self.frames[lane.index()]?;
            // LR2 play-area drawing forces normal blending and gameplay alpha.
            frame.a = 255;
            if let Some(style) = &mut frame.lr2_style {
                style.blend = 1;
                if matches!(
                    part,
                    NotePart::Tap | NotePart::Processed | NotePart::Mine | NotePart::Potion
                ) {
                    style.filter = 0;
                }
            }
            sprite.frame = frame;
        }
        Some(sprite)
    }

    pub(crate) fn alpha_offset(&self) -> i32 {
        self.offset.alpha
    }

    pub(crate) fn note_height(&self, lane: Lane) -> Option<f32> {
        self.heights[lane.index()]
    }

    pub(crate) fn note_rect(&self, lane: Lane, progress: f32, height: f32) -> Option<Rect> {
        self.scrolling_note_rect(lane, progress, height, self.offset)
    }

    /// Hidden notes follow Notes offsets only when the skin specifies an anchor.
    pub(crate) fn hidden_note_rect(&self, lane: Lane, progress: f32, height: f32) -> Option<Rect> {
        let offset = if self.offset.anchored { self.offset } else { NoteOffset::default() };
        self.scrolling_note_rect(lane, progress, height, offset)
    }

    fn scrolling_note_rect(
        &self,
        lane: Lane,
        progress: f32,
        height: f32,
        offset: NoteOffset,
    ) -> Option<Rect> {
        let area = self.areas[lane.index()]?;
        if self.horizontal {
            let mut rect = self.rect_at_bottom(area, area.y + area.height, height, offset);
            rect.x += self.horizontal_scroll_px(lane, progress) / self.canvas_w;
            return Some(rect);
        }
        let bottom = self.scrolling_bottom(lane, area, progress);
        Some(self.rect_at_bottom(area, bottom, height, offset))
    }

    pub(crate) fn has_missed_note_target(&self) -> bool {
        self.dst2 != i32::MIN
    }

    /// PMS 見逃しノーツの矩形。`fall` は落下開始からの小節数で、`DST_NOTE2` を越えたら `None`。
    pub(crate) fn missed_rect(&self, lane: Lane, fall: f32, height: f32) -> Option<Rect> {
        if !self.has_missed_note_target() {
            return None;
        }
        let area = self.areas[lane.index()]?;
        let fall = fall.max(0.0);
        if self.horizontal {
            // 縦と同じく、1小節で判定位置からレーン端までの長さぶん進める。
            let mut rect = self.note_rect(lane, 0.0, height)?;
            let target = (self.dst2 as f32 / self.canvas_w).min(rect.x);
            let lane_length_px =
                self.scroll_distances_px[lane.index()] - self.horizontal_lift_px(lane);
            rect.x -= fall * lane_length_px / self.canvas_w;
            return (rect.x >= target).then_some(rect);
        }
        let judge = self.scrolling_bottom(lane, area, 0.0);
        let bottom = missed_note_bottom_y(area, judge, fall);
        (bottom <= missed_note_target_bottom_y(area, judge, self.dst2, self.canvas_h))
            .then(|| self.rect_at_bottom(area, bottom, height, self.offset))
    }

    fn rect_at_bottom(&self, area: Rect, bottom: f32, height: f32, offset: NoteOffset) -> Rect {
        offset.cap(Rect { x: area.x, y: bottom - height, width: area.width, height })
    }

    fn horizontal_scroll_px(&self, lane: Lane, progress: f32) -> f32 {
        let distance = self.scroll_distances_px[lane.index()];
        let lift = self.horizontal_lift_px(lane);
        lift + progress.clamp(0.0, 1.0) * (distance - lift)
    }

    fn horizontal_lift_px(&self, lane: Lane) -> f32 {
        let lift = if lane.index() >= 8 && self.state.local_player().is_some() {
            self.state.second_offsets_px[0]
        } else {
            self.state.offset_lift_px
        };
        (lift as f32).clamp(0.0, self.scroll_distances_px[lane.index()])
    }

    fn scrolling_bottom(&self, lane: Lane, area: Rect, progress: f32) -> f32 {
        if lane.index() >= 8
            && let Some(player) = self.state.local_player()
        {
            let lift = self.state.second_offsets_px[0] as f32 / self.canvas_h;
            let bottom = (area.y + area.height - lift).max(area.y);
            let distance = if self.lr2_vertical_scroll_distance.is_some() {
                self.areas[Lane::Key8.index()].unwrap_or(area).height * (1.0 - player.lift)
            } else {
                bottom - area.y
            };
            return bottom - progress.clamp(0.0, 1.0) * distance;
        }
        if let Some(distance) = self.lr2_vertical_scroll_distance {
            let bottom = area.y + area.height - self.state.offset_lift_px as f32 / self.canvas_h;
            bottom - progress.clamp(0.0, 1.0) * distance
        } else {
            note_progress_to_y(area, progress, self.state, self.canvas_h)
        }
    }

    pub(crate) fn long_body_rect(&self, body: &crate::snapshot::VisibleLongNote) -> Option<Rect> {
        let lane = body.lane;
        let mut rect = self.body_rect(lane, body.head_y, body.tail_y)?;
        // LaneRenderer fills the missing cap with body, including the resized
        // note height. Qwilight already defines its own body extensions.
        if body.tail_clipped && body.tail_y < 1.0 && self.qwilight_geometry(lane).is_none() {
            if self.horizontal {
                rect.width += self.areas[lane.index()]?.width + self.offset.w;
            } else {
                let cap_height = self.heights[lane.index()]? + self.offset.h;
                rect.y -= cap_height;
                rect.height += cap_height;
            }
        }
        Some(rect)
    }

    pub(crate) fn body_rect(&self, lane: Lane, head: f32, tail: f32) -> Option<Rect> {
        let area = self.areas[lane.index()]?;
        let height = self.heights[lane.index()]?;
        if self.horizontal {
            let head = self.note_rect(lane, head, height)?;
            let tail = self.note_rect(lane, tail, height)?;
            return Some(Rect {
                x: head.x.min(tail.x) + head.width,
                y: head.y,
                width: (tail.x - head.x).abs() - head.width,
                height: head.height,
            });
        }
        let head = self.scrolling_bottom(lane, area, head);
        let tail = self.scrolling_bottom(lane, area, tail);
        if let Some(geometry) = self.qwilight_geometry(lane) {
            let top = tail - geometry.tail_body_extension / self.canvas_h;
            let bottom = head + geometry.front_body_extension / self.canvas_h;
            return (bottom > top).then_some(Rect {
                x: area.x + self.offset.x,
                y: top - self.offset.y,
                width: area.width + self.offset.w,
                height: bottom - top,
            });
        }
        let top = head.min(tail);
        let bottom = head.max(tail) - height;
        Some(self.offset.body(Rect { x: area.x, y: top, width: area.width, height: bottom - top }))
    }

    /// Use the same travel as the guide lines (Key1 / Key8), but span the
    /// entire field, including a scratch on either edge of the keys.
    pub(crate) fn guide_area(&self, second: bool) -> Option<Rect> {
        let reference = if second { Lane::Key8 } else { Lane::Key1 };
        let mut field = self.judge_area_rect(reference, 0.0, 1.0)?;
        for &lane in self.key_mode.active_lanes() {
            if self.key_mode.is_second_player(lane) != second {
                continue;
            }
            let Some(area) = self.judge_area_rect(lane, 0.0, 1.0) else { continue };
            if self.horizontal {
                let end = (field.y + field.height).max(area.y + area.height);
                field.y = field.y.min(area.y);
                field.height = end - field.y;
            } else {
                let end = (field.x + field.width).max(area.x + area.width);
                field.x = field.x.min(area.x);
                field.width = end - field.x;
            }
        }
        Some(field)
    }

    /// beatoraja `LaneRenderer.JudgeAreaOverlay` の1帯。レーン領域の幅で、
    /// ノーツ下端が進捗 `near`〜`far` にある範囲を覆う。
    ///
    /// 上流と同じく `notes` destination の offset（ノーツ画像の位置・大きさ調整）は
    /// 加えない。LIFT とスクロールはノーツと同じ `scrolling_bottom` で求める。
    /// レーンの描画情報が無いときは `None` を返し、呼び出し側はその帯を描かない。
    pub(crate) fn judge_area_rect(&self, lane: Lane, near: f32, far: f32) -> Option<Rect> {
        let area = self.areas[lane.index()]?;
        if self.horizontal {
            let height = self.heights[lane.index()]?;
            let near = area.x + self.horizontal_scroll_px(lane, near) / self.canvas_w;
            let far = area.x + self.horizontal_scroll_px(lane, far) / self.canvas_w;
            return Some(Rect {
                x: near,
                y: area.y + area.height - height,
                width: (far - near).max(0.0),
                height,
            });
        }
        let near = self.scrolling_bottom(lane, area, near);
        let far = self.scrolling_bottom(lane, area, far);
        Some(Rect { x: area.x, y: far, width: area.width, height: (near - far).max(0.0) })
    }
}
