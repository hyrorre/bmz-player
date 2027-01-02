use crate::skin::{
    SkinDestinationDef, SkinDocument, SkinDocumentRenderInternal, SkinDstEntry, SkinImageLookup,
    destination_has_clip, skin_image_for_destination_id,
};

pub(in crate::skin) fn static_image_destination_cacheable(
    document: &SkinDocument,
    destination: &SkinDestinationDef,
    images: &SkinImageLookup<'_>,
) -> bool {
    destination.id != "judge_graph"
        && fixed_image_destination_cacheable(document, destination, images)
}

pub(in crate::skin::document_render) fn fixed_image_destination_cacheable(
    document: &SkinDocument,
    destination: &SkinDestinationDef,
    images: &SkinImageLookup<'_>,
) -> bool {
    if document.lr2_charts.iter().any(|chart| chart.id == destination.id)
        || !destination.op.is_empty()
        || !destination.op_expr.is_empty()
        || !destination.lr2_not.is_empty()
        || !destination.draw.trim().is_empty()
        || destination.timer.is_some()
        || !destination.timer_expr.is_empty()
        || destination.loop_time.is_some()
        || destination.offset != 0
        || !destination.offsets.is_empty()
        || destination.mouse_rect.is_some()
        || destination_has_clip(destination)
    {
        return false;
    }
    let [SkinDstEntry::Frame(frame)] = destination.dst.as_slice() else {
        return false;
    };
    if frame.time.unwrap_or(0) != 0 || frame.h_expr.is_some() {
        return false;
    }
    let Some(image) = skin_image_for_destination_id(destination.id.as_str(), images) else {
        return false;
    };
    image.cycle <= 0
        && !image.mouse_cursor
        && image.qwilight_animation.is_none()
        && image.ref_id == 0
        && image.act.is_none_or(|id| bmz_skin_document::lua_act_callback_id(id).is_some())
        && !matches!(image.src.as_str(), "100" | "101" | "102")
        && !document.should_clip_image_at_disappear_line(destination, image)
        && !document.should_skip_lift_lane_cover_render(destination, image)
}

macro_rules! skin_document_render_core_static_public_methods {
    () => {
        fn static_image_render_items(
            &self,
            sources: &HashMap<String, SkinDocumentTexture>,
            state: &SkinDrawState,
        ) -> Vec<SkinRenderItem> {
            self.static_render_items(sources, state, &SkinTextState::default())
        }

        fn static_render_items(
            &self,
            sources: &HashMap<String, SkinDocumentTexture>,
            state: &SkinDrawState,
            text_state: &SkinTextState<'_>,
        ) -> Vec<SkinRenderItem> {
            self.static_render_items_with_graphs(
                sources,
                state,
                text_state,
                SkinRuntimeGraphs::from_document(self),
            )
        }

        /// 静的 destination を `{"id":"notes"}` マーカーと `timer: 3` で3分割して描画アイテムを返す。
        /// 戻り値 `.0` はノーツより背面、`.1` はノーツより前面、`.2` は FAILED オーバーレイ。
        fn static_render_items_split(
            &self,
            sources: &HashMap<String, SkinDocumentTexture>,
            state: &SkinDrawState,
            text_state: &SkinTextState<'_>,
        ) -> (Vec<SkinRenderItem>, Vec<SkinRenderItem>, Vec<SkinRenderItem>) {
            self.static_render_items_split_with_graphs(
                sources,
                state,
                text_state,
                SkinRuntimeGraphs::from_document(self),
                None,
            )
        }
    };
}

pub(in crate::skin::document_render) use skin_document_render_core_static_public_methods;

macro_rules! skin_document_render_core_static_methods {
    () => {
        fn static_render_items_with_graphs(
            &self,
            sources: &HashMap<String, SkinDocumentTexture>,
            state: &SkinDrawState,
            text_state: &SkinTextState<'_>,
            runtime_graphs: SkinRuntimeGraphs<'_>,
        ) -> Vec<SkinRenderItem> {
            self.static_render_items_with_graphs_cached(
                sources,
                state,
                text_state,
                runtime_graphs,
                None,
            )
        }

        fn static_render_items_with_graphs_cached(
            &self,
            sources: &HashMap<String, SkinDocumentTexture>,
            state: &SkinDrawState,
            text_state: &SkinTextState<'_>,
            runtime_graphs: SkinRuntimeGraphs<'_>,
            cache: Option<&mut ResultRenderCache>,
        ) -> Vec<SkinRenderItem> {
            let (mut behind, front, failed_overlay) = self.static_render_items_split_with_graphs(
                sources,
                state,
                text_state,
                runtime_graphs,
                cache,
            );
            behind.extend(front);
            behind.extend(failed_overlay);
            behind
        }

        fn static_render_items_split_with_graphs(
            &self,
            sources: &HashMap<String, SkinDocumentTexture>,
            state: &SkinDrawState,
            text_state: &SkinTextState<'_>,
            runtime_graphs: SkinRuntimeGraphs<'_>,
            mut cache: Option<&mut ResultRenderCache>,
        ) -> (Vec<SkinRenderItem>, Vec<SkinRenderItem>, Vec<SkinRenderItem>) {
            with_lua_render_state(state, || {
                let planning = cache.as_deref_mut().map(|cache| cache.cached_planning(self));
                let images = planning.as_ref().map_or_else(
                    || self.image_map().into(),
                    |p| SkinObjectLookup::Indexed {
                        items: &self.image,
                        indices: &p.objects.images,
                    },
                );
                let values = planning.as_ref().map_or_else(
                    || {
                        SkinObjectLookup::Direct(
                            self.value.iter().map(|v| (v.id.as_str(), v)).collect(),
                        )
                    },
                    |p| SkinObjectLookup::Indexed {
                        items: &self.value,
                        indices: &p.objects.values,
                    },
                );
                let enabled_options_storage =
                    if planning.is_none() { self.enabled_options() } else { Vec::new() };
                let enabled_options: &[i32] =
                    planning.as_ref().map_or(enabled_options_storage.as_slice(), |planning| {
                        planning.enabled_options.as_ref()
                    });
                let mut behind = Vec::new();
                let mut cursor_items = Vec::new();
                let mut front = Vec::new();
                let mut failed_overlay = Vec::new();
                let mut after_notes_marker = false;
                let destinations = if planning.is_none() {
                    self.all_destinations(enabled_options)
                } else {
                    Vec::new()
                };
                let destination_count = planning
                    .as_ref()
                    .map_or(destinations.len(), |planning| planning.destinations.len());
                if state.result_failed.is_some()
                    && let Some(cache) = cache.as_deref_mut()
                {
                    // All segments share counts and the judge_graph image source.
                    // Validate once per frame, not once for every half-degree slice.
                    let source = skin_image_for_destination_id("judge_graph", &images)
                        .and_then(|image| resolve_document_source(sources, &image.src));
                    cache.prepare_judge_pie(state.judge_counts, source);
                }
                let mut second_result = None;
                for index in 0..destination_count {
                    let Some(destination) = planning
                        .as_ref()
                        .and_then(|planning| planning.destinations.get(index).copied())
                        .and_then(|destination| destination.resolve(self))
                        .or_else(|| destinations.get(index).copied())
                    else {
                        continue;
                    };
                    // `{"id":"notes"}` はノーツ描画位置マーカー。以降の destination はノーツ前面に積む。
                    if destination.id == notes_marker_id(self) {
                        after_notes_marker = true;
                        continue;
                    }
                    let second = destination.bmz_battle_side == 2
                        && state.result_failed.is_some()
                        && state.local_player().is_some();
                    let state = if second {
                        let Some(other) = second_result
                            .get_or_insert_with(|| state.second_result_state())
                            .as_deref()
                        else {
                            continue;
                        };
                        other
                    } else {
                        state
                    };
                    // Result graph and pie caches are keyed to the primary player's history.
                    let mut cache = if second { None } else { cache.as_deref_mut() };
                    let runtime_graphs = if second {
                        state
                            .local_player()
                            .and_then(|p| p.graph.as_deref())
                            .map(SkinRuntimeGraphs::from_result_graph)
                            .unwrap_or_else(|| SkinRuntimeGraphs::from_document(self))
                    } else {
                        runtime_graphs
                    };
                    let prepared_number = prepare_lua_number_for_destination(
                        values.get(destination.id.as_str()),
                        state,
                    );
                    if matches!(prepared_number, Some(None)) {
                        continue;
                    }
                    let prepared_number = prepared_number.flatten();
                    if (!destination.op.is_empty()
                        || !destination.op_expr.is_empty()
                        || !destination.lr2_not.is_empty())
                        && !destination_ops_match(destination, enabled_options, state)
                    {
                        continue;
                    }
                    if !destination.draw.trim().is_empty()
                        && !eval_skin_draw_condition(&destination.draw, state)
                    {
                        continue;
                    }
                    let mut pie_clip = None;
                    let mut build_pie = || {
                        self.result_judge_pie_destination_item(
                            destination,
                            &images,
                            enabled_options,
                            state,
                            sources,
                            &mut pie_clip,
                        )
                    };
                    let pie_item = if destination.id == "judge_graph"
                        && !destination_has_clip(destination)
                        && state.result_failed.is_some()
                        && state.elapsed_ms >= 0
                        && let Some(cache) = cache.as_deref_mut()
                    {
                        if let Some(item) = cache.judge_pie_item(index) {
                            item.clone()
                        } else {
                            let item = build_pie();
                            if core::fixed_image_destination_cacheable(self, destination, &images)
                                && !self.hidden_cover.iter().any(|cover| cover.id == destination.id)
                            {
                                cache.cache_judge_pie_item(index, item.clone());
                            }
                            item
                        }
                    } else {
                        build_pie()
                    };
                    if let Some(item) = pie_item {
                        let target = destination_render_layer(
                            destination.timer,
                            after_notes_marker,
                            &mut behind,
                            &mut front,
                            &mut failed_overlay,
                        );
                        target.extend(wrap_skin_destination_clip(vec![item], pie_clip));
                        continue;
                    }
                    if self.destination_uses_skin_gauge_bar_render(destination) {
                        if let Some(items) = self.resolve_gauge_destination_items(
                            destination,
                            enabled_options,
                            state,
                            sources,
                            None,
                        ) {
                            let target = destination_render_layer(
                                destination.timer,
                                after_notes_marker,
                                &mut behind,
                                &mut front,
                                &mut failed_overlay,
                            );
                            target.extend(items);
                        }
                        continue;
                    }
                    let cached_items = if planning
                        .as_ref()
                        .is_some_and(|p| p.destination_objects[index].static_image)
                    {
                        cache.as_deref_mut().map(|cache| {
                            cache.cached_static_image_items(index, || {
                                Arc::from(
                                    self.resolve_destination_items(
                                        index,
                                        destination,
                                        DestinationResolveContext {
                                            cursor_items: &mut cursor_items,
                                            objects: planning
                                                .as_ref()
                                                .map(|p| &p.destination_objects[index]),
                                            images: &images,
                                            values: &values,
                                            enabled_options,
                                            state,
                                            text_state,
                                            sources,
                                            runtime_graphs,
                                            cache: None,
                                            number_cache: None,
                                            prepared_number,
                                        },
                                    )
                                    .unwrap_or_default(),
                                )
                            })
                        })
                    } else {
                        None
                    };
                    let owned_items = if cached_items.is_none() {
                        self.resolve_destination_items(
                            index,
                            destination,
                            DestinationResolveContext {
                                cursor_items: &mut cursor_items,
                                objects: planning.as_ref().map(|p| &p.destination_objects[index]),
                                images: &images,
                                values: &values,
                                enabled_options,
                                state,
                                text_state,
                                sources,
                                runtime_graphs,
                                cache: cache.as_deref_mut(),
                                number_cache: None,
                                prepared_number,
                            },
                        )
                    } else {
                        None
                    };
                    if let Some(items) = cached_items.as_deref().or(owned_items.as_deref()) {
                        let target = destination_render_layer(
                            destination.timer,
                            after_notes_marker,
                            &mut behind,
                            &mut front,
                            &mut failed_overlay,
                        );
                        target.extend(items.iter().cloned());
                    }
                }
                if let Some(cache) = cache {
                    cache.cursor_drawn = !cursor_items.is_empty();
                }
                failed_overlay.extend(cursor_items);
                (behind, front, failed_overlay)
            })
        }
    };
}

pub(in crate::skin::document_render) use skin_document_render_core_static_methods;
