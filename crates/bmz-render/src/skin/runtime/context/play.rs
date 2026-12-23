use super::*;

#[path = "play_layout.rs"]
mod layout;
pub(crate) use layout::PreparedNoteLayout;

pub(super) fn notes_clip_candidate(document: &SkinDocument) -> bool {
    document.destination.iter().any(|entry| match entry {
        DestinationListEntry::Single(destination) => {
            destination.id == notes_marker_id(document) && destination_has_clip(destination)
        }
        DestinationListEntry::Conditional { destinations, .. } => {
            destinations.iter().any(|destination| {
                destination.id == notes_marker_id(document) && destination_has_clip(destination)
            })
        }
    })
}

impl SkinContext {
    /// The notes object owns the clip for the complete LaneRenderer playfield.
    /// A clipped destination whose conditions/timer are inactive hides that object.
    pub(crate) fn document_playfield_clip(
        &self,
        state: &SkinDrawState,
        text: &SkinTextState<'_>,
    ) -> Option<Rect> {
        if !self.playfield_clip_candidate {
            return None;
        }
        let document = self.document.as_ref()?;
        let enabled_options = document.enabled_options();
        let destination = document
            .all_destinations(&enabled_options)
            .into_iter()
            .find(|destination| destination.id == notes_marker_id(document))?;
        if !destination_has_clip(destination) {
            return None;
        }
        let state = self.state_with_lua_runtime(state, text);
        with_lua_render_state(&state, || {
            let hidden = Rect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };
            if !destination_ops_match(destination, &enabled_options, &state)
                || !eval_skin_draw_condition(&destination.draw, &state)
            {
                return Some(hidden);
            }
            let Some(elapsed) = destination_timer_elapsed_ms(destination, &state) else {
                return Some(hidden);
            };
            let Some(mut frame) =
                resolve_destination_frame(destination, elapsed, &enabled_options, &state)
            else {
                return Some(hidden);
            };
            apply_skin_offset_to_frame(destination, &mut frame, &state, false);
            frame.take_clip(document.w, document.h)
        })
    }

    pub fn document_note_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
    ) -> Option<SkinRenderItem> {
        let document = self.document.as_ref()?;
        document.note_image_render_item(lane, key_mode, rect, &self.document_sources)
    }

    pub fn document_processed_note_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
    ) -> Option<SkinRenderItem> {
        let document = self.document.as_ref()?;
        document.note_processed_render_item(lane, key_mode, rect, &self.document_sources)
    }

    pub fn document_ln_start_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
        mode: LongNoteMode,
    ) -> Option<SkinRenderItem> {
        let document = self.document.as_ref()?;
        document.note_ln_start_render_item(lane, key_mode, rect, mode, &self.document_sources)
    }

    pub fn document_ln_end_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
        mode: LongNoteMode,
    ) -> Option<SkinRenderItem> {
        let document = self.document.as_ref()?;
        document.note_ln_end_render_item(lane, key_mode, rect, mode, &self.document_sources)
    }

    /// ロングノート胴体（`note.lnbody` 系 / `note.hcnbody` 系）を指定矩形に伸縮描画する。
    pub fn document_long_body_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
        mode: LongNoteMode,
        state: LongBodyState,
        draw_state: &SkinDrawState,
    ) -> Option<SkinRenderItem> {
        let document = self.document.as_ref()?;
        document.note_long_body_render_item(
            lane,
            key_mode,
            rect,
            mode,
            state,
            draw_state,
            &self.document_sources,
        )
    }

    /// Mine ノート（`note.mine`）を指定矩形に描画する。スキン側に定義が無ければ
    /// `None` を返すため、呼び出し側はデフォルトテクスチャ等のフォールバックへ
    /// 落ちる。
    pub fn document_mine_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
    ) -> Option<SkinRenderItem> {
        let document = self.document.as_ref()?;
        document.note_mine_render_item(lane, key_mode, rect, &self.document_sources)
    }

    pub fn document_notes_offset_alpha(&self, state: &SkinDrawState) -> i32 {
        self.document.as_ref().map_or(0, |document| document.notes_destination_offset(state).alpha)
    }

    pub fn document_note_height(&self, lane: Lane, key_mode: LayoutKeyMode) -> Option<f32> {
        let document = self.document.as_ref()?;
        document.note_height_for_lane(lane, key_mode)
    }

    pub fn document_note_expansion_scale(&self, state: &SkinDrawState) -> (f32, f32) {
        let Some(note) = self.document.as_ref().and_then(|document| document.note.as_ref()) else {
            return (1.0, 1.0);
        };
        let elapsed = state.quarter_note_elapsed_ms.unwrap_or(i32::MAX).max(0) as f32;
        let pulse = if elapsed < 9.0 {
            elapsed / 9.0
        } else if elapsed <= 159.0 {
            (159.0 - elapsed) / 150.0
        } else {
            0.0
        };
        let width = note.expansionrate.first().copied().unwrap_or(100) as f32 / 100.0;
        let height = note.expansionrate.get(1).copied().unwrap_or(100) as f32 / 100.0;
        (1.0 + (width - 1.0) * pulse, 1.0 + (height - 1.0) * pulse)
    }

    pub fn document_bar_line_items(
        &self,
        note_y: f32,
        key_mode: LayoutKeyMode,
        state: &SkinDrawState,
    ) -> Vec<SkinRenderItem> {
        let Some(document) = self.document.as_ref() else {
            return Vec::new();
        };
        let state = self.state_with_lua_runtime(state, &SkinTextState::default());
        document.note_group_render_items(note_y, key_mode, &state, &self.document_sources)
    }

    pub fn document_bpm_line_items(
        &self,
        note_y: f32,
        key_mode: LayoutKeyMode,
        state: &SkinDrawState,
    ) -> Vec<SkinRenderItem> {
        let Some(document) = self.document.as_ref() else {
            return Vec::new();
        };
        let Some(note) = document.note.as_ref() else {
            return Vec::new();
        };
        let state = self.state_with_lua_runtime(state, &SkinTextState::default());
        document.note_line_render_items(&note.bpm, note_y, key_mode, &state, &self.document_sources)
    }

    pub fn document_stop_line_items(
        &self,
        note_y: f32,
        key_mode: LayoutKeyMode,
        state: &SkinDrawState,
    ) -> Vec<SkinRenderItem> {
        let Some(document) = self.document.as_ref() else {
            return Vec::new();
        };
        let Some(note) = document.note.as_ref() else {
            return Vec::new();
        };
        let state = self.state_with_lua_runtime(state, &SkinTextState::default());
        document.note_line_render_items(
            &note.stop,
            note_y,
            key_mode,
            &state,
            &self.document_sources,
        )
    }

    pub fn document_time_line_items(
        &self,
        note_y: f32,
        key_mode: LayoutKeyMode,
        state: &SkinDrawState,
    ) -> Vec<SkinRenderItem> {
        let Some(document) = self.document.as_ref() else {
            return Vec::new();
        };
        let Some(note) = document.note.as_ref() else {
            return Vec::new();
        };
        let state = self.state_with_lua_runtime(state, &SkinTextState::default());
        document.note_line_render_items(
            &note.time,
            note_y,
            key_mode,
            &state,
            &self.document_sources,
        )
    }

    pub fn document_gauge_items(&self, gauge: f32, elapsed_ms: i32) -> Option<Vec<SkinRenderItem>> {
        let document = self.document.as_ref()?;
        document.gauge_render_items(gauge, elapsed_ms, &self.document_sources)
    }

    pub fn timer_animation_duration_ms(&self, timer: i32) -> i32 {
        self.document.as_ref().map_or(0, |document| {
            let enabled_options = document.enabled_options();
            document
                .all_destinations(&enabled_options)
                .into_iter()
                .filter(|destination| destination.timer == Some(timer))
                .filter_map(|destination| {
                    flatten_dst_entries(&destination.dst, &enabled_options)
                        .into_iter()
                        .map(|frame| frame.time.unwrap_or(0))
                        .max()
                })
                .max()
                .unwrap_or(0)
                .max(0)
        })
    }

    /// Texture order of every source-list `qwilightAnimation`, in playback
    /// direction, and whether it wraps around. Used to decode upcoming frames.
    pub(crate) fn qwilight_animation_texture_sequences(&self) -> Vec<(Vec<SkinTextureId>, bool)> {
        let Some(document) = self.document.as_ref() else {
            return Vec::new();
        };
        document
            .image
            .iter()
            .filter_map(|image| image.qwilight_animation.as_ref())
            .filter(|animation| !animation.sources.is_empty())
            .map(|animation| {
                let mut textures: Vec<_> = animation
                    .sources
                    .iter()
                    .filter_map(|source| self.document_sources.get(source))
                    .map(|source| source.texture)
                    .collect();
                if animation.mode == "reverse" {
                    textures.reverse();
                }
                let wraps = !matches!(animation.mode.as_str(), "once" | "clear" | "reverse");
                (textures, wraps)
            })
            .collect()
    }

    pub fn has_timer_destination(&self, timer: i32) -> bool {
        self.document.as_ref().is_some_and(|document| {
            let enabled_options = document.enabled_options();
            document
                .all_destinations(&enabled_options)
                .into_iter()
                .any(|destination| destination.timer == Some(timer))
        })
    }

    pub fn document_judge_items(
        &self,
        judge: &str,
        combo: u32,
        elapsed_ms: i32,
        skin_offsets: &SkinOffsetValues,
        region: usize,
    ) -> Option<Vec<SkinRenderItem>> {
        let document = self.document.as_ref()?;
        let judge_image_index = judge_image_index(judge)?;
        let judge_def = document
            .judge
            .iter()
            .find(|j| j.index == region as i32)
            .or_else(|| document.judge.first())?;
        let region = judge_def.index.clamp(0, MAX_JUDGE_REGIONS as i32 - 1) as usize;
        let mut state = SkinDrawState { skin_offsets: *skin_offsets, ..SkinDrawState::default() };
        state.judge_ms[region] = Some(elapsed_ms);
        state.judge_index[region] = Some(judge_image_index);
        state.judge_combo[region] = combo;
        document.judge_render_items_for_def(
            judge_def,
            judge_image_index,
            combo,
            elapsed_ms,
            &self.document_sources,
            &state,
        )
    }

    pub fn apply_play_skin_global_offset(
        &self,
        items: Vec<SkinRenderItem>,
        state: &SkinDrawState,
    ) -> Vec<SkinRenderItem> {
        if self.document.is_none() {
            return items;
        }
        items.into_iter().map(|item| apply_all_offset_to_render_item(item, state)).collect()
    }

    pub fn apply_play_skin_global_offset_to_item(
        &self,
        item: SkinRenderItem,
        state: &SkinDrawState,
    ) -> SkinRenderItem {
        if self.document.is_none() {
            return item;
        }
        apply_all_offset_to_render_item(item, state)
    }

    /// beatoraja スキンの `note.dst` からレーンのノートエリアを取得し、
    /// `note_y`（0.0=判定ライン, 1.0=最上部）に対応するノート矩形を返す。
    /// `note_height` は正規化座標での高さ。ドキュメントスキンが無い場合は `None`。
    pub fn note_rect_for_progress(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        note_y: f32,
        note_height: f32,
        state: &SkinDrawState,
    ) -> Option<Rect> {
        let document = self.document.as_ref()?;
        if document.lr2 || document.note.as_ref().is_some_and(|note| note.lr2_horizontal) {
            return self.prepare_note_layout(key_mode, state).note_rect(lane, note_y, note_height);
        }
        let enabled_options = document.enabled_options();
        let area = note_lane_area_for_state(document, lane, key_mode, &enabled_options, state)?;
        let canvas_h = document.h.max(1) as f32;
        let bottom_y = note_progress_to_y(area, note_y, state, canvas_h);
        let rect =
            Rect { x: area.x, y: bottom_y - note_height, width: area.width, height: note_height };
        Some(document.notes_destination_offset(state).cap(rect))
    }

    pub fn missed_note_rect_for_fall(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        fall: f32,
        note_height: f32,
        state: &SkinDrawState,
    ) -> Option<Rect> {
        let document = self.document.as_ref()?;
        let note = document.note.as_ref()?;
        if note.lr2_horizontal {
            return self.prepare_note_layout(key_mode, state).missed_rect(lane, fall, note_height);
        }
        if note.dst2 == i32::MIN {
            return None;
        }
        let enabled_options = document.enabled_options();
        let area = note_lane_area_for_state(document, lane, key_mode, &enabled_options, state)?;
        let canvas_h = document.h.max(1) as f32;
        let judge_bottom = note_judge_bottom_y(area, state, canvas_h);
        let bottom_y = missed_note_bottom_y(area, judge_bottom, fall);
        if bottom_y > missed_note_target_bottom_y(area, judge_bottom, note.dst2, canvas_h) {
            return None;
        }
        let rect =
            Rect { x: area.x, y: bottom_y - note_height, width: area.width, height: note_height };
        Some(document.notes_destination_offset(state).cap(rect))
    }

    /// ロングノート胴体の矩形を計算する。`head_y`/`tail_y` は `VisibleNote::y` と同じ
    /// 正規化座標（0.0=判定ライン, 1.0=最奥）。
    pub fn note_body_rect(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        head_y: f32,
        tail_y: f32,
        state: &SkinDrawState,
    ) -> Option<Rect> {
        let document = self.document.as_ref()?;
        if document.lr2 || document.note.as_ref().is_some_and(|note| note.lr2_horizontal) {
            return self.prepare_note_layout(key_mode, state).body_rect(lane, head_y, tail_y);
        }
        let enabled_options = document.enabled_options();
        let area = note_lane_area_for_state(document, lane, key_mode, &enabled_options, state)?;
        let canvas_h = document.h.max(1) as f32;
        let note_height = lr2_note_frame(document, lane, key_mode, &enabled_options, state)
            .map(|frame| frame.h.abs() as f32 / canvas_h)
            .or_else(|| document.note_height_for_lane(lane, key_mode))?;
        let head_bottom = note_progress_to_y(area, head_y, state, canvas_h);
        let tail_bottom = note_progress_to_y(area, tail_y, state, canvas_h);
        // beatoraja の drawLongNote に合わせる:
        //   body = [dsty+scale, dsty+dy]  (LibGDX y-up)
        //       = [tail_bottom, head_bottom - note_height]  (y-down)
        // 胴体は tail キャップの下端から head キャップの上端まで、キャップと重ならない。
        let top = head_bottom.min(tail_bottom);
        let bottom = head_bottom.max(tail_bottom) - note_height;
        Some(document.notes_destination_offset(state).body(Rect {
            x: area.x,
            y: top,
            width: area.width,
            height: bottom - top,
        }))
    }
}
