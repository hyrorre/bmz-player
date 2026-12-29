macro_rules! skin_document_render_graph_image_methods {
    () => {
        fn direct_source_image_render_item(
            &self,
            destination: &SkinDestinationDef,
            frame: ResolvedSkinFrame,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<SkinRenderItem> {
            let source_id = beatoraja_direct_image_source_id(&destination.id)?;
            let source = resolve_document_source(sources, &source_id)?;
            let uv = TextureRegion { x: 0.0, y: 0.0, width: 1.0, height: 1.0 };
            let (rect, uv) = stretch_skin_image_geometry(
                destination.stretch,
                normalize_skin_frame_rect(frame, self.w, self.h),
                uv,
                source.source_size,
                self.w,
                self.h,
            );
            Some(skin_image_item_for_frame(
                source.texture,
                rect,
                uv,
                frame,
                destination.center,
                skin_blend_mode(destination.blend),
                Some(source.source_size),
                destination.filter != 0,
            ))
        }

        fn slider_render_item(
            &self,
            slider: &SkinSliderDef,
            destination: &SkinDestinationDef,
            frame: ResolvedSkinFrame,
            state: &SkinDrawState,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<SkinRenderItem> {
            // Resolve once before applying travel. Type 5 defaults to 2P,
            // but explicit ownership also controls the linked LIFT clip.
            let second = state.local_player().is_some()
                && match destination.bmz_battle_side {
                    1 => false,
                    2 => true,
                    _ => {
                        slider.slider_type == 5
                            || destination_is_player2(destination, &frame, state)
                    }
                };
            let progress = if matches!(slider.slider_type, 4 | 5)
                && slider.value.is_none()
                && slider.value_expr.trim().is_empty()
                && state.local_player().is_some()
            {
                // An explicit 1P owner also overrides type 5's default side.
                skin_slider_progress_by_type(if second { 5 } else { 4 }, state)?
            } else {
                skin_slider_progress(slider, state)?
            };
            let source = sources.get(&slider.src)?;
            let source_width = source.source_size.width.max(1.0);
            let source_height = source.source_size.height.max(1.0);
            let (source_x, source_y, source_rect_width, source_rect_height) =
                resolve_skin_image_pixel_rect(
                    (slider.x, slider.y, slider.w, slider.h),
                    source_width,
                    source_height,
                );
            if source_rect_width <= 0 || source_rect_height <= 0 {
                return None;
            }

            // beatoraja JsonSkinObjectLoader splits SkinSlider's source rectangle into
            // divx*divy TextureRegions before SkinSourceImage applies timer/cycle.
            let divx = slider.divx.max(1).min(source_rect_width);
            let divy = slider.divy.max(1).min(source_rect_height);
            let frame_count = i64::from(divx) * i64::from(divy);
            let source_elapsed_ms = skin_timer_elapsed_ms(slider.timer, state).unwrap_or(0).max(0);
            let source_frame = skin_source_image_animation_frame_index(
                frame_count,
                slider.cycle,
                source_elapsed_ms,
            );
            let source_column = (source_frame % i64::from(divx)) as i32;
            let source_row = (source_frame / i64::from(divx)) as i32;
            let cell_width = source_rect_width / divx;
            let cell_height = source_rect_height / divy;
            let mut uv = skin_image_texture_region_for_pixel_bounds(
                (source_x + source_column * cell_width) as f32,
                (source_y + source_row * cell_height) as f32,
                cell_width as f32,
                cell_height as f32,
                source_width,
                source_height,
            );

            let mut frame = frame;
            let offset = (slider.range as f32 * progress).round() as i32;
            match slider.angle {
                0 => frame.y += offset,
                1 => frame.x += offset,
                2 => frame.y -= offset,
                3 => frame.x -= offset,
                _ => {}
            }
            if (slider.slider_type == 4
                || (slider.slider_type == 5 && state.local_player().is_some()))
                && let Some((disappear_line, link_lift)) = self.disappear_line_for_lane_cover_clip()
            {
                let lift = if !link_lift {
                    0
                } else if second {
                    state.second_offsets_px[0]
                } else {
                    state.offset_lift_px
                };
                clip_skin_cover_with_lift(&mut frame, &mut uv, disappear_line, lift);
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
            Some(skin_image_item_for_frame(
                source.texture,
                rect,
                uv,
                frame,
                destination.center,
                skin_blend_mode(destination.blend),
                Some(source.source_size),
                destination.filter != 0,
            ))
        }

        fn hidden_cover_render_item(
            &self,
            cover: &SkinHiddenCoverDef,
            destination: &SkinDestinationDef,
            frame: ResolvedSkinFrame,
            state: &SkinDrawState,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<SkinRenderItem> {
            let source = sources.get(&cover.src)?;
            let source_width = source.source_size.width.max(1.0);
            let source_height = source.source_size.height.max(1.0);
            let mut frame = frame;
            let mut uv = TextureRegion {
                x: cover.x as f32 / source_width,
                y: cover.y as f32 / source_height,
                width: cover.w as f32 / source_width,
                height: cover.h as f32 / source_height,
            };
            clip_skin_cover_to_disappear_line(
                &mut frame,
                &mut uv,
                cover.disappear_line,
                cover.is_disappear_line_link_lift,
                state,
                destination,
            );
            if frame.h <= 0 {
                return None;
            }
            let (rect, uv) = stretch_skin_image_geometry(
                destination.stretch,
                normalize_skin_frame_rect(frame, self.w, self.h),
                uv,
                source.source_size,
                self.w,
                self.h,
            );
            Some(SkinRenderItem::Image {
                texture: source.texture,
                rect,
                uv,
                tint: Color::rgba(
                    frame.r as f32 / 255.0,
                    frame.g as f32 / 255.0,
                    frame.b as f32 / 255.0,
                    frame.destination_alpha(),
                ),
                blend: frame.blend(skin_blend_mode(destination.blend)),
                scale: SkinImageScale::Stretch,
                border: None,
                source_size: Some(source.source_size),
                sampling: frame.linear_filter(destination.filter != 0).into(),
            })
        }

        fn graph_render_items(
            &self,
            graph: &SkinGraphDef,
            destination: &SkinDestinationDef,
            frame: ResolvedSkinFrame,
            elapsed: i32,
            state: &SkinDrawState,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<Vec<SkinRenderItem>> {
            if let Some(distribution) = graph.distribution {
                use bmz_skin_document::SkinGraphDistribution;
                let counts: &[u32] = match distribution {
                    SkinGraphDistribution::CurrentFolderLamp => {
                        state.select_current_folder_lamp_counts.as_ref()?
                    }
                    SkinGraphDistribution::CurrentFolderScoreRank => {
                        state.select_current_folder_score_rank_counts.as_ref()?
                    }
                };
                return Some(self.select_bar_graph_render_items(
                    SelectBarGraph::Distribution(counts),
                    graph,
                    destination,
                    frame,
                    elapsed,
                    state,
                    sources,
                ));
            }
            let source = sources.get(&graph.src)?;
            let (fill_multiplier, uv_ratio) = graph_fill_dimensions(graph, state);
            let fill_from_right = frame.w < 0;
            let source_w = source.source_size.width.max(1.0);
            let source_h = source.source_size.height.max(1.0);
            let graph_w = if graph.w == -1 { source_w.round() as i32 } else { graph.w };
            let graph_h = if graph.h == -1 { source_h.round() as i32 } else { graph.h };
            let divx = graph.divx.max(1);
            let divy = graph.divy.max(1);
            let cell_w = graph_w / divx;
            let cell_h = graph_h / divy;
            let source_elapsed_ms =
                skin_timer_elapsed_ms(graph.timer.filter(|timer| *timer > 0), state)
                    .unwrap_or(0)
                    .max(0);
            let source_frame = skin_source_image_animation_frame_index(
                i64::from(divx) * i64::from(divy),
                graph.cycle,
                source_elapsed_ms,
            );
            let column = (source_frame % i64::from(divx)) as i32;
            let row = (source_frame / i64::from(divx)) as i32;
            let base_uv = skin_image_texture_region_for_pixel_bounds(
                graph.x.saturating_add(column * cell_w) as f32,
                graph.y.saturating_add(row * cell_h) as f32,
                cell_w as f32,
                cell_h as f32,
                source_w,
                source_h,
            );
            // SkinGraph clips the selected sprite in whole source pixels.
            // Keep the existing fractional UVs for unsplit graph textures.
            let source_fill = |cell: i32| {
                let span = cell as f32 * uv_ratio;
                if divx > 1 || divy > 1 { span.trunc() } else { span }
            };
            let dst = normalize_skin_frame_rect(frame, self.w, self.h);
            let (rect, uv) = if graph.angle == 1 {
                // vertical: fill from bottom up
                let clipped_h = dst.height * fill_multiplier;
                let source_h_fill = source_fill(cell_h);
                (
                    Rect { y: dst.y + dst.height - clipped_h, height: clipped_h, ..dst },
                    TextureRegion {
                        y: base_uv.y + (cell_h as f32 - source_h_fill) / source_h,
                        height: source_h_fill / source_h,
                        ..base_uv
                    },
                )
            } else {
                // horizontal: positive destinations fill from left. beatoraja keeps a
                // negative destination width and therefore fills leftwards from the
                // destination x; after rect normalization that is the right edge.
                let clipped_w = dst.width * fill_multiplier;
                (
                    Rect {
                        x: if fill_from_right { dst.x + dst.width - clipped_w } else { dst.x },
                        width: clipped_w,
                        ..dst
                    },
                    TextureRegion { width: source_fill(cell_w) / source_w, ..base_uv },
                )
            };
            if rect.width <= 0.0 || rect.height <= 0.0 {
                return None;
            }
            Some(vec![SkinRenderItem::Image {
                texture: source.texture,
                rect,
                uv,
                tint: Color::rgba(
                    frame.r as f32 / 255.0,
                    frame.g as f32 / 255.0,
                    frame.b as f32 / 255.0,
                    frame.destination_alpha(),
                ),
                blend: frame.blend(skin_blend_mode(destination.blend)),
                scale: SkinImageScale::Stretch,
                border: None,
                source_size: Some(source.source_size),
                sampling: frame.linear_filter(false).into(),
            }])
        }
    };
}

pub(in crate::skin::document_render) use skin_document_render_graph_image_methods;
