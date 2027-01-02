use super::*;

// Graphs consist of solid rectangles, not image quads. Rotate in canvas
// pixels before normalizing, so non-square canvases preserve chip sizes.
fn rotate_play_chart(
    items: &mut [SkinRenderItem],
    frame: ResolvedSkinFrame,
    width: u32,
    height: u32,
) {
    if frame.angle.rem_euclid(360) != 90 {
        return;
    }
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    let cx = frame.x as f32 + frame.w as f32 * 0.5;
    let cy = h - frame.y as f32 - frame.h as f32 * 0.5;
    let rotate = |r: &mut Rect| {
        *r = Rect {
            x: (cx + r.y * h - cy) / w,
            y: (cy + cx - (r.x + r.width) * w) / h,
            width: r.height * h / w,
            height: r.width * w / h,
        };
    };
    for item in items {
        match item {
            SkinRenderItem::Rect { rect, .. } => rotate(rect),
            SkinRenderItem::RectBatch { rects, cache } => {
                // The original batch may be shared with unrotated destinations.
                *cache = None;
                for chip in std::sync::Arc::make_mut(rects) {
                    rotate(&mut chip.rect);
                }
            }
            _ => {}
        }
    }
}

mod number_cells;
mod songlist_banner;
mod songlist_fields;
mod songlist_parts;
pub(in crate::skin) use songlist_parts::SongListBarParts;

pub(in crate::skin) enum SelectBarGraph<'a> {
    Distribution(&'a [u32]),
    TaskProgress(crate::scene::SelectRowTaskProgress),
}

/// SkinDocumentの描画・hit test・レーン寸法を利用する公開API。
/// destination解決やcache構築の詳細はskinモジュール内の評価traitに置く。
pub trait SkinDocumentRenderExt {
    fn static_image_render_items(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        state: &SkinDrawState,
    ) -> Vec<SkinRenderItem>;

    fn static_render_items(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        state: &SkinDrawState,
        text_state: &SkinTextState<'_>,
    ) -> Vec<SkinRenderItem>;

    fn static_render_items_split(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        state: &SkinDrawState,
        text_state: &SkinTextState<'_>,
    ) -> (Vec<SkinRenderItem>, Vec<SkinRenderItem>, Vec<SkinRenderItem>);

    fn select_render_items(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        snapshot: &SelectSnapshot,
    ) -> Vec<SkinRenderItem>;

    fn select_render_items_with_dynamic_timers(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        snapshot: &SelectSnapshot,
        dynamic_timers: Option<&mut DynamicTimerRuntime>,
        settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
        lua_draw_runtime: Option<Arc<dyn SkinLuaDrawRuntime>>,
    ) -> Vec<SkinRenderItem>;

    fn select_search_input_rect(
        &self,
        snapshot: &SelectSnapshot,
        settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
    ) -> Option<Rect>;

    fn select_click_hit(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        snapshot: &SelectSnapshot,
        settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
        x: f32,
        y: f32,
    ) -> Option<SkinClickHit> {
        self.select_click_hit_with_lua(sources, snapshot, settings_dest_index, None, x, y)
    }

    /// Lua `draw` callbacks and custom timers use the last drawn frame.
    fn select_click_hit_with_lua(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        snapshot: &SelectSnapshot,
        settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
        lua_draw_runtime: Option<&Arc<dyn SkinLuaDrawRuntime>>,
        x: f32,
        y: f32,
    ) -> Option<SkinClickHit>;

    fn result_click_hit(&self, state: &SkinDrawState, x: f32, y: f32) -> Option<SkinClickHit>;

    fn result_slider_hit(&self, state: &SkinDrawState, x: f32, y: f32) -> Option<SkinSliderHit>;

    /// The value of the result slider captured at the start of a drag.
    fn result_slider_drag(
        &self,
        state: &SkinDrawState,
        target: SkinSliderHit,
        x: f32,
        y: f32,
    ) -> Option<SkinSliderHit>;

    fn select_slider_hit(
        &self,
        snapshot: &SelectSnapshot,
        settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
        x: f32,
        y: f32,
    ) -> Option<SkinSliderHit>;

    /// Whether the point is over the visible embedded skin settings of an LR2
    /// select skin: the rows (texts 100..119), customize buttons (220..229) and
    /// the list's slider (type 7) with its travel.
    fn select_lr2_skin_settings_contains(
        &self,
        snapshot: &SelectSnapshot,
        settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
        x: f32,
        y: f32,
    ) -> bool;

    /// The value of the slider captured at the start of a drag.
    fn select_slider_drag(
        &self,
        snapshot: &SelectSnapshot,
        settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
        target: SkinSliderHit,
        x: f32,
        y: f32,
    ) -> Option<SkinSliderHit>;

    fn note_lane_area(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        enabled_options: &[i32],
    ) -> Option<Rect>;

    fn primary_note_lane_height_px(&self) -> Option<i32>;

    fn judge_render_items(
        &self,
        judge: &str,
        combo: u32,
        elapsed_ms: i32,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<Vec<SkinRenderItem>>;

    fn judge_render_items_for_def(
        &self,
        judge: &SkinJudgeDef,
        judge_index: usize,
        combo: u32,
        elapsed_ms: i32,
        sources: &HashMap<String, SkinDocumentTexture>,
        state: &SkinDrawState,
    ) -> Option<Vec<SkinRenderItem>>;
}

/// 描画評価の内部処理。runtime cacheやlookup型を公開APIへ露出させない。
/// The songlist entry list (`listoff`, `lamp`, ...) and the entry index that drew
/// a songlist item. LR2 song bar parts are drawn at their own DST positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SongListPartKey {
    pub(super) part: &'static str,
    pub(super) index: usize,
    pub(super) order: Option<usize>,
}

impl SongListPartKey {
    pub(super) fn matches(self, part: &SkinLr2BarPartDef) -> bool {
        if part.order.is_some() {
            self.order == part.order
        } else {
            self.part == part.part && part.indices.contains(&self.index)
        }
    }
}

/// The LR2 song bar parts that have their own songlist marker.
pub(super) fn songlist_bar_part_markers(
    document: &SkinDocument,
    enabled_options: &[i32],
) -> Vec<SkinLr2BarPartDef> {
    document
        .all_destinations(enabled_options)
        .into_iter()
        .filter_map(|destination| destination.lr2_bar_part.clone())
        .collect()
}

pub(super) trait SkinDocumentRenderInternal {
    fn static_render_items_with_graphs(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        state: &SkinDrawState,
        text_state: &SkinTextState<'_>,
        runtime_graphs: SkinRuntimeGraphs<'_>,
    ) -> Vec<SkinRenderItem>;

    fn static_render_items_with_graphs_cached(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        state: &SkinDrawState,
        text_state: &SkinTextState<'_>,
        runtime_graphs: SkinRuntimeGraphs<'_>,
        cache: Option<&mut ResultRenderCache>,
    ) -> Vec<SkinRenderItem>;

    fn static_render_items_split_with_graphs(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        state: &SkinDrawState,
        text_state: &SkinTextState<'_>,
        runtime_graphs: SkinRuntimeGraphs<'_>,
        cache: Option<&mut ResultRenderCache>,
    ) -> (Vec<SkinRenderItem>, Vec<SkinRenderItem>, Vec<SkinRenderItem>);

    fn result_judge_pie_destination_item(
        &self,
        destination: &SkinDestinationDef,
        images: &SkinImageLookup<'_>,
        enabled_options: &[i32],
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
        clip: &mut Option<Rect>,
    ) -> Option<SkinRenderItem>;

    fn disappear_line_for_lane_cover_clip(&self) -> Option<(i32, bool)>;

    fn should_clip_image_at_disappear_line(
        &self,
        destination: &SkinDestinationDef,
        image: &SkinImageDef,
    ) -> bool;

    fn should_skip_lift_lane_cover_render(
        &self,
        destination: &SkinDestinationDef,
        image: &SkinImageDef,
    ) -> bool;

    fn link_lift_for_lane_cover_clip(
        &self,
        destination: &SkinDestinationDef,
        image: &SkinImageDef,
        link_lift: bool,
    ) -> bool;

    fn resolve_destination_items(
        &self,
        destination_index: usize,
        destination: &SkinDestinationDef,
        context: DestinationResolveContext<'_, '_>,
    ) -> Option<Vec<SkinRenderItem>>;

    fn resolve_image_destination_items(
        &self,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        image: Option<&SkinImageDef>,
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<Option<Vec<SkinRenderItem>>>;

    fn resolve_bga_destination_items(
        &self,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        state: &SkinDrawState,
    ) -> Option<Option<Vec<SkinRenderItem>>>;

    fn resolve_imageset_destination_items(
        &self,
        objects: Option<&DestinationObjectIndices>,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        images: &SkinImageLookup<'_>,
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<Option<Vec<SkinRenderItem>>>;

    fn resolve_offset_destination_items(
        &self,
        destination: &SkinDestinationDef,
        offset: (i32, i32),
        images: &SkinImageLookup<'_>,
        enabled_options: &[i32],
        state: &SkinDrawState,
        text_state: &SkinTextState<'_>,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<Vec<SkinRenderItem>>;

    fn select_render_items_with_dynamic_timers_cached(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        snapshot: &SelectSnapshot,
        dynamic_timers: Option<&mut DynamicTimerRuntime>,
        settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
        lua_draw_runtime: Option<Arc<dyn SkinLuaDrawRuntime>>,
        cache: Option<&mut SelectRenderCache>,
    ) -> Vec<SkinRenderItem>;

    fn select_draw_state<'a>(
        &self,
        snapshot: &'a SelectSnapshot,
        dynamic_timers: Option<&mut DynamicTimerRuntime>,
    ) -> (SkinDrawState, Option<&'a SelectRowSnapshot>);

    fn select_click_hits(
        &self,
        _sources: &HashMap<String, SkinDocumentTexture>,
        snapshot: &SelectSnapshot,
        settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
        lua_draw_runtime: Option<&Arc<dyn SkinLuaDrawRuntime>>,
    ) -> Vec<SkinClickHit>;

    fn select_songlist_click_hits(
        &self,
        snapshot: &SelectSnapshot,
        enabled_options: &[i32],
        state: &SkinDrawState,
    ) -> Vec<SkinClickHit>;

    fn apply_select_songlist_render_row_state(
        state: &mut SkinDrawState,
        row: &SelectRowSnapshot,
        selected_replay_slot: Option<u8>,
    );

    fn apply_select_songlist_click_row_state(
        state: &mut SkinDrawState,
        row: &SelectRowSnapshot,
        selected_replay_slot: Option<u8>,
    );

    fn click_target_for_destination(
        &self,
        destination: &SkinDestinationDef,
        images: &SkinImageLookup<'_>,
        state: &SkinDrawState,
    ) -> Option<SkinClickTarget>;

    fn destination_click_rect(
        &self,
        destination: &SkinDestinationDef,
        enabled_options: &[i32],
        state: &SkinDrawState,
    ) -> Option<Rect>;

    #[allow(clippy::too_many_arguments)]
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
    ) -> Option<SkinSliderHit>;

    fn result_slider_value(
        &self,
        state: &SkinDrawState,
        dragging: Option<SkinSliderHit>,
        x: f32,
        y: f32,
    ) -> Option<SkinSliderHit>;

    fn select_slider_value(
        &self,
        snapshot: &SelectSnapshot,
        settings_dest_index: &crate::select_settings_dest::SelectSettingsDestIndex,
        dragging: Option<SkinSliderHit>,
        lua_draw_runtime: Option<&Arc<dyn SkinLuaDrawRuntime>>,
        x: f32,
        y: f32,
    ) -> Option<SkinSliderHit>;

    fn select_songlist_items(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        snapshot: &SelectSnapshot,
        images: &SkinImageLookup<'_>,
        enabled_options: &[i32],
        state: &SkinDrawState,
    ) -> Vec<SkinRenderItem>;

    fn select_songlist_part_items(
        &self,
        sources: &HashMap<String, SkinDocumentTexture>,
        snapshot: &SelectSnapshot,
        images: &SkinImageLookup<'_>,
        enabled_options: &[i32],
        state: &SkinDrawState,
    ) -> Vec<(SongListPartKey, SkinRenderItem)>;

    fn apply_select_songlist_scroll_to_frame(
        &self,
        frame: &mut ResolvedSkinFrame,
        songlist: &SkinSongListDef,
        slot: i32,
        enabled_options: &[i32],
        state: &SkinDrawState,
        direction: i32,
        progress: f32,
    );

    fn select_songlist_all_child_items(
        &self,
        entries: &[DestinationListEntry],
        row: &SelectRowSnapshot,
        row_origin: (i32, i32),
        images: &SkinImageLookup<'_>,
        enabled_options: &[i32],
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Vec<SkinRenderItem>;

    fn select_folder_distribution_graph_render_items(
        &self,
        row: &SelectRowSnapshot,
        graph: &SkinGraphDef,
        destination: &SkinDestinationDef,
        row_origin: (i32, i32),
        enabled_options: &[i32],
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Vec<SkinRenderItem>;

    fn select_bar_graph_render_items(
        &self,
        data: SelectBarGraph<'_>,
        graph: &SkinGraphDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        elapsed: i32,
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Vec<SkinRenderItem>;

    fn select_songlist_level_items(
        &self,
        entries: &[DestinationListEntry],
        row: &SelectRowSnapshot,
        row_origin: (i32, i32),
        images: &SkinImageLookup<'_>,
        enabled_options: &[i32],
        state: &mut SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Vec<SkinRenderItem>;

    fn select_songlist_child_items_by_index(
        &self,
        entries: &[DestinationListEntry],
        index: usize,
        row_origin: (i32, i32),
        images: &SkinImageLookup<'_>,
        enabled_options: &[i32],
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Vec<SkinRenderItem>;

    fn select_songlist_text_items(
        &self,
        destinations: &[&SkinDestinationDef],
        row: &SelectRowSnapshot,
        row_origin: (i32, i32),
        images: &SkinImageLookup<'_>,
        enabled_options: &[i32],
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Vec<SkinRenderItem>;

    fn select_bar_item(
        &self,
        row: &SelectRowSnapshot,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        sources: &HashMap<String, SkinDocumentTexture>,
        state: &SkinDrawState,
    ) -> Option<SkinRenderItem>;

    fn note_image_render_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn note_processed_render_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn note_ln_start_render_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
        mode: LongNoteMode,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn note_ln_end_render_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
        mode: LongNoteMode,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn long_cap_image_id<'a>(
        &self,
        note: &'a SkinNoteSetDef,
        index: usize,
        mode: LongNoteMode,
        end: bool,
        active: bool,
    ) -> Option<&'a String>;

    fn long_body_image_id<'a>(
        &self,
        note: &'a SkinNoteSetDef,
        index: usize,
        mode: LongNoteMode,
        state: LongBodyState,
    ) -> Option<&'a String>;

    fn ln_body_image_id<'a>(
        &self,
        note: &'a SkinNoteSetDef,
        index: usize,
        pressing: bool,
    ) -> Option<&'a String>;

    fn hcn_body_image_id<'a>(
        &self,
        note: &'a SkinNoteSetDef,
        index: usize,
        state: LongBodyState,
    ) -> Option<&'a String>;

    fn note_long_body_render_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
        mode: LongNoteMode,
        state: LongBodyState,
        draw_state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn note_mine_render_item(
        &self,
        lane: Lane,
        key_mode: LayoutKeyMode,
        rect: Rect,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn note_height_for_lane(&self, lane: Lane, key_mode: LayoutKeyMode) -> Option<f32>;

    fn note_part_sprite(
        &self,
        image_id: &str,
        elapsed_ms: i32,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<NoteSprite>;

    fn note_part_render_item(
        &self,
        image_id: &str,
        rect: Rect,
        elapsed_ms: i32,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn note_group_render_items(
        &self,
        note_y: f32,
        key_mode: LayoutKeyMode,
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Vec<SkinRenderItem>;

    fn note_line_render_items(
        &self,
        destinations: &[SkinDestinationDef],
        note_y: f32,
        key_mode: LayoutKeyMode,
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Vec<SkinRenderItem>;

    fn notes_destination_offset(&self, state: &SkinDrawState) -> NoteOffset;

    fn gauge_render_items(
        &self,
        gauge: f32,
        elapsed_ms: i32,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<Vec<SkinRenderItem>>;

    fn destination_uses_skin_gauge_bar_render(&self, destination: &SkinDestinationDef) -> bool;

    fn destination_uses_skin_gauge_overlay_render(&self, destination: &SkinDestinationDef) -> bool;

    fn skin_gauge_for_destination(&self, destination: &SkinDestinationDef)
    -> Option<&SkinGaugeDef>;

    fn resolve_gauge_destination_items(
        &self,
        destination: &SkinDestinationDef,
        enabled_options: &[i32],
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
        prepared_frame: Option<ResolvedSkinFrame>,
    ) -> Option<Vec<SkinRenderItem>>;

    fn judge_render_items_with_offsets(
        &self,
        judge: &str,
        combo: u32,
        elapsed_ms: i32,
        skin_offsets: &SkinOffsetValues,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<Vec<SkinRenderItem>>;

    fn beatoraja_judge_number_dst_x(dst_w: i32, digit: i32) -> i32;

    fn apply_beatoraja_judge_number_dst_x(frame: &mut ResolvedSkinFrame, digit: i32);

    fn value_number_length(&self, value_id: &str, number: i64, frame: ResolvedSkinFrame) -> i32;

    #[cfg(test)]
    fn judge_image_render_item(
        &self,
        judge: &str,
        elapsed_ms: i32,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn value_number_render_items(
        &self,
        value_id: &str,
        number: i64,
        base_frame: ResolvedSkinFrame,
        frame: ResolvedSkinFrame,
        elapsed_ms: i32,
        sources: &HashMap<String, SkinDocumentTexture>,
        linear_filter: bool,
        align_override: Option<i32>,
        signed_render: SignedNumberRender,
    ) -> Vec<SkinRenderItem>;

    fn value_digit_texture_region(
        value: &SkinValueDef,
        digit: u32,
        elapsed_ms: i32,
        source_size: SkinImageSize,
        cell_width_px: i32,
        cell_height_px: i32,
        divx: i32,
        divy: i32,
    ) -> Option<TextureRegion>;

    fn gauge_image_render_item(
        &self,
        image_id: &str,
        rect: Rect,
        elapsed_ms: i32,
        sources: &HashMap<String, SkinDocumentTexture>,
        tint: Color,
        blend: BlendMode,
        linear_filter: bool,
    ) -> Option<SkinRenderItem>;

    #[cfg(test)]
    fn text_render_item(
        &self,
        text: &SkinTextDef,
        frame: ResolvedSkinFrame,
        state: &SkinTextState<'_>,
    ) -> Option<SkinRenderItem>;

    fn text_render_item_with_draw_state(
        &self,
        text: &SkinTextDef,
        frame: ResolvedSkinFrame,
        draw_state: Option<&SkinDrawState>,
        state: &SkinTextState<'_>,
    ) -> Option<SkinRenderItem>;

    fn destination_text_item(
        &self,
        text: &SkinTextDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        draw: &SkinDrawState,
        state: &SkinTextState<'_>,
    ) -> Option<SkinRenderItem> {
        let content =
            skin_state_text_for_destination(text, Some(draw), state, Some((destination, &frame)));
        self.text_content_render_item(text, frame, Some(draw), state, content)
    }

    fn text_content_render_item(
        &self,
        text: &SkinTextDef,
        frame: ResolvedSkinFrame,
        draw_state: Option<&SkinDrawState>,
        state: &SkinTextState<'_>,
        content: String,
    ) -> Option<SkinRenderItem>;

    fn hiterror_visualizer_render_items(
        &self,
        visualizer: &SkinHitErrorVisualizerDef,
        sources: &HashMap<String, SkinDocumentTexture>,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        state: &SkinDrawState,
    ) -> Vec<SkinRenderItem>;

    fn gaugegraph_render_items(
        &self,
        destination_index: usize,
        graph: &SkinGaugeGraphDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        state: &SkinDrawState,
        points: &[crate::snapshot::ResultGaugeGraphPoint],
        cache: Option<&mut ResultRenderCache>,
    ) -> Vec<SkinRenderItem>;

    fn timing_visualizer_render_items(
        &self,
        visualizer: &SkinTimingVisualizerDef,
        sources: &HashMap<String, SkinDocumentTexture>,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        state: &SkinDrawState,
        timing_points: &[crate::snapshot::ResultTimingPoint],
    ) -> Vec<SkinRenderItem>;

    fn timing_distribution_graph_render_items(
        &self,
        graph: &SkinTimingDistributionGraphDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        state: &SkinDrawState,
        timing_points: &[crate::snapshot::ResultTimingPoint],
        timing_distribution: &crate::snapshot::ResultTimingDistribution,
    ) -> Vec<SkinRenderItem>;

    fn judgegraph_render_items(
        &self,
        destination_index: usize,
        graph: &SkinJudgeGraphDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        elapsed_ms: i32,
        state: &SkinDrawState,
        runtime_graphs: SkinRuntimeGraphs<'_>,
        cache: Option<&mut ResultRenderCache>,
    ) -> Vec<SkinRenderItem>;
    fn judgegraph_bucket_items(
        &self,
        destination_index: usize,
        graph: &SkinJudgeGraphDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        elapsed_ms: i32,
        state: &SkinDrawState,
        runtime_graphs: SkinRuntimeGraphs<'_>,
        cache: Option<&mut ResultRenderCache>,
    ) -> Vec<SkinRenderItem>;
    fn play_graph_cursor_item(
        &self,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        state: &SkinDrawState,
        runtime_graphs: SkinRuntimeGraphs<'_>,
    ) -> Option<SkinRenderItem>;

    fn density_judgegraph_render_items(
        &self,
        graph: &SkinJudgeGraphDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        density: &[u8],
    ) -> Vec<SkinRenderItem>;

    fn select_note_distribution_graph_render_items(
        &self,
        row: &SelectRowSnapshot,
        graph: &SkinJudgeGraphDef,
        destination: &SkinDestinationDef,
        row_origin: (i32, i32),
        enabled_options: &[i32],
        state: &SkinDrawState,
        clip_destination: bool,
    ) -> Vec<SkinRenderItem>;

    fn select_bpmgraph_row_render_items(
        &self,
        row: &SelectRowSnapshot,
        graph: &SkinBpmGraphDef,
        destination: &SkinDestinationDef,
        row_origin: (i32, i32),
        enabled_options: &[i32],
        state: &SkinDrawState,
    ) -> Vec<SkinRenderItem>;

    fn bpmgraph_render_items_with_segments(
        &self,
        graph: &SkinBpmGraphDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        state: &SkinDrawState,
        segments: &[crate::chart_graph::BpmGraphSegment],
    ) -> Vec<SkinRenderItem>;

    fn direct_source_image_render_item(
        &self,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn slider_render_item(
        &self,
        slider: &SkinSliderDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn hidden_cover_render_item(
        &self,
        cover: &SkinHiddenCoverDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<SkinRenderItem>;

    fn graph_render_items(
        &self,
        graph: &SkinGraphDef,
        destination: &SkinDestinationDef,
        frame: ResolvedSkinFrame,
        elapsed: i32,
        state: &SkinDrawState,
        sources: &HashMap<String, SkinDocumentTexture>,
    ) -> Option<Vec<SkinRenderItem>>;
}

mod core;
pub(in crate::skin) use core::static_image_destination_cacheable;
pub(super) mod graph;
mod play;
mod select;

impl SkinDocumentRenderExt for SkinDocument {
    core::skin_document_render_core_static_public_methods!();
    play::skin_document_render_play_judge_public_methods!();
    play::skin_document_render_play_lane_public_methods!();
    select::skin_document_render_select_interaction_public_methods!();
    select::skin_document_render_select_render_public_methods!();
}

impl SkinDocumentRenderInternal for SkinDocument {
    core::skin_document_render_core_static_methods!();
    core::skin_document_render_core_clip_methods!();
    core::skin_document_render_core_resolve_methods!();
    select::skin_document_render_select_render_methods!();
    select::skin_document_render_select_interaction_methods!();
    select::skin_document_render_select_songlist_methods!();
    select::skin_document_render_select_graph_methods!();
    select::skin_document_render_select_bar_methods!();
    play::skin_document_render_play_note_methods!();
    play::skin_document_render_play_lane_methods!();
    play::skin_document_render_play_gauge_methods!();
    play::skin_document_render_play_judge_methods!();
    play::skin_document_render_play_value_methods!();
    graph::skin_document_render_graph_text_methods!();
    graph::skin_document_render_graph_visualizer_methods!();
    graph::skin_document_render_graph_judge_methods!();
    graph::skin_document_render_graph_select_methods!();
    graph::skin_document_render_graph_image_methods!();
}
