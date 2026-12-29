macro_rules! skin_document_render_core_resolve_methods {
    () => {
        fn resolve_destination_items(
            &self,
            destination_index: usize,
            destination: &SkinDestinationDef,
            context: DestinationResolveContext<'_, '_>,
        ) -> Option<Vec<SkinRenderItem>> {
            if let Some(chart) = indexed_destination_object(
                &self.lr2_charts,
                context.objects.map(|o| o.lr2_charts),
                |chart| chart.id == destination.id,
            ) {
                let elapsed = destination_timer_elapsed_ms(destination, context.state)?;
                let mut frame = resolve_destination_frame(
                    destination,
                    elapsed,
                    context.enabled_options,
                    context.state,
                )?;
                apply_skin_offset_to_frame(destination, &mut frame, context.state, false);
                let clip = frame.take_clip(self.w, self.h);
                return Some(wrap_skin_destination_clip(
                    lr2_scene::chart_items(self, chart, destination, frame, &context),
                    clip,
                ));
            }
            let DestinationResolveContext {
                cursor_items,
                objects,
                images,
                values,
                enabled_options,
                state,
                text_state,
                sources,
                runtime_graphs,
                cache,
                number_cache,
                prepared_number,
            } = context;
            if let Some(judge_def) =
                indexed_destination_object(&self.judge, objects.map(|o| o.judge), |item| {
                    item.id == destination.id
                })
            {
                // SkinJudge 自身に destination が設定されている場合は、beatoraja の
                // `super.prepare` と同じく外側の timer/op/draw も先に評価する。
                // dst が空なら SkinJudge constructor の既定 destination が残る。
                let clip = if !destination.dst.is_empty() {
                    if !destination_ops_match(destination, enabled_options, state)
                        || !eval_skin_draw_condition(&destination.draw, state)
                    {
                        return None;
                    }
                    let outer_elapsed = destination_timer_elapsed_ms(destination, state)?;
                    let mut frame = resolve_destination_frame(
                        destination,
                        outer_elapsed,
                        enabled_options,
                        state,
                    )?;
                    apply_skin_offset_to_frame(destination, &mut frame, state, false);
                    frame.take_clip(self.w, self.h)
                } else {
                    None
                };
                let region = judge_def.index.clamp(0, MAX_JUDGE_REGIONS as i32 - 1) as usize;
                let elapsed = state.judge_ms[region]?;
                let judge_image_index = state.judge_index[region]?;
                return self
                    .judge_render_items_for_def(
                        judge_def,
                        judge_image_index,
                        state.judge_combo[region],
                        elapsed,
                        sources,
                        state,
                    )
                    .map(|items| wrap_skin_destination_clip(items, clip));
            }

            let value_for_destination = objects
                .map_or_else(|| values.get(&destination.id), |o| o.value.map(|i| &self.value[i]));
            let elapsed = destination_timer_elapsed_ms(destination, state).or_else(|| {
                value_for_destination
                    .filter(|value| {
                        pre_ready_lane_cover_value_destination(destination, value, state)
                    })
                    .map(|_| 0)
            })?;
            let mut frame =
                resolve_destination_frame(destination, elapsed, enabled_options, state)?;
            let is_hidden_cover_destination = indexed_destination_object(
                &self.hidden_cover,
                objects.map(|o| o.hidden_cover),
                |cover| cover.id == destination.id,
            )
            .is_some()
                && !is_lift_lane_cover_id(&destination.id);
            let is_lift_cover_destination = indexed_destination_object(
                &self.lift_cover,
                objects.map(|o| o.lift_cover),
                |cover| cover.id == destination.id,
            )
            .is_some();
            apply_skin_offset_to_frame(destination, &mut frame, state, is_hidden_cover_destination);
            if is_lift_cover_destination
                && !destination_uses_skin_offset(destination, 3)
                && !destination_uses_skin_offset(destination, 3003)
            {
                let id = if destination_is_player2(destination, &frame, state) { 3003 } else { 3 };
                apply_skin_offset_ids_to_frame(
                    &[id],
                    &mut frame,
                    state,
                    false,
                    destination.offset_center,
                );
            }
            if !destination_mouse_rect_contains(destination, frame, state) {
                return None;
            }
            // Resolve once, then exclude clip animation from object geometry caches.
            // Ambient items are built inside this closure, keeping clip outside blur.
            let clip = frame.take_clip(self.w, self.h);
            let mut is_cursor = false;
            let items = (|| {
                if let Some(panel) =
                    indexed_destination_object(&self.panel, objects.map(|o| o.panel), |item| {
                        item.id == destination.id
                    })
                {
                    return Some(skin_panel_render_items(
                        panel,
                        destination,
                        frame,
                        self.w,
                        self.h,
                    ));
                }
                if let Some(visualizer) = indexed_destination_object(
                    &self.hiterror_visualizer,
                    objects.map(|o| o.hiterror_visualizer),
                    |item| item.id == destination.id,
                ) {
                    return Some(self.hiterror_visualizer_render_items(
                        visualizer,
                        sources,
                        destination,
                        frame,
                        state,
                    ));
                }
                if let Some(visualizer) = indexed_destination_object(
                    &self.qwilight_visualizer,
                    objects.map(|o| o.qwilight_visualizer),
                    |item| item.id == destination.id,
                ) {
                    return Some(graph::qwilight_visualizer_items(
                        self,
                        visualizer,
                        destination,
                        frame,
                        state,
                        runtime_graphs.play_note_graphs,
                    ));
                }
                if let Some(visualizer) = indexed_destination_object(
                    &self.timingvisualizer,
                    objects.map(|o| o.timingvisualizer),
                    |item| item.id == destination.id,
                ) {
                    return Some(self.timing_visualizer_render_items(
                        visualizer,
                        sources,
                        destination,
                        frame,
                        state,
                        runtime_graphs.result_timing_points,
                    ));
                }
                if let Some(graph) = indexed_destination_object(
                    &self.timingdistributiongraph,
                    objects.map(|o| o.timingdistributiongraph),
                    |item| item.id == destination.id,
                ) {
                    return Some(self.timing_distribution_graph_render_items(
                        graph,
                        destination,
                        frame,
                        state,
                        runtime_graphs.result_timing_points,
                        runtime_graphs.result_timing_distribution,
                    ));
                }
                if let Some(gauge_graph) = indexed_destination_object(
                    &self.gaugegraph,
                    objects.map(|o| o.gaugegraph),
                    |item| item.id == destination.id,
                ) {
                    return Some(self.gaugegraph_render_items(
                        destination_index,
                        gauge_graph,
                        destination,
                        frame,
                        state,
                        runtime_graphs.result_gauge_graph_points,
                        cache,
                    ));
                }
                if let Some(judge_graph) = indexed_destination_object(
                    &self.judgegraph,
                    objects.map(|o| o.judgegraph),
                    |item| item.id == destination.id,
                ) {
                    let mut items = self.judgegraph_render_items(
                        destination_index,
                        judge_graph,
                        destination,
                        frame,
                        elapsed,
                        state,
                        runtime_graphs,
                        cache,
                    );
                    if state.play_screen && destination.center == 0 {
                        rotate_play_chart(&mut items, frame, self.w, self.h);
                    }
                    return Some(items);
                }
                if let Some(bpm_graph) = indexed_destination_object(
                    &self.bpmgraph,
                    objects.map(|o| o.bpmgraph),
                    |item| item.id == destination.id,
                ) {
                    let mut items = self.bpmgraph_render_items_with_segments(
                        bpm_graph,
                        destination,
                        frame,
                        state,
                        runtime_graphs.play_bpm_graph_segments,
                    );
                    if state.play_screen && destination.center == 0 {
                        rotate_play_chart(&mut items, frame, self.w, self.h);
                    }
                    return Some(items);
                }
                if let Some(pmchara) =
                    indexed_destination_object(&self.pmchara, objects.map(|o| o.pmchara), |item| {
                        item.id == destination.id
                    })
                {
                    return Some(pm_chara_render_items(
                        pmchara,
                        destination,
                        frame,
                        elapsed,
                        state,
                        sources,
                        self.w,
                        self.h,
                    ));
                }
                if let Some(item) =
                    self.direct_source_image_render_item(destination, frame, sources)
                {
                    return Some(wrap_ambient_destination(
                        destination,
                        frame,
                        self.w,
                        self.h,
                        vec![item],
                    ));
                }
                let image = objects.map_or_else(
                    || skin_image_for_destination_id(&destination.id, images),
                    |o| o.image.map(|i| &self.image[i]),
                );
                if image.is_some_and(|image| image.mouse_cursor) {
                    if state.skin_cursor_hidden {
                        return None;
                    }
                    frame.x = frame.x.saturating_add(state.mouse_x?.round() as i32);
                    frame.y = frame.y.saturating_add(state.mouse_y?.round() as i32);
                    is_cursor = true;
                }
                if let Some(items) =
                    self.resolve_image_destination_items(destination, frame, image, state, sources)
                {
                    return items.map(|items| {
                        wrap_ambient_destination(destination, frame, self.w, self.h, items)
                    });
                }

                if let Some(items) = self.resolve_bga_destination_items(destination, frame, state) {
                    return items.map(|items| {
                        wrap_ambient_destination(destination, frame, self.w, self.h, items)
                    });
                }

                // imageset (キービーム・ボム等) を destination 自身のタイマー駆動で描画する。
                // timer が非アクティブな destination は上の skin_timer_elapsed_ms で除外済み。
                if let Some(items) = self.resolve_imageset_destination_items(
                    objects,
                    destination,
                    frame,
                    images,
                    state,
                    sources,
                ) {
                    return items;
                }

                if let Some(value) = value_for_destination {
                    let elapsed = if value.qwilight_animation.is_some() {
                        crate::skin::qwilight_animation::value_elapsed(value, state)
                    } else if destination.lr2_timing {
                        skin_timer_elapsed_ms(value.timer, state).unwrap_or(0).max(0)
                    } else {
                        elapsed
                    };
                    let number = prepared_number.or_else(|| {
                        skin_value_number_at_frame(value, destination, &frame, state)
                    })?;
                    let signed_render = signed_number_render_for_value(value, state);
                    // Evaluate the value callback before consulting the cache: a
                    // stable return value does not imply a side-effect-free closure.
                    if let Some(cache) = cache.map(|cache| &mut cache.numbers).or(number_cache) {
                        return Some(cache.render(
                            self,
                            destination_index,
                            &value.id,
                            number,
                            frame,
                            elapsed,
                            sources,
                            destination.filter != 0,
                            signed_render,
                        ));
                    }
                    return Some(self.value_number_render_items(
                        &value.id,
                        number,
                        ResolvedSkinFrame::default(),
                        frame,
                        elapsed,
                        sources,
                        destination.filter != 0,
                        None,
                        signed_render,
                    ));
                }

                if let Some(graph) =
                    indexed_destination_object(&self.graph, objects.map(|o| o.graph), |item| {
                        item.id == destination.id
                    })
                {
                    return self.graph_render_items(
                        graph,
                        destination,
                        frame,
                        elapsed,
                        state,
                        sources,
                    );
                }

                if let Some(text) =
                    indexed_destination_object(&self.text, objects.map(|o| o.text), |item| {
                        item.id == destination.id
                    })
                    && let Some(item) =
                        self.text_render_item_with_draw_state(text, frame, Some(state), text_state)
                {
                    return Some(vec![item]);
                }

                if let Some(slider) =
                    indexed_destination_object(&self.slider, objects.map(|o| o.slider), |item| {
                        item.id == destination.id
                    })
                    && let Some(item) =
                        self.slider_render_item(slider, destination, frame, state, sources)
                {
                    return Some(vec![item]);
                }

                if self.destination_uses_skin_gauge_overlay_render(destination) {
                    return self.resolve_gauge_destination_items(
                        destination,
                        enabled_options,
                        state,
                        sources,
                        Some(frame),
                    );
                }

                if let Some(item) = special_image_render_item(destination, frame, self.w, self.h) {
                    return Some(vec![item]);
                }

                if let Some(lift_cover) = indexed_destination_object(
                    &self.lift_cover,
                    objects.map(|o| o.lift_cover),
                    |item| item.id == destination.id,
                ) {
                    return self
                        .hidden_cover_render_item(lift_cover, destination, frame, state, sources)
                        .map(|item| vec![item]);
                }
                let hidden_cover = indexed_destination_object(
                    &self.hidden_cover,
                    objects.map(|o| o.hidden_cover),
                    |item| item.id == destination.id,
                )?;
                self.hidden_cover_render_item(hidden_cover, destination, frame, state, sources)
                    .map(|item| vec![item])
            })()?;
            let items = wrap_skin_destination_clip(items, clip);
            if is_cursor {
                // Keep callback order intact. Only the finished commands move to the front.
                cursor_items.extend(items);
                None
            } else {
                Some(items)
            }
        }

        fn resolve_image_destination_items(
            &self,
            destination: &SkinDestinationDef,
            mut frame: ResolvedSkinFrame,
            image: Option<&SkinImageDef>,
            state: &SkinDrawState,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<Option<Vec<SkinRenderItem>>> {
            let image = image?;
            if image.act.is_some_and(|id| {
                (LR2_BUTTON_BASE..=LR2_BUTTON_LAST).contains(&id)
                    && skin_state_event_index(id, state) < 0
            }) {
                return Some(None);
            }
            if self.should_skip_lift_lane_cover_render(destination, image)
                && destination_lift_px(destination, &frame, state) == 0
            {
                return Some(None);
            }
            if let Some((r, g, b)) =
                result_judge_pie_segment_color(destination, image, frame, state)
            {
                frame.r = r;
                frame.g = g;
                frame.b = b;
            }
            let animation_source = image.qwilight_animation.as_ref().and_then(|animation| {
                let elapsed = skin_timer_elapsed_ms(image.timer, state).unwrap_or(0);
                animation
                    .sources
                    .get(crate::skin::qwilight_animation::frame_index(animation, elapsed))
            });
            let Some(source) =
                resolve_document_source(sources, animation_source.unwrap_or(&image.src))
            else {
                return Some(None);
            };
            let pixel_rect = skin_image_pixel_rect(image);
            let Some(mut uv) = skin_image_texture_region_for_destination(
                image,
                destination,
                source.source_size,
                state,
                pixel_rect,
            ) else {
                return Some(None);
            };
            if let Some(animation) = &image.qwilight_animation
                && !crate::skin::qwilight_animation::transform(
                    animation, state, &mut frame, &mut uv,
                )
            {
                return Some(None);
            }
            if self.should_clip_image_at_disappear_line(destination, image)
                && let Some((disappear_line, link_lift)) = self.disappear_line_for_lane_cover_clip()
            {
                clip_skin_cover_to_disappear_line(
                    &mut frame,
                    &mut uv,
                    disappear_line,
                    self.link_lift_for_lane_cover_clip(destination, image, link_lift),
                    state,
                    destination,
                );
                if frame.h <= 0 {
                    return Some(None);
                }
            }
            let (rect, uv) = stretch_skin_image_geometry(
                destination.stretch,
                normalize_skin_frame_rect(frame, self.w, self.h),
                uv,
                source.source_size,
                self.w,
                self.h,
            );
            let mut items = Vec::new();
            // Unbounded Porter-Duff modes replace the destination outside the
            // source bounds too. BoundedCopy (111) deliberately preserves it.
            if matches!(destination.blend, 102 | 103 | 104 | 107 | 110) {
                let x = rect.x.clamp(0.0, 1.0);
                let y = rect.y.clamp(0.0, 1.0);
                let right = (rect.x + rect.width).clamp(0.0, 1.0);
                let bottom = (rect.y + rect.height).clamp(0.0, 1.0);
                for outside in [
                    Rect { x: 0.0, y: 0.0, width: 1.0, height: y },
                    Rect { x: 0.0, y: bottom, width: 1.0, height: 1.0 - bottom },
                    Rect { x: 0.0, y, width: x, height: bottom - y },
                    Rect { x: right, y, width: 1.0 - right, height: bottom - y },
                ] {
                    if outside.width > 0.0 && outside.height > 0.0 {
                        items.push(SkinRenderItem::Image {
                            texture: source.texture,
                            rect: outside,
                            uv,
                            tint: Color::rgba(0.0, 0.0, 0.0, 0.0),
                            blend: BlendMode::Composite(10),
                            scale: SkinImageScale::Stretch,
                            border: None,
                            source_size: Some(source.source_size),
                            sampling: crate::plan::ImageSampling::Nearest,
                        });
                    }
                }
            }
            items.push(skin_image_item_for_frame(
                source.texture,
                rect,
                uv,
                frame,
                destination.center,
                skin_blend_mode(destination.blend),
                Some(source.source_size),
                destination.filter != 0,
            ));
            Some(Some(items))
        }

        fn resolve_bga_destination_items(
            &self,
            destination: &SkinDestinationDef,
            frame: ResolvedSkinFrame,
            state: &SkinDrawState,
        ) -> Option<Option<Vec<SkinRenderItem>>> {
            if !self.bga.as_ref().is_some_and(|bga| bga.id == destination.id) {
                return None;
            }
            if !state.has_bga || !state.bga_enabled {
                return Some(None);
            }

            let rect = normalize_skin_frame_rect(frame, self.w, self.h);
            let blend = frame.blend(skin_blend_mode(destination.blend));
            let destination_tint = Color::rgba(
                frame.r as f32 / 255.0,
                frame.g as f32 / 255.0,
                frame.b as f32 / 255.0,
                frame.destination_alpha(),
            );
            let stretch =
                if destination.stretch < 0 { state.bga_stretch } else { destination.stretch };
            let linear_filter = frame.linear_filter(destination.filter != 0);
            let mut items = Vec::new();
            if let Some(bga) = state.bga_poor {
                items.push(bga_image_item(
                    bga,
                    stretch,
                    rect,
                    multiply_bga_tints(destination_tint, bga),
                    blend,
                    self.w,
                    self.h,
                    linear_filter,
                ));
            } else if let Some(bga) = state.bga_base {
                items.push(bga_image_item(
                    bga,
                    stretch,
                    rect,
                    multiply_bga_tints(destination_tint, bga),
                    blend,
                    self.w,
                    self.h,
                    linear_filter,
                ));
            }

            if state.bga_poor.is_none() {
                for bga in [state.bga_layer, state.bga_layer2].into_iter().flatten() {
                    let layer_blend = if matches!(
                        blend,
                        BlendMode::Add | BlendMode::Subtract | BlendMode::Multiply
                    ) || bga.is_video
                    {
                        blend
                    } else {
                        BlendMode::LayerMask
                    };
                    items.push(bga_image_item(
                        bga,
                        stretch,
                        rect,
                        multiply_bga_tints(destination_tint, bga),
                        layer_blend,
                        self.w,
                        self.h,
                        linear_filter,
                    ));
                }
            }
            if items.is_empty() {
                items.push(SkinRenderItem::Rect {
                    rect,
                    color: Color::rgba(0.0, 0.0, 0.0, frame.a as f32 / 255.0),
                    blend,
                });
            }
            Some(Some(items))
        }

        fn resolve_imageset_destination_items(
            &self,
            objects: Option<&DestinationObjectIndices>,
            destination: &SkinDestinationDef,
            frame: ResolvedSkinFrame,
            images: &SkinImageLookup<'_>,
            state: &SkinDrawState,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<Option<Vec<SkinRenderItem>>> {
            let imageset =
                indexed_destination_object(&self.imageset, objects.map(|o| o.imageset), |set| {
                    set.id == destination.id
                })?;
            let image_id = if let Some(property) = &imageset.value {
                let Some(index) =
                    skin_integer_property(property, state).filter(|index| *index >= 0)
                else {
                    return Some(None);
                };
                let index = usize::try_from(index)
                    .ok()
                    .filter(|index| *index < imageset.images.len())
                    .unwrap_or(0);
                imageset.images.get(index).cloned()
            } else if let Some(index) = skin_state_imageset_index(imageset.ref_id, state) {
                imageset.images.get(index.min(imageset.images.len().saturating_sub(1))).cloned()
            } else {
                let judge_index = SkinKeyProperty::Judge
                    .lane(imageset.ref_id, state.layout_key_mode())
                    .and_then(|lane| state.lane_judge[lane.index()]);
                imageset_image_for_index(imageset, judge_index)
            };
            let Some(image_id) = image_id else {
                return Some(None);
            };
            let Some(image) = images.get(image_id.as_str()) else {
                return Some(None);
            };
            let Some(source) = resolve_document_source(sources, &image.src) else {
                return Some(None);
            };
            let Some(uv) = skin_image_texture_region_for_destination(
                image,
                destination,
                source.source_size,
                state,
                skin_image_pixel_rect(image),
            ) else {
                return Some(None);
            };
            let (rect, uv) = stretch_skin_image_geometry(
                destination.stretch,
                normalize_skin_frame_rect(frame, self.w, self.h),
                uv,
                source.source_size,
                self.w,
                self.h,
            );
            Some(Some(vec![skin_image_item_for_frame(
                source.texture,
                rect,
                uv,
                frame,
                destination.center,
                skin_blend_mode(destination.blend),
                Some(source.source_size),
                destination.filter != 0,
            )]))
        }

        fn resolve_offset_destination_items(
            &self,
            destination: &SkinDestinationDef,
            offset: (i32, i32),
            images: &SkinImageLookup<'_>,
            enabled_options: &[i32],
            state: &SkinDrawState,
            text_state: &SkinTextState<'_>,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<Vec<SkinRenderItem>> {
            if !destination_ops_match(destination, enabled_options, state)
                || !eval_skin_draw_condition(&destination.draw, state)
            {
                return None;
            }
            let elapsed = destination_timer_elapsed_ms(destination, state)?;
            let mut frame =
                resolve_destination_frame(destination, elapsed, enabled_options, state)?;
            frame.x += offset.0;
            frame.y += offset.1;
            apply_skin_offset_to_frame(destination, &mut frame, state, false);

            if let Some(panel) = self.panel.iter().find(|panel| panel.id == destination.id) {
                return Some(skin_panel_render_items(panel, destination, frame, self.w, self.h));
            }

            if let Some(image) = skin_image_for_destination_id(destination.id.as_str(), images) {
                if self.should_skip_lift_lane_cover_render(destination, image)
                    && destination_lift_px(destination, &frame, state) == 0
                {
                    return None;
                }
                let source = resolve_document_source(sources, &image.src)?;
                let pixel_rect = skin_image_pixel_rect(image);
                let mut uv = skin_image_texture_region_for_destination(
                    image,
                    destination,
                    source.source_size,
                    state,
                    pixel_rect,
                )?;
                if self.should_clip_image_at_disappear_line(destination, image)
                    && let Some((disappear_line, link_lift)) =
                        self.disappear_line_for_lane_cover_clip()
                {
                    clip_skin_cover_to_disappear_line(
                        &mut frame,
                        &mut uv,
                        disappear_line,
                        self.link_lift_for_lane_cover_clip(destination, image, link_lift),
                        state,
                        destination,
                    );
                    if frame.h <= 0 {
                        return None;
                    }
                }
                let (rect, uv) = stretch_skin_image_geometry(
                    destination.stretch,
                    normalize_skin_frame_rect(frame, self.w, self.h),
                    uv,
                    source.source_size,
                    self.w,
                    self.h,
                );
                return Some(vec![skin_image_item_for_frame(
                    source.texture,
                    rect,
                    uv,
                    frame,
                    destination.center,
                    skin_blend_mode(destination.blend),
                    Some(source.source_size),
                    destination.filter != 0,
                )]);
            }

            if let Some(value) = self.value.iter().find(|value| value.id == destination.id) {
                let elapsed = if value.qwilight_animation.is_some() {
                    crate::skin::qwilight_animation::value_elapsed(value, state)
                } else if destination.lr2_timing {
                    skin_timer_elapsed_ms(value.timer, state).unwrap_or(0).max(0)
                } else {
                    elapsed
                };
                let number = skin_value_number_at_frame(value, destination, &frame, state)?;
                let signed_render = signed_number_render_for_value(value, state);
                return Some(self.value_number_render_items(
                    &value.id,
                    number,
                    ResolvedSkinFrame::default(),
                    frame,
                    elapsed,
                    sources,
                    destination.filter != 0,
                    None,
                    signed_render,
                ));
            }

            if let Some(graph) = self.graph.iter().find(|graph| graph.id == destination.id)
                && let Some(items) =
                    self.graph_render_items(graph, destination, frame, elapsed, state, sources)
            {
                return Some(items);
            }

            if let Some(text) = self.text.iter().find(|text| text.id == destination.id)
                && let Some(item) =
                    self.text_render_item_with_draw_state(text, frame, Some(state), text_state)
            {
                return Some(vec![item]);
            }

            None
        }
    };
}

pub(in crate::skin::document_render) use skin_document_render_core_resolve_methods;
