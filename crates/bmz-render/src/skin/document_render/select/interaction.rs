macro_rules! skin_document_render_select_interaction_public_methods {
    () => {
        fn select_click_hit_with_lua(
            &self,
            sources: &HashMap<String, SkinDocumentTexture>,
            snapshot: &SelectSnapshot,
            settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
            lua_draw_runtime: Option<&Arc<dyn SkinLuaDrawRuntime>>,
            x: f32,
            y: f32,
        ) -> Option<SkinClickHit> {
            self.select_click_hits(sources, snapshot, settings_dest_index, lua_draw_runtime)
                .into_iter()
                .rev()
                .find(|hit| rect_contains(hit.rect, x, y))
        }

        fn result_click_hit(&self, state: &SkinDrawState, x: f32, y: f32) -> Option<SkinClickHit> {
            let enabled_options = self.enabled_options();
            let images: SkinImageLookup<'_> = self.image_map().into();
            let destinations = self.all_destinations(&enabled_options);
            destinations
                .into_iter()
                .filter(|destination| {
                    destination_ops_match(destination, &enabled_options, state)
                        && eval_skin_draw_condition(&destination.draw, state)
                })
                .filter_map(|destination| {
                    Some(SkinClickHit {
                        target: self.click_target_for_destination(destination, &images, state)?,
                        rect: self.destination_click_rect(destination, &enabled_options, state)?,
                    })
                })
                .rev()
                .find(|hit| rect_contains(hit.rect, x, y))
        }

        fn result_slider_hit(
            &self,
            state: &SkinDrawState,
            x: f32,
            y: f32,
        ) -> Option<SkinSliderHit> {
            self.result_slider_value(state, None, x, y)
        }

        fn result_slider_drag(
            &self,
            state: &SkinDrawState,
            target: SkinSliderHit,
            x: f32,
            y: f32,
        ) -> Option<SkinSliderHit> {
            self.result_slider_value(state, Some(target), x, y)
        }

        fn select_slider_hit(
            &self,
            snapshot: &SelectSnapshot,
            settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
            x: f32,
            y: f32,
        ) -> Option<SkinSliderHit> {
            self.select_slider_value(snapshot, settings_dest_index, None, None, x, y)
        }

        fn select_slider_drag(
            &self,
            snapshot: &SelectSnapshot,
            settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
            target: SkinSliderHit,
            x: f32,
            y: f32,
        ) -> Option<SkinSliderHit> {
            self.select_slider_value(snapshot, settings_dest_index, Some(target), None, x, y)
        }

        fn select_lr2_skin_settings_contains(
            &self,
            snapshot: &SelectSnapshot,
            settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
            x: f32,
            y: f32,
        ) -> bool {
            if !self.lr2 || snapshot.lr2_skin_settings.is_none() {
                return false;
            }
            let (state, selected_row) = self.select_draw_state(snapshot, None);
            let enabled_options = self.enabled_options();
            let buttons = LR2_BUTTON_BASE + 220..=LR2_BUTTON_BASE + 229;
            let texts = LR2_TEXT_BASE + 100..=LR2_TEXT_BASE + 119;
            let parts = self
                .image
                .iter()
                .filter(|image| image.act.is_some_and(|act| buttons.contains(&act)))
                .map(|image| image.id.as_str())
                .chain(
                    self.text
                        .iter()
                        .filter(|text| texts.contains(&text.ref_id))
                        .map(|text| text.id.as_str()),
                )
                .collect::<std::collections::HashSet<_>>();
            let mut area: Option<Rect> = None;
            for destination in self.all_destinations(&enabled_options) {
                let slider = self
                    .slider
                    .iter()
                    .find(|slider| slider.id == destination.id && slider.slider_type == 7);
                if (slider.is_none() && !parts.contains(destination.id.as_str()))
                    || !crate::select_settings_dest::test_select_destination_visible(
                        settings_dest_index,
                        destination,
                        &enabled_options,
                        &state,
                        snapshot,
                        selected_row,
                        eval_skin_draw_condition,
                        test_skin_ops,
                    )
                {
                    continue;
                }
                let Some(elapsed) = destination_timer_elapsed_ms(destination, &state) else {
                    continue;
                };
                let Some(mut frame) =
                    resolve_destination_frame(destination, elapsed, &enabled_options, &state)
                else {
                    continue;
                };
                apply_skin_offset_to_frame(destination, &mut frame, &state, false);
                if let Some(slider) = slider {
                    let range = slider.range.abs();
                    match slider.angle {
                        0 => frame.h += range,
                        1 => frame.w += range,
                        2 => {
                            frame.y -= range;
                            frame.h += range;
                        }
                        3 => {
                            frame.x -= range;
                            frame.w += range;
                        }
                        _ => {}
                    }
                }
                let rect = normalize_skin_frame_rect(frame, self.w, self.h);
                area = Some(area.map_or(rect, |area| {
                    let left = area.x.min(rect.x);
                    let top = area.y.min(rect.y);
                    let right = (area.x + area.width).max(rect.x + rect.width);
                    let bottom = (area.y + area.height).max(rect.y + rect.height);
                    Rect { x: left, y: top, width: right - left, height: bottom - top }
                }));
            }
            area.is_some_and(|area| rect_contains(area, x, y))
        }
    };
}

pub(in crate::skin::document_render) use skin_document_render_select_interaction_public_methods;

macro_rules! skin_document_render_select_interaction_methods {
    () => {
        /// `dragging` is the slider captured at the start of a drag. It keeps
        /// moving with the cursor outside its track, clamped to the ends.
        fn result_slider_value(
            &self,
            state: &SkinDrawState,
            dragging: Option<SkinSliderHit>,
            x: f32,
            y: f32,
        ) -> Option<SkinSliderHit> {
            let enabled_options = self.enabled_options();
            self.all_destinations(&enabled_options)
                .into_iter()
                .enumerate()
                .filter(|(destination_index, destination)| {
                    dragging.is_none_or(|target| target.destination_index == *destination_index)
                        && destination_ops_match(destination, &enabled_options, state)
                        && eval_skin_draw_condition(&destination.draw, state)
                })
                .filter_map(|(destination_index, destination)| {
                    let slider = self.slider.iter().find(|slider| slider.id == destination.id)?;
                    (slider.slider_type == 8 || slider.event.is_some()).then_some(())?;
                    if dragging.is_some_and(|target| {
                        target.slider_type != slider.event.unwrap_or(slider.slider_type)
                    }) {
                        return None;
                    }
                    self.destination_slider_hit(
                        slider,
                        destination,
                        destination_index,
                        &enabled_options,
                        state,
                        x,
                        y,
                        dragging.is_some(),
                    )
                })
                .next_back()
        }

        /// `dragging` is the slider captured at the start of a drag. It keeps
        /// moving with the cursor outside its track, clamped to the ends.
        fn select_slider_value(
            &self,
            snapshot: &SelectSnapshot,
            settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
            dragging: Option<SkinSliderHit>,
            lua_draw_runtime: Option<&Arc<dyn SkinLuaDrawRuntime>>,
            x: f32,
            y: f32,
        ) -> Option<SkinSliderHit> {
            let (mut state, selected_row) = self.select_draw_state(snapshot, None);
            if let Some(runtime) = lua_draw_runtime {
                apply_last_frame_lua(&mut state, runtime);
            }
            let enabled_options = self.enabled_options();
            self.all_destinations(&enabled_options)
                .into_iter()
                .enumerate()
                .filter_map(|(destination_index, destination)| {
                    if dragging.is_some_and(|target| target.destination_index != destination_index)
                    {
                        return None;
                    }
                    if !crate::select_settings_dest::test_select_destination_visible(
                        settings_dest_index,
                        destination,
                        &enabled_options,
                        &state,
                        snapshot,
                        selected_row,
                        eval_skin_draw_condition,
                        test_skin_ops,
                    ) {
                        return None;
                    }
                    let slider = self.slider.iter().find(|slider| slider.id == destination.id)?;
                    if dragging.is_some_and(|target| {
                        target.slider_type != slider.event.unwrap_or(slider.slider_type)
                    }) {
                        return None;
                    }
                    self.destination_slider_hit(
                        slider,
                        destination,
                        destination_index,
                        &enabled_options,
                        &state,
                        x,
                        y,
                        dragging.is_some(),
                    )
                })
                .next_back()
        }

        fn select_click_hits(
            &self,
            _sources: &HashMap<String, SkinDocumentTexture>,
            snapshot: &SelectSnapshot,
            settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
            lua_draw_runtime: Option<&Arc<dyn SkinLuaDrawRuntime>>,
        ) -> Vec<SkinClickHit> {
            let (row_state, selected_row) = self.select_draw_state(snapshot, None);
            // Songlist rows evaluate their conditions per row, which one result
            // per callback cannot answer, so only other objects use Lua.
            let lua_state = lua_draw_runtime.map(|runtime| {
                let mut state = row_state.clone();
                apply_last_frame_lua(&mut state, runtime);
                state
            });
            let state = lua_state.as_ref().unwrap_or(&row_state);
            let enabled_options = self.enabled_options();
            let images: SkinImageLookup<'_> = self.image_map().into();
            let mut hits = Vec::new();
            let mut songlist_hit_tested = false;
            for destination in self.all_destinations(&enabled_options) {
                if destination.id
                    == self.songlist.as_ref().map(|list| list.id.as_str()).unwrap_or("")
                {
                    // LR2 has a marker per bar part; the rows are hit-tested once,
                    // at the first one, as before parts had their own positions.
                    if !std::mem::replace(&mut songlist_hit_tested, true) {
                        hits.extend(self.select_songlist_click_hits(
                            snapshot,
                            &enabled_options,
                            &row_state,
                        ));
                    }
                    continue;
                }
                if !crate::select_settings_dest::test_select_destination_visible(
                    settings_dest_index,
                    destination,
                    &enabled_options,
                    state,
                    snapshot,
                    selected_row,
                    eval_skin_draw_condition,
                    |ops, options, state| {
                        if destination.detail_menu_center.is_some() {
                            destination_ops_match(destination, options, state)
                        } else {
                            test_skin_ops(ops, options, state)
                        }
                    },
                ) {
                    continue;
                }
                let Some(target) = self.click_target_for_destination(destination, &images, state)
                else {
                    continue;
                };
                let Some(rect) = self.destination_click_rect(destination, &enabled_options, state)
                else {
                    continue;
                };
                hits.push(SkinClickHit { target, rect });
            }
            hits
        }

        fn select_songlist_click_hits(
            &self,
            snapshot: &SelectSnapshot,
            enabled_options: &[i32],
            state: &SkinDrawState,
        ) -> Vec<SkinClickHit> {
            let Some(songlist) = &self.songlist else {
                return Vec::new();
            };
            let (rows, center_row_position) = snapshot.bar_rows_and_center();
            let (whole_scroll, scroll_direction, scroll_fraction) = snapshot.bar_scroll_slots();
            let mut hits = Vec::new();
            let mut row_state = state.clone();
            for (row_position, row) in rows.iter().enumerate() {
                let offset = row_position as i32 - center_row_position as i32;
                let slot = songlist.center + offset + whole_scroll;
                if !songlist.clickable.contains(&slot) || slot < 0 {
                    continue;
                }
                let selected = slot == songlist.center;
                let row_destinations = if selected { &songlist.liston } else { &songlist.listoff };
                Self::apply_select_songlist_click_row_state(
                    &mut row_state,
                    row,
                    snapshot.selected_replay_slot,
                );
                let Some(row_destination) = songlist_destination_at(
                    row_destinations,
                    slot as usize,
                    enabled_options,
                    &row_state,
                    self.lr2,
                ) else {
                    continue;
                };
                let elapsed = skin_timer_elapsed_ms(row_destination.timer, state).unwrap_or(0);
                let Some(mut frame) = resolve_destination_frame(
                    row_destination,
                    elapsed,
                    enabled_options,
                    &row_state,
                ) else {
                    continue;
                };
                self.apply_select_songlist_scroll_to_frame(
                    &mut frame,
                    songlist,
                    slot,
                    enabled_options,
                    &row_state,
                    scroll_direction,
                    scroll_fraction,
                );
                apply_skin_offset_to_frame(row_destination, &mut frame, &row_state, false);
                if !destination_mouse_rect_contains(row_destination, frame, &row_state) {
                    continue;
                }
                let rect = normalize_skin_frame_rect(frame, self.w, self.h);
                if rect.width <= 0.0 || rect.height <= 0.0 {
                    continue;
                }
                hits.push(SkinClickHit {
                    target: SkinClickTarget::SelectRow { row_index: row.index },
                    rect,
                });
            }
            hits
        }

        fn apply_select_songlist_render_row_state(
            state: &mut SkinDrawState,
            row: &SelectRowSnapshot,
            selected_replay_slot: Option<u8>,
        ) {
            state.select_play_level = select_row_level_number(row);
            state.play_level = state.select_play_level;
            state.table_song = !row.table_text_primary.is_empty();
            state.difficulty = select_row_difficulty_code(row);
            state.judge_rank = row.judge_rank;
            state.select_ex_score = row.ex_score;
            state.select_replay_slots = row.replay_slots;
            state.select_replay_index = select_row_replay_index(row, selected_replay_slot);
            state.select_clear_index = select_row_clear_index(row) as i64;
            state.select_favorite_song = row.favorite_song;
            state.select_favorite_chart = row.favorite_chart;
            state.select_folder_lamp_counts = row.folder_lamp_counts;
            state.select_row_kind = row.kind;
            state.select_course_constraints = row.course_constraints;
            state.select_is_folder = row.is_folder;
            state.select_in_library = row.in_library;
            state.chart_has_long_notes = (!state.in_settings
                && row.kind == SelectRowKind::Song
                && !row.is_folder
                && row.in_library)
                .then_some(row.has_long_notes);
            state.select_total_notes = row.total_notes;
            state.select_chart_normal_notes = row.chart_normal_notes;
            state.select_chart_long_notes = row.chart_long_notes;
            state.select_chart_scratch_notes = row.chart_scratch_notes;
            state.select_chart_long_scratch_notes = row.chart_long_scratch_notes;
            state.select_chart_mine_notes = row.chart_mine_notes;
            state.select_chart_density = row.chart_density;
            state.select_chart_peak_density = row.chart_peak_density;
            state.select_chart_end_density = row.chart_end_density;
            state.select_chart_total_gauge = row.chart_total_gauge;
            state.select_chart_main_bpm = row.chart_main_bpm;
            state.select_bpm = row.initial_bpm;
            state.select_min_bpm = row.min_bpm;
            state.select_max_bpm = row.max_bpm;
            state.min_bpm = row.min_bpm;
            state.max_bpm = row.max_bpm;
            state.main_bpm = row.chart_main_bpm;
            state.select_length_ms = row.length_ms;
            state.select_play_count = row.play_count;
            state.select_clear_count = row.clear_count;
            state.select_bp = row.bp;
            state.select_cb = row.cb;
            state.max_combo = row.max_combo.unwrap_or(0);
            state.total_notes = row.total_notes;
            state.gauge = row.gauge_value.unwrap_or(0.0);
            state.ex_score = row.ex_score.unwrap_or(0);
            state.select_chart_key_mode = row.chart_key_mode;
        }

        fn apply_select_songlist_click_row_state(
            state: &mut SkinDrawState,
            row: &SelectRowSnapshot,
            selected_replay_slot: Option<u8>,
        ) {
            Self::apply_select_songlist_render_row_state(state, row, selected_replay_slot);
        }

        fn click_target_for_destination(
            &self,
            destination: &SkinDestinationDef,
            images: &SkinImageLookup<'_>,
            state: &SkinDrawState,
        ) -> Option<SkinClickTarget> {
            if destination.clickable == Some(false) {
                return None;
            }
            if let Some(event_id) = destination.act {
                return Some(SkinClickTarget::Event { event_id, click: destination.click });
            }
            if let Some(image) = images.get(destination.id.as_str())
                && image.lr2_panel.is_none_or(|panel| {
                    panel == 0
                        || (panel == -1 && state.select_option_panel == 0)
                        || panel == i32::from(state.select_option_panel)
                })
                && destination.clickable.or(image.clickable).unwrap_or(image.act.is_some())
                && let Some(event_id) = image.act
            {
                return Some(SkinClickTarget::Event { event_id, click: image.click });
            }
            let imageset = self.imageset.iter().find(|set| set.id == destination.id)?;
            destination
                .clickable
                .or(imageset.clickable)
                .unwrap_or(imageset.act.is_some())
                .then_some(imageset.act)
                .flatten()
                .map(|event_id| SkinClickTarget::Event { event_id, click: imageset.click })
        }

        fn destination_click_rect(
            &self,
            destination: &SkinDestinationDef,
            enabled_options: &[i32],
            state: &SkinDrawState,
        ) -> Option<Rect> {
            let elapsed = destination_timer_elapsed_ms(destination, state)?;
            let mut frame =
                resolve_destination_frame(destination, elapsed, enabled_options, state)?;
            apply_skin_offset_to_frame(destination, &mut frame, state, false);
            if !destination_mouse_rect_contains(destination, frame, state) {
                return None;
            }
            let mut rect = if destination.detail_menu_center.is_some()
                && let Some(text) = self.text.iter().find(|text| text.id == destination.id)
            {
                skin_text_destination_rect(text, frame, self.w, self.h).0
            } else {
                normalize_skin_frame_rect(frame, self.w, self.h)
            };
            if destination.detail_menu_center.is_some()
                && let Some(clip) = frame.take_clip(self.w, self.h)
            {
                let right = (rect.x + rect.width).min(clip.x + clip.width);
                let bottom = (rect.y + rect.height).min(clip.y + clip.height);
                rect.x = rect.x.max(clip.x);
                rect.y = rect.y.max(clip.y);
                rect.width = right - rect.x;
                rect.height = bottom - rect.y;
            }
            if rect.width <= 0.0 || rect.height <= 0.0 { None } else { Some(rect) }
        }

        fn destination_slider_hit(
            &self,
            slider: &SkinSliderDef,
            destination: &SkinDestinationDef,
            destination_index: usize,
            enabled_options: &[i32],
            state: &SkinDrawState,
            x: f32,
            y: f32,
            dragging: bool,
        ) -> Option<SkinSliderHit> {
            let writer = slider.event.unwrap_or(slider.slider_type);
            if !slider.changeable
                || !(matches!(writer, 1 | 7 | 8 | 17..=19 | 26)
                    || lua_act_callback_id(writer).is_some())
            {
                return None;
            }
            let elapsed = destination_timer_elapsed_ms(destination, state)?;
            let mut frame =
                resolve_destination_frame(destination, elapsed, enabled_options, state)?;
            apply_skin_offset_to_frame(destination, &mut frame, state, false);
            if !dragging && !destination_mouse_rect_contains(destination, frame, state) {
                return None;
            }
            let mouse_x = x.clamp(0.0, 1.0) * self.w as f32;
            let mouse_y = (1.0 - y.clamp(0.0, 1.0)) * self.h as f32;
            let value = if self.lr2 {
                lr2_slider_value_at(slider, frame, mouse_x, mouse_y, dragging)?
            } else {
                slider_value_at(slider, frame, mouse_x, mouse_y, dragging)?
            };
            Some(SkinSliderHit { slider_type: writer, value, destination_index })
        }
    };
}

pub(in crate::skin::document_render) use skin_document_render_select_interaction_methods;
