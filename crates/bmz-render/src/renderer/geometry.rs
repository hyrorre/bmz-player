use super::*;

pub(super) const RECT_INSTANCE_FLOATS: usize = 8;
pub(super) const RECT_INSTANCE_BYTES: usize = RECT_INSTANCE_FLOATS * std::mem::size_of::<f32>();
pub(super) const IMAGE_INSTANCE_FLOATS: usize = 18;
pub(super) const IMAGE_INSTANCE_BYTES: usize = IMAGE_INSTANCE_FLOATS * std::mem::size_of::<f32>();
pub(super) const TEXT_INSTANCE_FLOATS: usize = 20;
pub(super) const TEXT_INSTANCE_BYTES: usize = TEXT_INSTANCE_FLOATS * std::mem::size_of::<f32>();
pub(super) const TEXT_ATLAS_WIDTH: u32 = 1024;
pub(super) const TEXT_ATLAS_PADDING: u32 = 1;
pub(super) const VECTOR_TEXT_SUPERSAMPLE_SCALE: f32 = 2.0;
/// グリフは永続キャッシュされるため、選曲画面のスクロールなどで文字種が増え続けると
/// アトラス高さが単調増加する。wgpu の `max_texture_dimension_2d` を超えると
/// `create_texture` がパニックするので、この値と GPU の上限の小さい方を超えるグリフは
/// 格納せず、フレーム境界でキャッシュを捨てて作り直す。
pub(super) const TEXT_ATLAS_MAX_HEIGHT: u32 = 8192;
/// GPU テクスチャの最初の高さ。以降は格納済みの高さに合わせて倍に広げる。
pub(super) const TEXT_ATLAS_MIN_TEXTURE_HEIGHT: u32 = 256;
/// 作り直した直後のフレームでも atlas が溢れたとき、次に作り直すまで待つフレーム数。
pub(super) const TEXT_ATLAS_OVERFLOW_RETRY_FRAMES: u32 = 60;
pub(super) const TEXT_LAYOUT_CACHE_MAX_ENTRIES: usize = 4096;
pub(super) const TEXT_SHAPE_CACHE_MAX_ENTRIES: usize = 8192;

pub(super) fn normalized_extent_to_pixels(normalized: f32, surface_extent: u32) -> u32 {
    if normalized <= f32::EPSILON || surface_extent == 0 {
        return 0;
    }
    (normalized * surface_extent as f32).ceil().clamp(1.0, surface_extent.max(1) as f32) as u32
}

pub(super) fn encode_local_rect_batch(rects: &[RectCommand], bounds: Rect) -> Vec<u8> {
    if bounds.width <= f32::EPSILON || bounds.height <= f32::EPSILON {
        return Vec::new();
    }
    let mut bytes = Vec::with_capacity(rects.len() * RECT_INSTANCE_BYTES);
    for command in rects {
        let rect = command.rect;
        let color = command.color;
        let local = Rect {
            x: (rect.x - bounds.x) / bounds.width,
            y: (rect.y - bounds.y) / bounds.height,
            width: rect.width / bounds.width,
            height: rect.height / bounds.height,
        };
        bytes.extend_from_slice(bytemuck::bytes_of(&[
            local.x,
            local.y,
            local.width,
            local.height,
            color.r,
            color.g,
            color.b,
            color.a,
        ]));
    }
    bytes
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct AtlasSize {
    pub(super) width: u32,
    pub(super) height: u32,
}

#[derive(Debug, Default)]
pub(super) struct TextFrame {
    pub(super) size: AtlasSize,
    #[cfg(test)]
    pub(super) pixels: Vec<u8>,
    /// atlas を作り直した（統計用）。GPU には `dirty_regions` だけを転送する。
    pub(super) atlas_rebuilt: bool,
    pub(super) dirty_regions: Vec<TextAtlasDirtyRegion>,
    pub(super) instances: Vec<u8>,
    /// `DrawCommand::Text` ごとに生成された quad 数を、commands 内の出現順で持つ。
    /// 描画ステップ単位で text instance buffer をスライスするのに使う。
    pub(super) command_quad_counts: Vec<usize>,
    /// `DrawCommand::Text` ごとに生成された caret 矩形。
    pub(super) command_caret_rects: Vec<Option<RectCommand>>,
}

/// 1フレームの文字 atlas の GPU 転送。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TextAtlasUploadStats {
    /// `queue.write_texture` の呼び出し回数。
    pub(super) writes: usize,
    pub(super) bytes: usize,
    /// テクスチャを作り直して全体を書いた回数（0 か 1）。
    pub(super) full_uploads: usize,
    /// グリフごとの部分転送の回数。
    pub(super) region_uploads: usize,
}

/// 文字 atlas テクスチャへの1フレームぶんの書き込みを `write` へ渡す。
/// テクスチャを作り直したときだけ全体を書き、それ以外は新しく格納したグリフの領域だけを書く。
/// atlas の作り直しでは古い画素が残るが、転送領域がパディングごと上書きする。
pub(super) fn write_text_atlas(
    frame: &TextFrame,
    recreated_texture: bool,
    full_pixels: impl FnOnce() -> Vec<u8>,
    mut write: impl FnMut((u32, u32), AtlasSize, &[u8]),
) -> TextAtlasUploadStats {
    let mut stats = TextAtlasUploadStats::default();
    if frame.size.width == 0 || frame.size.height == 0 {
        return stats;
    }
    if recreated_texture {
        let pixels = full_pixels();
        write((0, 0), frame.size, &pixels);
        stats.writes += 1;
        stats.bytes += pixels.len();
        stats.full_uploads += 1;
        return stats;
    }
    for region in &frame.dirty_regions {
        if region.pixels.is_empty() || region.size.width == 0 || region.size.height == 0 {
            continue;
        }
        write(region.origin, region.size, &region.pixels);
        stats.writes += 1;
        stats.bytes += region.pixels.len();
        stats.region_uploads += 1;
    }
    stats
}

/// 文字インスタンスバッファを広げるときの新しい容量。足りていれば `None`。
pub(super) fn grown_text_buffer_capacity(used_bytes: usize, capacity: usize) -> Option<usize> {
    (used_bytes > capacity).then(|| used_bytes.next_power_of_two())
}

#[derive(Debug, Clone)]
pub(super) struct TextAtlasDirtyRegion {
    pub(super) origin: (u32, u32),
    pub(super) size: AtlasSize,
    pub(super) pixels: Vec<u8>,
}

/// `DrawPlan.commands` の順序を保ったまま 1 レンダーパスで描くための描画ステップ。
/// 連続する同種コマンドは 1 ステップにまとめる。image は texture/blend/linear が
/// 変わるか、別種コマンドを挟むたびに分割する。
#[derive(Debug, Clone, PartialEq)]
pub(super) enum DrawStep {
    /// A nonempty pixel scissor, or an empty intersection that suppresses drawing.
    Scissor { rect: Option<ScissorRect> },
    /// rect instance buffer 内のバイト範囲。
    Rects { range: Range<usize> },
    /// image instance buffer 内のバイト範囲。
    Image { texture: TextureId, blend: BlendMode, sampling: ImageSampling, range: Range<usize> },
    /// text instance buffer 内のバイト範囲。atlas テクスチャは全 text で共有する。
    Text { blend: BlendMode, range: Range<usize> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ScissorRect {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl ScissorRect {
    fn full(size: SurfaceSize) -> Option<Self> {
        size.is_drawable().then_some(Self { x: 0, y: 0, width: size.width, height: size.height })
    }

    fn intersect(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        (right > x && bottom > y).then(|| Self { x, y, width: right - x, height: bottom - y })
    }

    /// ScissorStack fixes each bottom-origin component with Java Math.round,
    /// then flips negative extents. Round before converting back to top origin;
    /// rounding both endpoints would produce different widths at half pixels.
    pub(super) fn from_canvas(
        rect: Rect,
        viewport: CanvasViewport,
        size: SurfaceSize,
    ) -> Option<Self> {
        let rect = viewport.transform_rect(rect);
        if !size.is_drawable()
            || ![rect.x, rect.y, rect.width, rect.height].into_iter().all(f32::is_finite)
        {
            return None;
        }
        let round = |value: f64| (value + 0.5).floor();
        let surface_width = f64::from(size.width);
        let surface_height = f64::from(size.height);
        // Project with float arithmetic just like libGDX. Widening normalized
        // values first can move an exact projected half pixel below the tie.
        let mut x = round(f64::from(rect.x * size.width as f32));
        let mut y = round(f64::from((1.0 - rect.y - rect.height) * size.height as f32));
        let mut width = round(f64::from(rect.width * size.width as f32));
        let mut height = round(f64::from(rect.height * size.height as f32));
        if width < 0.0 {
            x += width;
            width = -width;
        }
        if height < 0.0 {
            y += height;
            height = -height;
        }
        let left = x.clamp(0.0, surface_width) as u32;
        let right = (x + width).clamp(0.0, surface_width) as u32;
        let top = (surface_height - y - height).clamp(0.0, surface_height) as u32;
        let bottom = (surface_height - y).clamp(0.0, surface_height) as u32;
        (right > left && bottom > top).then(|| Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }
}

/// `DrawPlan` を GPU 描画用のバッファ列と順序付きステップ列へ変換した結果。
#[derive(Default)]
pub(super) struct PlanGeometry {
    pub(super) rects: Vec<u8>,
    pub(super) images: Vec<u8>,
    pub(super) steps: Vec<DrawStep>,
    pub(super) output_steps: Vec<DrawStep>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct DrawStepStats {
    pub(super) steps: usize,
    pub(super) rect_steps: usize,
    pub(super) image_steps: usize,
    pub(super) text_steps: usize,
    pub(super) rect_instances: usize,
    pub(super) image_instances: usize,
    pub(super) text_instances: usize,
}

impl PlanGeometry {
    pub(super) fn stats(&self) -> DrawStepStats {
        let mut stats = DrawStepStats {
            steps: self.steps.len(),
            rect_instances: self.rects.len() / RECT_INSTANCE_BYTES,
            image_instances: self.images.len() / IMAGE_INSTANCE_BYTES,
            ..Default::default()
        };
        for step in &self.steps {
            match step {
                DrawStep::Scissor { .. } => {}
                DrawStep::Rects { .. } => {
                    stats.rect_steps += 1;
                }
                DrawStep::Image { .. } => {
                    stats.image_steps += 1;
                }
                DrawStep::Text { range, .. } => {
                    stats.text_steps += 1;
                    stats.text_instances += range.len() / TEXT_INSTANCE_BYTES;
                }
            }
        }
        stats
    }
}

#[derive(Clone, Copy)]
pub(super) struct PlanGeometryDrawResources<'pass> {
    pub(super) rect_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) rect_buffer: Option<&'pass wgpu::Buffer>,
    pub(super) image_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) image_beatoraja_bilinear_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) image_add_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) image_multiply_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) image_multiply_alpha_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) image_invert_destination_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) image_subtract_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) image_premultiplied_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) image_layer_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) image_invert_pipeline: &'pass wgpu::RenderPipeline,
    pub(super) image_composite_pipelines: &'pass [wgpu::RenderPipeline],
    pub(super) image_bind_groups: &'pass [wgpu::BindGroup],
    pub(super) image_buffer: Option<&'pass wgpu::Buffer>,
    pub(super) text_pipelines: &'pass TextPipelines,
    pub(super) text_bind_group: Option<&'pass wgpu::BindGroup>,
    pub(super) text_buffer: Option<&'pass wgpu::Buffer>,
}

pub(super) fn draw_plan_geometry<'pass>(
    pass: &mut wgpu::RenderPass<'pass>,
    steps: &'pass [DrawStep],
    resources: PlanGeometryDrawResources<'pass>,
) {
    let mut image_step_index = 0_usize;
    let mut visible = true;
    for step in steps {
        match step {
            DrawStep::Scissor { rect } => {
                visible = rect.is_some();
                if let Some(rect) = rect {
                    pass.set_scissor_rect(rect.x, rect.y, rect.width, rect.height);
                }
            }
            DrawStep::Rects { range } => {
                if !visible {
                    continue;
                }
                let Some(buffer) = resources.rect_buffer else {
                    continue;
                };
                let instance_count = (range.len() / RECT_INSTANCE_BYTES) as u32;
                if instance_count == 0 {
                    continue;
                }
                pass.set_pipeline(resources.rect_pipeline);
                pass.set_vertex_buffer(0, buffer.slice(range.start as u64..range.end as u64));
                pass.draw(0..6, 0..instance_count);
            }
            DrawStep::Image { blend, sampling, range, .. } => {
                let bind_group = &resources.image_bind_groups[image_step_index];
                image_step_index += 1;
                if !visible {
                    continue;
                }
                let Some(buffer) = resources.image_buffer else {
                    continue;
                };
                let instance_count = (range.len() / IMAGE_INSTANCE_BYTES) as u32;
                if instance_count == 0 {
                    continue;
                }
                pass.set_pipeline(match blend {
                    BlendMode::Normal if *sampling == ImageSampling::BeatorajaBilinear => {
                        resources.image_beatoraja_bilinear_pipeline
                    }
                    BlendMode::Normal => resources.image_pipeline,
                    BlendMode::Add => resources.image_add_pipeline,
                    BlendMode::Multiply => resources.image_multiply_pipeline,
                    BlendMode::MultiplyAlpha => resources.image_multiply_alpha_pipeline,
                    BlendMode::InvertDestination => resources.image_invert_destination_pipeline,
                    BlendMode::Subtract => resources.image_subtract_pipeline,
                    BlendMode::Premultiplied => resources.image_premultiplied_pipeline,
                    BlendMode::LayerMask => resources.image_layer_pipeline,
                    BlendMode::InvertRgb => resources.image_invert_pipeline,
                    BlendMode::Composite(mode) => {
                        &resources.image_composite_pipelines[usize::from((*mode).min(12))]
                    }
                });
                pass.set_bind_group(0, bind_group, &[]);
                pass.set_vertex_buffer(0, buffer.slice(range.start as u64..range.end as u64));
                pass.draw(0..6, 0..instance_count);
            }
            DrawStep::Text { blend, range } => {
                if !visible {
                    continue;
                }
                let (Some(bind_group), Some(buffer)) =
                    (resources.text_bind_group, resources.text_buffer)
                else {
                    continue;
                };
                let instance_count = (range.len() / TEXT_INSTANCE_BYTES) as u32;
                if instance_count == 0 {
                    continue;
                }
                pass.set_pipeline(resources.text_pipelines.get(*blend));
                pass.set_bind_group(0, bind_group, &[]);
                pass.set_vertex_buffer(0, buffer.slice(range.start as u64..range.end as u64));
                pass.draw(0..6, 0..instance_count);
            }
        }
    }
}

/// commands を 1 回走査し、rect/image インスタンスバッファと、コマンド順を尊重した
/// 描画ステップ列を作る。`text_frame` の `command_quad_counts` から各 Text コマンドが
/// 占める text instance buffer の範囲を割り出す。
#[cfg(test)]
pub(super) fn encode_plan_geometry(
    plan: &DrawPlan,
    text_frame: &TextFrame,
    surface_size: SurfaceSize,
) -> PlanGeometry {
    let viewport = CanvasViewport::from_policy(surface_size, CanvasRenderPolicy::default());
    let mut geometry = PlanGeometry::default();
    encode_plan_geometry_into(
        &plan.commands,
        text_frame,
        surface_size,
        viewport,
        &mut |_, _| None,
        &mut geometry,
    );
    geometry
}

#[cfg(test)]
pub(super) fn encode_plan_geometry_with_rect_batch_resolver(
    plan: &DrawPlan,
    text_frame: &TextFrame,
    surface_size: SurfaceSize,
    canvas_viewport: CanvasViewport,
    resolve_rect_batch_texture: &mut impl FnMut(&[RectCommand], RectBatchCache) -> Option<TextureId>,
) -> PlanGeometry {
    let mut geometry = PlanGeometry::default();
    encode_plan_geometry_into(
        &plan.commands,
        text_frame,
        surface_size,
        canvas_viewport,
        resolve_rect_batch_texture,
        &mut geometry,
    );
    geometry
}

pub(super) fn encode_plan_geometry_into(
    commands: &[DrawCommand],
    text_frame: &TextFrame,
    surface_size: SurfaceSize,
    canvas_viewport: CanvasViewport,
    resolve_rect_batch_texture: &mut impl FnMut(&[RectCommand], RectBatchCache) -> Option<TextureId>,
    geometry: &mut PlanGeometry,
) {
    let command_count = commands.len();
    geometry.rects.clear();
    geometry.images.clear();
    geometry.steps.clear();
    geometry.rects.reserve(command_count.saturating_mul(RECT_INSTANCE_BYTES));
    geometry.images.reserve(command_count.saturating_mul(IMAGE_INSTANCE_BYTES));
    geometry.steps.reserve(command_count);
    let rects = &mut geometry.rects;
    let images = &mut geometry.images;
    let steps = &mut geometry.steps;
    let image_rotation_aspect = if surface_size.height == 0 {
        1.0
    } else {
        surface_size.width as f32 / surface_size.height as f32
    };
    // text instance buffer 上での現在位置 (quad 単位) と、次に参照する Text コマンド番号。
    let mut text_quad_cursor = 0_usize;
    let mut text_command_index = 0_usize;
    let mut ambient_index = 0_usize;
    let mut clips: Vec<Option<ScissorRect>> = Vec::new();
    let full_scissor = ScissorRect::full(surface_size);

    for command in commands {
        match command {
            DrawCommand::PushClip { rect } => {
                let parent = clips.last().copied().unwrap_or(full_scissor);
                let clip = parent.and_then(|parent| {
                    parent.intersect(ScissorRect::from_canvas(
                        *rect,
                        canvas_viewport,
                        surface_size,
                    )?)
                });
                clips.push(clip);
                steps.push(DrawStep::Scissor { rect: clip });
            }
            DrawCommand::PopClip => {
                clips.pop();
                steps.push(DrawStep::Scissor {
                    rect: clips.last().copied().unwrap_or(full_scissor),
                });
            }
            DrawCommand::Ambient { rect, blur, fade_edges, .. } => {
                let index = ambient_index;
                ambient_index += 1;
                let rect = canvas_viewport.transform_rect(ambient_output_rect(
                    *rect,
                    *blur,
                    *fade_edges,
                    canvas_viewport.content_size(),
                ));
                if index >= AMBIENT_MAX_DESTINATIONS || !visible_rect(rect) {
                    continue;
                }
                let start = images.len();
                encode_image_instance(
                    images,
                    &rect,
                    &UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
                    &Color::rgb(1.0, 1.0, 1.0),
                    0.0,
                    Point { x: 0.5, y: 0.5 },
                    image_rotation_aspect,
                    Point { x: 1.0, y: 1.0 },
                );
                push_or_extend_image(
                    steps,
                    ambient_texture_id(index),
                    BlendMode::Premultiplied,
                    ImageSampling::Linear,
                    start..images.len(),
                );
            }
            DrawCommand::Rect { rect, color } => {
                let start = rects.len();
                let rect = canvas_viewport.transform_rect(*rect);
                if !visible_rect(rect) || !visible_alpha(color.a) {
                    continue;
                }
                rects.extend_from_slice(bytemuck::bytes_of(&[
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    color.r,
                    color.g,
                    color.b,
                    color.a,
                ]));
                push_or_extend_rects(steps, start..rects.len());
            }
            DrawCommand::OverlayRect { rect, color, radius } => append_overlay_rect(
                rects,
                steps,
                canvas_viewport.transform_rect(*rect),
                *color,
                *radius,
                surface_size,
            ),
            DrawCommand::RectBatch { rects: batch, cache } => {
                let transformed_batch: Vec<_> = batch
                    .iter()
                    .map(|command| canvas_viewport.transform_rect_command(*command))
                    .filter(|command| visible_rect(command.rect) && visible_alpha(command.color.a))
                    .collect();
                if transformed_batch.is_empty() {
                    continue;
                }
                if let Some(cache) = *cache
                    && let Some(texture) = resolve_rect_batch_texture(
                        &transformed_batch,
                        canvas_viewport.transform_rect_batch_cache(cache),
                    )
                {
                    let start = images.len();
                    let bounds = canvas_viewport.transform_rect(cache.bounds);
                    encode_image_instance(
                        images,
                        &bounds,
                        &UvRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
                        &Color::rgb(1.0, 1.0, 1.0),
                        0.0,
                        Point { x: 0.5, y: 0.5 },
                        image_rotation_aspect,
                        Point { x: 1.0, y: 1.0 },
                    );
                    push_or_extend_image(
                        steps,
                        texture,
                        BlendMode::Premultiplied,
                        ImageSampling::Nearest,
                        start..images.len(),
                    );
                } else {
                    let start = rects.len();
                    for command in transformed_batch.iter() {
                        let rect = command.rect;
                        let color = command.color;
                        rects.extend_from_slice(bytemuck::bytes_of(&[
                            rect.x,
                            rect.y,
                            rect.width,
                            rect.height,
                            color.r,
                            color.g,
                            color.b,
                            color.a,
                        ]));
                    }
                    if rects.len() > start {
                        push_or_extend_rects(steps, start..rects.len());
                    }
                }
            }
            DrawCommand::Image { rect, uv, source_size, texture, tint, blend, sampling } => {
                let start = images.len();
                let rect = canvas_viewport.transform_rect(*rect);
                if !visible_rect(rect) || !visible_alpha(tint.a) {
                    continue;
                }
                let sampling = image_sampling_for_size(
                    *sampling,
                    *blend,
                    rect,
                    *uv,
                    *source_size,
                    surface_size,
                    None,
                );
                let sampling_uv =
                    sampling_uv_for_filter(*uv, *source_size, sampling == ImageSampling::Linear);
                encode_image_instance(
                    images,
                    &rect,
                    &sampling_uv,
                    tint,
                    0.0,
                    Point { x: 0.5, y: 0.5 },
                    image_rotation_aspect,
                    Point { x: 1.0, y: 1.0 },
                );
                push_or_extend_image(steps, *texture, *blend, sampling, start..images.len());
            }
            DrawCommand::RotatedImage {
                rect,
                uv,
                source_size,
                texture,
                tint,
                blend,
                sampling,
                angle_rad,
                center,
                post_scale,
            } => {
                let start = images.len();
                let rect = canvas_viewport.transform_rect(*rect);
                if !visible_rect(rect) || !visible_alpha(tint.a) {
                    continue;
                }
                let sampling = image_sampling_for_size(
                    *sampling,
                    *blend,
                    rect,
                    *uv,
                    *source_size,
                    surface_size,
                    Some((*angle_rad, *post_scale)),
                );
                let sampling_uv =
                    sampling_uv_for_filter(*uv, *source_size, sampling == ImageSampling::Linear);
                encode_image_instance(
                    images,
                    &rect,
                    &sampling_uv,
                    tint,
                    *angle_rad,
                    *center,
                    image_rotation_aspect,
                    *post_scale,
                );
                push_or_extend_image(steps, *texture, *blend, sampling, start..images.len());
            }
            DrawCommand::Text { blend, .. } => {
                let quad_count =
                    text_frame.command_quad_counts.get(text_command_index).copied().unwrap_or(0);
                let caret_rect =
                    text_frame.command_caret_rects.get(text_command_index).copied().flatten();
                text_command_index += 1;
                let start = text_quad_cursor * TEXT_INSTANCE_BYTES;
                text_quad_cursor += quad_count;
                let end = text_quad_cursor * TEXT_INSTANCE_BYTES;
                if quad_count > 0 {
                    push_or_extend_text(steps, *blend, start..end);
                }
                if let Some(command) = caret_rect {
                    let start = rects.len();
                    let rect = command.rect;
                    let color = command.color;
                    if !visible_rect(rect) || !visible_alpha(color.a) {
                        continue;
                    }
                    rects.extend_from_slice(bytemuck::bytes_of(&[
                        rect.x,
                        rect.y,
                        rect.width,
                        rect.height,
                        color.r,
                        color.g,
                        color.b,
                        color.a,
                    ]));
                    push_or_extend_rects(steps, start..rects.len());
                }
            }
        }
    }
}

pub(super) fn visible_rect(rect: Rect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width.abs() > f32::EPSILON
        && rect.height.abs() > f32::EPSILON
}

pub(super) fn visible_alpha(alpha: f32) -> bool {
    alpha.is_finite() && alpha > 0.0
}

pub(super) fn append_output_geometry(
    commands: &[DrawCommand],
    text_frame: &TextFrame,
    scene_text_count: usize,
    mut cursor: usize,
    surface: SurfaceSize,
    geometry: &mut PlanGeometry,
) {
    let rects = &mut geometry.rects;
    let steps = &mut geometry.output_steps;
    steps.clear();
    let mut quad_counts = text_frame.command_quad_counts[scene_text_count..].iter();
    for command in commands {
        match command {
            DrawCommand::OverlayRect { rect, color, radius } => {
                append_overlay_rect(rects, steps, *rect, *color, *radius, surface);
            }
            DrawCommand::Text { style, blend, .. } => {
                let end = cursor + quad_counts.next().copied().unwrap_or(0) * TEXT_INSTANCE_BYTES;
                if end > cursor {
                    if style.layer == TextLayer::OverlayPanel {
                        let rect =
                            output_text_background(&text_frame.instances[cursor..end], surface);
                        append_overlay_rect(
                            rects,
                            steps,
                            rect,
                            Color::rgba(0.07, 0.07, 0.07, 0.82),
                            6.0 / 1080.0,
                            surface,
                        );
                    }
                    push_or_extend_text(steps, *blend, cursor..end);
                }
                cursor = end;
            }
            _ => {}
        }
    }
}

fn output_text_background(instances: &[u8], surface: SurfaceSize) -> Rect {
    // Use final glyph quads, including wrapping, fallback fonts and outlines.
    let mut left = f32::INFINITY;
    let mut top = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    for instance in instances.as_chunks::<TEXT_INSTANCE_BYTES>().0 {
        let [x, y, width, height]: [f32; 4] = bytemuck::pod_read_unaligned(&instance[..16]);
        left = left.min(x);
        top = top.min(y);
        right = right.max(x + width);
        bottom = bottom.max(y + height);
    }
    let pad_y = 4.0 / 1080.0;
    let pad_x = 8.0 / 1080.0 * surface.height as f32 / surface.width as f32;
    let x = (left - pad_x).clamp(0.0, 1.0);
    let y = (top - pad_y).clamp(0.0, 1.0);
    Rect {
        x,
        y,
        width: (right + pad_x).clamp(x, 1.0) - x,
        height: (bottom + pad_y).clamp(y, 1.0) - y,
    }
}

fn append_overlay_rect(
    rects: &mut Vec<u8>,
    steps: &mut Vec<DrawStep>,
    rect: Rect,
    color: Color,
    radius: f32,
    surface: SurfaceSize,
) {
    if !visible_rect(rect) || !visible_alpha(color.a) {
        return;
    }
    let start = rects.len();
    let mut row = |x: f32, y: f32, width: f32, height: f32| {
        if width > 0.0 && height > 0.0 {
            rects.extend_from_slice(bytemuck::bytes_of(&[
                x, y, width, height, color.r, color.g, color.b, color.a,
            ]));
        }
    };
    let aspect = surface.width as f32 / surface.height as f32;
    let radius = radius.min(rect.height * 0.5).min(rect.width * aspect * 0.5);
    if radius > 0.0 {
        // Disjoint strips keep the existing rectangle pipeline and blend each pixel once.
        let count = (radius * surface.height as f32).ceil().clamp(1.0, 32.0) as u32;
        let step = radius / count as f32;
        for i in 0..count {
            let from = i as f32 * step;
            let to = if i + 1 == count { radius } else { (i + 1) as f32 * step };
            let dy = 1.0 - (from + to) * 0.5 / radius;
            let inset = radius * (1.0 - (1.0 - dy * dy).sqrt()) / aspect;
            row(rect.x + inset, rect.y + from, rect.width - 2.0 * inset, to - from);
            row(rect.x + inset, rect.y + rect.height - to, rect.width - 2.0 * inset, to - from);
        }
        row(rect.x, rect.y + radius, rect.width, rect.height - 2.0 * radius);
    } else {
        row(rect.x, rect.y, rect.width, rect.height);
    }
    if rects.len() > start {
        push_or_extend_rects(steps, start..rects.len());
    }
}

fn image_sampling_for_size(
    sampling: ImageSampling,
    blend: BlendMode,
    rect: Rect,
    uv: UvRect,
    source_size: Option<SkinImageSize>,
    surface_size: SurfaceSize,
    rotation_and_scale: Option<(f32, Point)>,
) -> ImageSampling {
    if sampling != ImageSampling::BeatorajaBilinear {
        return sampling;
    }
    // Only the normal blend pipeline supports the beatoraja shader.
    if blend != BlendMode::Normal {
        return ImageSampling::Linear;
    }
    let Some(source) = source_size else {
        return sampling;
    };
    let mut width = rect.width.abs() * surface_size.width as f32;
    let mut height = rect.height.abs() * surface_size.height as f32;
    if let Some((angle, scale)) = rotation_and_scale
        && scale != (Point { x: 1.0, y: 1.0 })
    {
        // The vertex shader scales the rotated axes in surface pixel space.
        let (sin, cos) = angle.sin_cos();
        width *= (cos * scale.x).hypot(sin * scale.y);
        height *= (sin * scale.x).hypot(cos * scale.y);
    }
    // beatoraja selects its bilinear shader only when the sprite is resized.
    // Allow for round-off from normalized texture and destination coordinates.
    if (width - uv.width.abs() * source.width).abs() < 0.001
        && (height - uv.height.abs() * source.height).abs() < 0.001
    {
        return ImageSampling::Nearest;
    }
    sampling
}

pub(super) fn sampling_uv_for_filter(
    uv: UvRect,
    source_size: Option<SkinImageSize>,
    linear_filter: bool,
) -> UvRect {
    // Nearest sampling already stays within the pixel bounds. Shrinking its UVs
    // changes pixel widths on enlargement, so adjacent/overlapping atlas slices
    // no longer reproduce the same gradient. Only linear sampling needs a guard
    // against neighbouring texels outside the source rectangle.
    if !linear_filter {
        return uv;
    }
    let Some(source_size) = source_size else {
        return uv;
    };
    if !source_size.width.is_finite()
        || !source_size.height.is_finite()
        || source_size.width <= 0.0
        || source_size.height <= 0.0
    {
        return uv;
    }

    let (x, width) = if uv_axis_covers_full_texture(uv.x, uv.width) {
        (uv.x, uv.width)
    } else {
        inset_uv_axis_by_half_texel(uv.x, uv.width, source_size.width)
    };
    let (y, height) = if uv_axis_covers_full_texture(uv.y, uv.height) {
        (uv.y, uv.height)
    } else {
        inset_uv_axis_by_half_texel(uv.y, uv.height, source_size.height)
    };

    UvRect { x, y, width, height }
}

pub(super) fn uv_axis_covers_full_texture(origin: f32, extent: f32) -> bool {
    const EPSILON: f32 = 1.0e-6;
    origin.abs() <= EPSILON && (extent - 1.0).abs() <= EPSILON
}

pub(super) fn inset_uv_axis_by_half_texel(
    origin: f32,
    extent: f32,
    source_extent: f32,
) -> (f32, f32) {
    if !origin.is_finite()
        || !extent.is_finite()
        || !source_extent.is_finite()
        || source_extent <= 1.0
    {
        return (origin, extent);
    }

    let texel = 1.0 / source_extent;
    let half_texel = texel * 0.5;
    if extent > texel {
        (origin + half_texel, extent - texel)
    } else if extent < -texel {
        (origin - half_texel, extent + texel)
    } else {
        (origin, extent)
    }
}

/// image インスタンス 1 件 (16 float) をバッファ末尾へ書き込む。
pub(super) fn encode_image_instance(
    images: &mut Vec<u8>,
    rect: &Rect,
    uv: &UvRect,
    tint: &Color,
    angle_rad: f32,
    center: Point,
    rotation_aspect: f32,
    post_scale: Point,
) {
    images.extend_from_slice(bytemuck::bytes_of(&[
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        uv.x,
        uv.y,
        uv.width,
        uv.height,
        tint.r,
        tint.g,
        tint.b,
        tint.a,
        angle_rad,
        center.x,
        center.y,
        rotation_aspect,
        post_scale.x,
        post_scale.y,
    ]));
}

pub(super) fn push_or_extend_rects(steps: &mut Vec<DrawStep>, range: Range<usize>) {
    match steps.last_mut() {
        Some(DrawStep::Rects { range: existing }) => existing.end = range.end,
        _ => steps.push(DrawStep::Rects { range }),
    }
}

fn push_or_extend_text(steps: &mut Vec<DrawStep>, blend: BlendMode, range: Range<usize>) {
    match steps.last_mut() {
        Some(DrawStep::Text { blend: previous, range: existing }) if *previous == blend => {
            existing.end = range.end;
        }
        _ => steps.push(DrawStep::Text { blend, range }),
    }
}

pub(super) fn push_or_extend_image(
    steps: &mut Vec<DrawStep>,
    texture: TextureId,
    blend: BlendMode,
    sampling: ImageSampling,
    range: Range<usize>,
) {
    if let Some(DrawStep::Image { texture: t, blend: b, sampling: s, range: existing }) =
        steps.last_mut()
        && *t == texture
        && *b == blend
        && *s == sampling
    {
        existing.end = range.end;
        return;
    }
    steps.push(DrawStep::Image { texture, blend, sampling, range });
}

/// 新しい atlas で1フレームぶんの文字を組み、検証用に atlas 画素も返す。
#[cfg(test)]
pub(super) fn build_text_frame(
    plan: &DrawPlan,
    default_font: &TextFace,
    fonts: &HashMap<String, TextFace>,
    bitmap_fonts: &HashMap<String, BitmapFont>,
    surface: SurfaceSize,
) -> TextFrame {
    let mut atlas = TextAtlasCache::new(TEXT_ATLAS_WIDTH);
    let mut frame =
        build_text_frame_with_cache(plan, default_font, fonts, bitmap_fonts, surface, &mut atlas);
    frame.pixels = atlas.pixels_for_size(frame.size);
    frame
}
