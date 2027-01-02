fn collect_video_sample_sizes(
    commands: &[DrawCommand],
    [width, height]: [u32; 2],
    sizes: &mut [Option<(TextureId, [u32; 2])>],
) {
    for command in commands {
        // A draw samples only its UV span. A crop can therefore need the
        // original sampling density even when its destination is small.
        let (texture, rect, uv, scale) = match command {
            DrawCommand::Image { texture, rect, uv, .. } => (*texture, rect, uv, 1.0),
            DrawCommand::RotatedImage { texture, rect, uv, post_scale, .. } => {
                (*texture, rect, uv, post_scale.x.abs().max(post_scale.y.abs()).max(1.0))
            }
            DrawCommand::Ambient { layers, .. } => {
                collect_video_sample_sizes(layers, [width, height], sizes);
                continue;
            }
            _ => continue,
        };
        if !sizes.iter().flatten().any(|(id, _)| *id == texture) {
            continue;
        }
        let required = |pixels: u32, extent: f32, fraction: f32| {
            // Round up in steps so an animated destination doesn't rebuild the
            // decoder scaler and texture on every frame. Degenerate UVs retain
            // the canvas size, as do sizes above the existing canvas policy.
            let needed = pixels as f32 * scale * extent.abs() / fraction.abs();
            if !needed.is_finite() {
                return pixels;
            }
            ((needed / 64.0).ceil() as u32).saturating_mul(64).clamp(1, pixels)
        };
        let needed =
            [required(width, rect.width, uv.width), required(height, rect.height, uv.height)];
        for (_, size) in sizes.iter_mut().flatten().filter(|(id, _)| *id == texture) {
            size[0] = size[0].max(needed[0]);
            size[1] = size[1].max(needed[1]);
        }
    }
}

#[cfg(test)]
#[test]
fn bga_sampling_accounts_for_crops_and_multiple_draws() {
    let video = TextureId(crate::plan::CHART_BGA_TEXTURE_BASE);
    let image = |width, uv_width| DrawCommand::Image {
        texture: video,
        rect: Rect { x: 0.0, y: 0.0, width, height: 0.25 },
        uv: UvRect { x: 0.0, y: 0.0, width: uv_width, height: 1.0 },
        source_size: None,
        tint: Color::rgba(1.0, 1.0, 1.0, 1.0),
        blend: BlendMode::Normal,
        sampling: crate::plan::ImageSampling::Linear,
    };
    let mut sizes = [Some((video, [0; 2]))];
    collect_video_sample_sizes(&[image(0.25, 1.0)], [1280, 720], &mut sizes);
    assert_eq!(sizes[0], Some((video, [320, 192])));
    collect_video_sample_sizes(&[image(0.5, 0.5)], [1280, 720], &mut sizes);
    assert_eq!(sizes[0], Some((video, [1280, 192])));
}

impl Renderer {
    /// Create a GPU target without a window or presentation clock.
    pub fn attach_offscreen(&mut self, size: SurfaceSize) -> Result<()> {
        self.attach_offscreen_for_video(size, false)
    }

    /// NVENC's DX12 path can consume a BGRA render target with a GPU copy.
    pub fn attach_offscreen_for_video(
        &mut self,
        size: SurfaceSize,
        prefer_bgra_on_dx12: bool,
    ) -> Result<()> {
        let mut gpu = WgpuRenderer::new_with_fallbacks::<wgpu::SurfaceTarget<'static>>(
            || RenderTarget::Offscreen { prefer_bgra_on_dx12 },
            size,
            self.present_mode,
            self.frame_latency_mode,
            self.backend,
            self.default_font_coverage,
            self.default_font_search_paths.clone(),
        )?;
        for texture in self.pending_textures.drain(..) {
            gpu.upsert_rgba_texture(texture.id, texture.width, texture.height, &texture.rgba)?;
        }
        self.install_gpu(gpu);
        Ok(())
    }

    pub fn attach_surface<T>(
        &mut self,
        window: T,
        display: impl wgpu::wgt::WgpuHasDisplayHandle + Clone,
        size: SurfaceSize,
    ) -> Result<()>
    where
        T: Into<wgpu::SurfaceTarget<'static>> + Clone,
    {
        let mut gpu = WgpuRenderer::new_with_fallbacks(
            || RenderTarget::Window(window.clone(), Box::new(display.clone())),
            size,
            self.present_mode,
            self.frame_latency_mode,
            self.backend,
            self.default_font_coverage,
            self.default_font_search_paths.clone(),
        )?;
        for texture in self.pending_textures.drain(..) {
            if let Err(error) =
                gpu.upsert_rgba_texture(texture.id, texture.width, texture.height, &texture.rgba)
            {
                tracing::warn!(texture_id = texture.id.0, %error, "skipping unsupported pending texture");
            }
        }
        self.install_gpu(gpu);
        Ok(())
    }

    /// Replace a lost device or window surface with a new renderer on the same window.
    ///
    /// The old surface is released before the new one is created, because a
    /// window can own only one swapchain. Only CPU-side state survives: fonts,
    /// deferred skin frames, textures queued while no GPU was attached and skin
    /// contexts. Every texture uploaded to the old device is gone, so the caller
    /// must upload them again. On error no GPU is attached and the call can be
    /// retried later.
    pub fn recreate_surface<T>(
        &mut self,
        window: T,
        display: impl wgpu::wgt::WgpuHasDisplayHandle + Clone,
        size: SurfaceSize,
    ) -> Result<()>
    where
        T: Into<wgpu::SurfaceTarget<'static>> + Clone,
    {
        if let Some(gpu) = &self.gpu {
            tracing::warn!(
                backend = ?gpu.adapter_info.backend,
                gpu = %gpu.adapter_info.name,
                device_lost = gpu.device_loss.is_lost(),
                "releasing the failed renderer before recreation"
            );
        }
        self.detach_surface();
        self.attach_surface(window, display, size)?;
        if let Some(gpu) = &self.gpu {
            tracing::info!(
                backend = ?gpu.adapter_info.backend,
                gpu = %gpu.adapter_info.name,
                driver = %gpu.adapter_info.driver,
                driver_info = %gpu.adapter_info.driver_info,
                width = size.width,
                height = size.height,
                "renderer recreated on the existing window"
            );
        }
        Ok(())
    }

    fn install_gpu(&mut self, gpu: WgpuRenderer) {
        *self.upload_target.write().unwrap_or_else(|error| error.into_inner()) =
            Some(GpuUploadTarget {
                device: gpu.device.clone(),
                queue: gpu.queue.clone(),
                generation: gpu.generation,
            });
        self.gpu = Some(gpu);
        self.deferred.forget_gpu();
        self.install_pending_sprite_sheets();
    }

    /// Whether a GPU device is attached. False before the first window, after
    /// `detach_surface` and while a failed renderer waits for recreation.
    pub fn gpu_attached(&self) -> bool {
        self.gpu.is_some()
    }

    /// Debug only: make the attached device fail as a driver reset would. The
    /// device is destroyed, so later GPU calls fail as they do after a real loss,
    /// and the next frame reports `SurfaceFailureKind::DeviceLost`.
    pub fn simulate_device_loss(&mut self, reason: &str) {
        let Some(gpu) = &self.gpu else {
            return;
        };
        tracing::warn!(reason, "simulating renderer device loss");
        gpu.device_loss.notify(wgpu::DeviceLostReason::Unknown, format!("simulated: {reason}"));
        gpu.device.destroy();
    }

    pub fn effective_backend(&self) -> Option<WgpuBackend> {
        self.gpu.as_ref().and_then(|gpu| match gpu.adapter_info.backend {
            wgpu::Backend::Vulkan => Some(WgpuBackend::Vulkan),
            wgpu::Backend::Metal => Some(WgpuBackend::Metal),
            wgpu::Backend::Dx12 => Some(WgpuBackend::Dx12),
            wgpu::Backend::Gl => Some(WgpuBackend::Gl),
            _ => None,
        })
    }

    /// `max_texture_dimension_2d` of the attached device, or `None` without a GPU.
    pub fn max_texture_dimension_2d(&self) -> Option<u32> {
        self.gpu.as_ref().map(|gpu| gpu.device.limits().max_texture_dimension_2d)
    }

    /// Uploads an animated skin source as a beatoraja sprite sheet laid out for the attached
    /// device and returns its size. Without a GPU the frames wait until a device attaches;
    /// the returned provisional size is then corrected in every installed skin context.
    pub fn upsert_skin_sprite_sheet(
        &mut self,
        id: TextureId,
        animation: std::sync::Arc<crate::assets::AnimatedImage>,
    ) -> Result<SkinImageSize> {
        let Some(limit) = self.max_texture_dimension_2d() else {
            self.forget_deferred_image(id);
            self.pending_textures.retain(|texture| texture.id != id);
            self.pending_sprite_sheets.retain(|sheet| sheet.id != id);
            let (width, height) =
                crate::assets::sprite_sheet::provisional_sprite_sheet_size(&animation);
            self.pending_sprite_sheets.push(PendingSpriteSheet { id, animation });
            return Ok(SkinImageSize { width: width as f32, height: height as f32 });
        };
        self.upsert_skin_sprite_sheet_for_limit(id, &animation, limit)
    }

    fn upsert_skin_sprite_sheet_for_limit(
        &mut self,
        id: TextureId,
        animation: &crate::assets::AnimatedImage,
        limit: u32,
    ) -> Result<SkinImageSize> {
        let sheet = crate::assets::build_skin_sprite_sheet(animation, limit)?;
        self.upsert_image_asset(id, &sheet)?;
        Ok(SkinImageSize { width: sheet.width as f32, height: sheet.height as f32 })
    }

    /// Lays out sprite sheets that waited for a device and fixes the source sizes the skin
    /// contexts got before it existed.
    fn install_pending_sprite_sheets(&mut self) {
        if let Some(limit) = self.max_texture_dimension_2d() {
            self.layout_pending_sprite_sheets(limit);
        }
    }

    pub(super) fn layout_pending_sprite_sheets(&mut self, limit: u32) {
        for PendingSpriteSheet { id, animation } in std::mem::take(&mut self.pending_sprite_sheets)
        {
            // The frames are dropped as soon as their sheet exists.
            let size = match self.upsert_skin_sprite_sheet_for_limit(id, &animation, limit) {
                Ok(size) => size,
                Err(error) => {
                    tracing::warn!(texture_id = id.0, error = %format!("{error:#}"), "skipping animated skin texture that does not fit the GPU");
                    self.remove_image_texture(id);
                    continue;
                }
            };
            for context in [
                &mut self.play_skin_context,
                &mut self.select_skin_context,
                &mut self.decide_skin_context,
                &mut self.result_skin_context,
            ] {
                context.update_texture_source_size(crate::skin::SkinTextureId(id.0), size);
            }
        }
    }

    /// Drop GPU resources that depend on the window surface while the app still
    /// owns the native window.
    pub fn detach_surface(&mut self) {
        self.deferred.forget_gpu();
        self.pending_egui = None;
        // Workers holding a `GpuUploader` stop uploading to the old device.
        *self.upload_target.write().unwrap_or_else(|error| error.into_inner()) = None;
        let Some(gpu) = self.gpu.take() else {
            return;
        };
        gpu.device_loss.begin_shutdown();
        // A lost device has no work left to finish.
        if !gpu.device_loss.is_lost() {
            gpu.wait_idle_before_drop();
        }
    }

    pub fn upsert_rgba_texture(
        &mut self,
        id: TextureId,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<()> {
        validate_rgba_texture(width, height, &rgba)?;
        if let Some(gpu) = &mut self.gpu {
            gpu.upsert_rgba_texture(id, width, height, &rgba)?;
        } else {
            self.queue_pending_texture(PendingTexture { id, width, height, rgba });
        }
        self.forget_deferred_image(id);
        Ok(())
    }

    pub fn upsert_rgba_texture_ref(
        &mut self,
        id: TextureId,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<()> {
        validate_rgba_texture(width, height, rgba)?;
        if let Some(gpu) = &mut self.gpu {
            gpu.upsert_rgba_texture(id, width, height, rgba)?;
        } else {
            self.queue_pending_texture(PendingTexture { id, width, height, rgba: rgba.to_vec() });
        }
        self.forget_deferred_image(id);
        Ok(())
    }

    /// Without a GPU only the latest image of each ID is kept, so per-frame
    /// uploads (videos, animations) cannot grow the queue while none is attached.
    fn queue_pending_texture(&mut self, texture: PendingTexture) {
        self.pending_sprite_sheets.retain(|sheet| sheet.id != texture.id);
        self.pending_textures.retain(|pending| pending.id != texture.id);
        self.pending_textures.push(texture);
    }

    /// Upload tightly packed limited-range BT.601 Y, U and V planes.
    pub fn upsert_yuv420_texture(
        &mut self,
        id: TextureId,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<()> {
        self.gpu
            .as_mut()
            .context("video planes require a GPU")?
            .upsert_yuv420_texture(id, width, height, pixels)?;
        self.forget_deferred_image(id);
        Ok(())
    }

    pub fn upsert_image_asset(&mut self, id: TextureId, asset: &RgbaImageAsset) -> Result<()> {
        asset.validate()?;
        self.upsert_rgba_texture_ref(id, asset.width, asset.height, &asset.pixels)
    }

    /// skin upload worker 用に、GPU アップロード機能の clone を取り出す。
    /// surface 未接続 (`gpu` が None) の間は `None`。
    /// 返り値は `Send + Clone` なので別スレッドへ渡せる。renderer を作り直すと、
    /// 取得済みの uploader も新しい device へアップロードする。
    pub fn gpu_uploader(&self) -> Option<GpuUploader> {
        self.gpu.as_ref().map(|_| GpuUploader { target: self.upload_target.clone() })
    }

    /// worker でアップロード済みの `PreparedTexture` をテクスチャ表へ差し込む。
    /// surface 未接続時と、作り直す前の device で作ったテクスチャは捨てて `false` を返す。
    /// 別 device のテクスチャを描画に使うと wgpu の検証エラーになるため。
    pub fn insert_prepared_texture(&mut self, id: TextureId, prepared: PreparedTexture) -> bool {
        let Some(gpu) = &mut self.gpu else {
            tracing::warn!(
                texture_id = id.0,
                "dropping prepared texture because gpu surface is not attached"
            );
            return false;
        };
        if prepared.generation != gpu.generation {
            tracing::warn!(
                texture_id = id.0,
                "dropping prepared texture uploaded to a replaced GPU device"
            );
            return false;
        }
        gpu.image_textures.insert(id, prepared);
        gpu.image_bind_group_cache.retain(|(texture_id, _), _| *texture_id != id);
        self.forget_deferred_image(id);
        true
    }

    pub fn active_skin_texture_ids(&self) -> std::collections::HashSet<crate::skin::SkinTextureId> {
        [
            &self.play_skin_context,
            &self.select_skin_context,
            &self.decide_skin_context,
            &self.result_skin_context,
        ]
        .into_iter()
        .flat_map(|context| context.texture_ids())
        .collect()
    }

    pub fn remove_image_texture(&mut self, id: TextureId) {
        if id == TextureId(0) {
            return;
        }
        self.pending_textures.retain(|texture| texture.id != id);
        self.pending_sprite_sheets.retain(|sheet| sheet.id != id);
        if let Some(gpu) = &mut self.gpu {
            gpu.image_textures.remove(&id);
            gpu.image_bind_group_cache.retain(|(texture, _), _| *texture != id);
        }
        self.forget_deferred_image(id);
    }

    pub fn load_png_texture(&mut self, id: TextureId, path: &std::path::Path) -> Result<()> {
        let asset = load_png_rgba(path)?;
        self.upsert_image_asset(id, &asset)
    }

    pub fn load_font(&mut self, id: impl Into<String>, path: &std::path::Path) -> Result<()> {
        let id = id.into();
        let bytes = std::fs::read(path)
            .with_context(|| format!("failed to read font: {}", path.display()))?;
        let font = TextFace::from_vec(id.as_str(), bytes, 0)
            .map_err(|error| anyhow!("failed to parse font {}: {error}", path.display()))?;
        self.insert_vector_font(id, font);
        if let Some(gpu) = &mut self.gpu {
            gpu.reset_text_atlas();
        }
        Ok(())
    }

    pub fn load_bitmap_font(
        &mut self,
        id: impl Into<String>,
        path: &std::path::Path,
    ) -> Result<()> {
        let font = load_bitmap_font(path)?;
        self.insert_bitmap_font_entry(id.into(), font);
        if let Some(gpu) = &mut self.gpu {
            gpu.reset_text_atlas();
        }
        Ok(())
    }

    /// 事前に読み込んだフォントバイト列を登録する。
    /// バックグラウンドスレッドで I/O を済ませた後に main スレッドから登録する用途。
    pub fn install_font_bytes(&mut self, id: impl Into<String>, bytes: Vec<u8>) -> Result<()> {
        let id = id.into();
        let font = TextFace::from_vec(id.as_str(), bytes, 0)
            .map_err(|error| anyhow!("failed to parse font bytes: {error}"))?;
        self.insert_vector_font(id, font);
        if let Some(gpu) = &mut self.gpu {
            gpu.reset_text_atlas();
        }
        Ok(())
    }

    /// 事前にパース済みの bitmap font を登録する。
    pub fn install_bitmap_font(&mut self, id: impl Into<String>, font: BitmapFont) {
        self.insert_bitmap_font_entry(id.into(), font);
        if let Some(gpu) = &mut self.gpu {
            gpu.reset_text_atlas();
        }
    }

    pub(super) fn insert_vector_font(&mut self, id: String, font: TextFace) {
        self.bitmap_fonts.remove(&id);
        self.fonts.insert(id, font);
        self.rebuild_font_sets();
    }

    pub(super) fn insert_bitmap_font_entry(&mut self, id: String, font: BitmapFont) {
        self.fonts.remove(&id);
        self.bitmap_fonts.insert(id, font);
        self.rebuild_font_sets();
    }

    /// スキンフォントの beatoraja `font.fallback` を、登録済みフォント ID の順で設定する。
    ///
    /// 主フォントに無い文字は fallback を先頭から探し、その後に BMZ が解決した
    /// OS フォント、最後に欠字表示を使う。未登録の ID は登録された時点で有効になる。
    /// 変更が無ければ何もしない。
    pub fn set_font_fallbacks(&mut self, id: impl Into<String>, fallbacks: Vec<String>) {
        let id = id.into();
        let changed = if fallbacks.is_empty() {
            self.font_fallbacks.remove(&id).is_some()
        } else if self.font_fallbacks.get(&id) == Some(&fallbacks) {
            false
        } else {
            self.font_fallbacks.insert(id, fallbacks);
            true
        };
        if changed {
            self.rebuild_font_sets();
            if let Some(gpu) = &mut self.gpu {
                gpu.reset_text_atlas();
            }
        }
    }

    fn rebuild_font_sets(&mut self) {
        self.font_sets = SkinFontSets::new(&self.fonts, &self.bitmap_fonts, &self.font_fallbacks);
    }

    pub fn set_skin_context(&mut self, skin_context: SkinContext) {
        self.set_play_skin_context(skin_context, false);
    }

    fn skin_context_for(&self, scene: SkinRuntimeScene) -> &SkinContext {
        match scene {
            SkinRuntimeScene::Play => &self.play_skin_context,
            SkinRuntimeScene::Select => &self.select_skin_context,
            SkinRuntimeScene::Decide => &self.decide_skin_context,
            SkinRuntimeScene::Result => &self.result_skin_context,
        }
    }

    /// Queue a clicked Lua `act` event of the scene's skin. It runs at the start
    /// of that skin's next frame. False when `event_id` is not a Lua `act`.
    pub fn queue_skin_lua_act(
        &self,
        scene: SkinRuntimeScene,
        event_id: i32,
        arg1: i32,
        arg2: i32,
    ) -> bool {
        self.skin_context_for(scene).queue_lua_act(event_id, arg1, arg2)
    }

    pub fn queue_skin_lua_float_writer(
        &self,
        scene: SkinRuntimeScene,
        event_id: i32,
        value: f32,
    ) -> bool {
        self.skin_context_for(scene).queue_lua_float_writer(event_id, value)
    }

    /// The Lua callback or display button under a Play or Decide click, tested against
    /// the last drawn frame. Select and Result have their own hit tests. The
    /// hit rect is in normalized surface coordinates, like `x` / `y`.
    pub fn skin_lua_act_click_hit(
        &self,
        scene: SkinRuntimeScene,
        x: f32,
        y: f32,
    ) -> Option<SkinClickHit> {
        let policy = match scene {
            SkinRuntimeScene::Play => self.play_skin_canvas_render_policy(),
            SkinRuntimeScene::Decide => self.decide_skin_canvas_render_policy(),
            SkinRuntimeScene::Select | SkinRuntimeScene::Result => return None,
        };
        self.skin_click_hit(policy, x, y, |x, y| {
            self.skin_context_for(scene).last_frame_lua_act_hit(x, y)
        })
    }

    /// Hit-tests a surface point on a skin canvas. Without a surface the two
    /// coordinate spaces are the same.
    fn skin_click_hit(
        &self,
        policy: CanvasRenderPolicy,
        x: f32,
        y: f32,
        hit_test: impl FnOnce(f32, f32) -> Option<SkinClickHit>,
    ) -> Option<SkinClickHit> {
        match self.gpu.as_ref().map(WgpuRenderer::surface_size) {
            Some(surface) => CanvasViewport::from_policy(surface, policy).click_hit(x, y, hit_test),
            None => hit_test(x, y),
        }
    }

    /// Effects requested by the scene skin's Lua `act` / event actions.
    pub fn take_skin_lua_effects(
        &self,
        scene: SkinRuntimeScene,
    ) -> Vec<bmz_skin_document::SkinLuaEffect> {
        self.skin_context_for(scene).take_lua_effects()
    }

    /// `preserve_dynamic_timers` が true のとき、プレイ中のスキン差し替え向けに
    /// `timer_observe_boolean` の経過時刻を維持する。
    pub fn set_play_skin_context(
        &mut self,
        skin_context: SkinContext,
        preserve_dynamic_timers: bool,
    ) {
        if !preserve_dynamic_timers {
            self.play_dynamic_timer_runtime.reset();
        }
        self.play_skin_context = skin_context;
        self.deferred.forget_sequences();
    }

    /// A successful in-scene seek replaces the gameplay input stream. Keep
    /// STARTINPUT, custom timers and skin flags running across the seek.
    pub fn reset_play_key_log(&mut self) {
        self.play_dynamic_timer_runtime.reset_key_log();
    }

    pub fn set_select_skin_context(&mut self, skin_context: SkinContext) {
        self.select_dynamic_timer_runtime.reset();
        self.select_skin_context = skin_context;
        self.deferred.forget_sequences();
    }

    pub fn set_decide_skin_context(&mut self, skin_context: SkinContext) {
        self.decide_dynamic_timer_runtime.reset();
        self.decide_skin_context = skin_context;
        self.deferred.forget_sequences();
    }

    pub fn set_result_skin_context(&mut self, skin_context: SkinContext) {
        self.result_skin_context = skin_context;
        self.result_dynamic_timer_runtime.reset_for_document(self.result_skin_context.document());
        self.deferred.forget_sequences();
    }

    /// Refresh load-time values without restarting Result timers or event state.
    pub fn refresh_result_skin_context(&mut self, skin_context: SkinContext) {
        self.result_skin_context = skin_context;
        self.deferred.forget_sequences();
    }

    /// リザルトスキンが定義する内部 runtime event を dispatch する。
    ///
    /// クリック入力などを app 層が解決した後に呼ぶ。event が未定義なら false。
    pub fn dispatch_result_skin_runtime_event(&mut self, event_id: i32) -> bool {
        let Some(document) = self.result_skin_context.document() else {
            return false;
        };
        self.result_dynamic_timer_runtime.dispatch_runtime_event(document, event_id)
    }

    /// 同じリザルトスキンで新しい scene に入る際、runtime state を初期化する。
    pub fn reset_result_skin_runtime(&mut self) {
        self.result_dynamic_timer_runtime.reset_for_document(self.result_skin_context.document());
    }

    /// リザルトスキンが宣言する終了フェードアウト時間 (ms)。
    /// ドキュメントスキンが無い場合や未指定の場合は 0 を返す。
    pub fn result_skin_fadeout_ms(&self) -> i32 {
        self.result_skin_context.document().map(|document| document.fadeout).unwrap_or(0).max(0)
    }

    pub fn result_skin_timer_animation_duration_ms(&self, timer: i32) -> i32 {
        self.result_skin_context.timer_animation_duration_ms(timer)
    }

    /// Only suppress the system pointer when the last plan actually emitted cursor artwork.
    pub fn select_skin_cursor_drawn(&self) -> bool {
        self.select_skin_context.select_cursor_drawn()
    }

    pub fn result_skin_cursor_drawn(&self) -> bool {
        self.result_skin_context.result_cursor_drawn()
    }

    /// 選曲スキンの document (設定 UI が property/offset 定義を読むため公開)。
    pub fn select_skin_document(&self) -> Option<&SkinDocument> {
        self.select_skin_context.document()
    }

    /// Surface 全体の左上原点正規化座標を select skin canvas 座標へ変換する。
    /// レターボックス領域なら `None` を返す。
    pub fn select_skin_mouse_position(
        &self,
        surface_position: Option<(f32, f32)>,
    ) -> Option<(f32, f32)> {
        let (x, y) = surface_position?;
        self.select_skin_canvas_point(x, y)
    }

    /// Surface 全体の左上原点正規化座標を result skin canvas 座標へ変換する。
    /// レターボックス領域なら `None` を返す。
    pub fn result_skin_mouse_position(
        &self,
        surface_position: Option<(f32, f32)>,
    ) -> Option<(f32, f32)> {
        let (x, y) = surface_position?;
        self.result_skin_canvas_point(x, y)
    }

    /// The hit rect is in normalized surface coordinates, like `x` / `y`.
    pub fn select_skin_click_hit(
        &self,
        snapshot: &crate::scene::SelectSnapshot,
        x: f32,
        y: f32,
    ) -> Option<SkinClickHit> {
        self.prepare_select_skin_click_test(snapshot)(x, y)
    }

    /// Queries multiple surface points against the same snapshot and last drawn Lua frame.
    pub fn prepare_select_skin_click_test(
        &self,
        snapshot: &crate::scene::SelectSnapshot,
    ) -> impl Fn(f32, f32) -> Option<SkinClickHit> {
        let detail_options_only =
            snapshot.detail_options.is_some() && self.select_uses_detail_options();
        let hits = std::cell::LazyCell::new(move || {
            let closed = self.select_without_detail_options_exit(snapshot);
            self.select_skin_context.select_click_hits(closed.as_ref().unwrap_or(snapshot))
        });
        let policy = self.select_skin_canvas_render_policy();
        move |x, y| {
            self.skin_click_hit(policy, x, y, |x, y| {
                SkinClickHit::topmost_at(&hits, x, y).filter(|hit| {
                    !detail_options_only
                        || matches!(hit.target, SkinClickTarget::Event { event_id, .. } if bmz_skin_document::is_detail_options_event(event_id))
                })
            })
        }
    }

    /// Search input bounds in normalized surface coordinates, including the
    /// select skin canvas viewport and letterboxing.
    pub fn select_skin_search_input_rect(
        &self,
        snapshot: &crate::scene::SelectSnapshot,
    ) -> Option<Rect> {
        let closed = self.select_without_detail_options_exit(snapshot);
        let rect = self
            .select_skin_context
            .select_search_input_rect(closed.as_ref().unwrap_or(snapshot))?;
        let Some(surface) = self.gpu.as_ref().map(WgpuRenderer::surface_size) else {
            return Some(rect);
        };
        let viewport =
            CanvasViewport::from_policy(surface, self.select_skin_canvas_render_policy());
        Some(viewport.transform_rect(rect))
    }

    /// The hit rect is in normalized surface coordinates, like `x` / `y`.
    pub fn result_skin_click_hit(
        &self,
        snapshot: &crate::scene::ResultSnapshot,
        x: f32,
        y: f32,
    ) -> Option<SkinClickHit> {
        let document = self.result_skin_context.document()?;
        let mut state = crate::plan::result_skin_draw_state_for_document(snapshot, document);
        state.start_input_ms =
            crate::skin::skin_start_input_elapsed_ms(state.elapsed_ms, document.input);
        self.skin_click_hit(self.result_skin_canvas_render_policy(), x, y, |x, y| {
            self.result_skin_context.result_click_hit(&state, x, y)
        })
    }

    pub fn result_skin_slider_hit(
        &self,
        snapshot: &crate::scene::ResultSnapshot,
        x: f32,
        y: f32,
    ) -> Option<SkinSliderHit> {
        let (x, y) = self.result_skin_canvas_point(x, y)?;
        let document = self.result_skin_context.document()?;
        let mut state = crate::plan::result_skin_draw_state_for_document(snapshot, document);
        state.start_input_ms =
            crate::skin::skin_start_input_elapsed_ms(state.elapsed_ms, document.input);
        self.result_skin_context.result_slider_hit(&state, x, y)
    }

    /// Moves the captured result slider. Outside the canvas the cursor is
    /// clamped to its edge so the slider reaches its ends.
    pub fn result_skin_slider_drag(
        &self,
        snapshot: &crate::scene::ResultSnapshot,
        target: SkinSliderHit,
        x: f32,
        y: f32,
    ) -> Option<SkinSliderHit> {
        let (x, y) = self.result_skin_canvas_point_clamped(x, y);
        let document = self.result_skin_context.document()?;
        let mut state = crate::plan::result_skin_draw_state_for_document(snapshot, document);
        state.start_input_ms =
            crate::skin::skin_start_input_elapsed_ms(state.elapsed_ms, document.input);
        self.result_skin_context.result_slider_drag(&state, target, x, y)
    }

    pub fn select_skin_slider_hit(
        &self,
        snapshot: &crate::scene::SelectSnapshot,
        x: f32,
        y: f32,
    ) -> Option<SkinSliderHit> {
        if snapshot.detail_options.is_some() && self.select_uses_detail_options() {
            return None;
        }
        let (x, y) = self.select_skin_canvas_point(x, y)?;
        let closed = self.select_without_detail_options_exit(snapshot);
        self.select_skin_context.select_slider_hit(closed.as_ref().unwrap_or(snapshot), x, y)
    }

    /// Moves the captured slider. Outside the canvas the cursor is
    /// clamped to its edge so the slider reaches its ends.
    pub fn select_skin_slider_drag(
        &self,
        snapshot: &crate::scene::SelectSnapshot,
        target: SkinSliderHit,
        x: f32,
        y: f32,
    ) -> Option<SkinSliderHit> {
        let (x, y) = self.select_skin_canvas_point_clamped(x, y);
        let closed = self.select_without_detail_options_exit(snapshot);
        self.select_skin_context.select_slider_drag(
            closed.as_ref().unwrap_or(snapshot),
            target,
            x,
            y,
        )
    }

    /// Whether the point is over the embedded skin settings of an LR2 select skin
    /// (rows, customize buttons and the list's slider).
    pub fn select_skin_lr2_settings_contains(
        &self,
        snapshot: &crate::scene::SelectSnapshot,
        x: f32,
        y: f32,
    ) -> bool {
        self.select_skin_canvas_point(x, y).is_some_and(|(x, y)| {
            self.select_skin_context.select_lr2_skin_settings_contains(snapshot, x, y)
        })
    }

    /// The exiting detail panel is only drawn. Clicks and sliders hit the select
    /// screen as if the panel had already closed.
    fn select_without_detail_options_exit(
        &self,
        snapshot: &crate::scene::SelectSnapshot,
    ) -> Option<crate::scene::SelectSnapshot> {
        let closing = self
            .select_skin_document()
            .is_some_and(|doc| doc.uses_detail_options() && doc.bmz_detail_options_close)
            && snapshot.closing_detail_options().is_some();
        closing.then(|| crate::scene::SelectSnapshot {
            detail_options_closing: None,
            ..snapshot.clone()
        })
    }

    fn select_uses_detail_options(&self) -> bool {
        self.select_skin_document().is_some_and(SkinDocument::uses_detail_options)
    }

    /// プレイスキンの document。
    pub fn play_skin_document(&self) -> Option<&SkinDocument> {
        self.play_skin_context.document()
    }

    /// Play skin の beatoraja `practice` destination を、surface 全体の
    /// 左上原点正規化座標へ変換して返す。
    pub fn play_skin_practice_position(&self) -> Option<(f32, f32)> {
        let position = self.play_skin_context.document()?.practice_destination_position()?;
        let Some(surface) = self.gpu.as_ref().map(WgpuRenderer::surface_size) else {
            return Some(position);
        };
        let viewport = CanvasViewport::from_policy(surface, self.play_skin_canvas_render_policy());
        Some((
            viewport.rect.x + position.0 * viewport.rect.width,
            viewport.rect.y + position.1 * viewport.rect.height,
        ))
    }

    /// The x range of the play lanes, 0..1 of the whole surface.
    pub fn play_lane_extent(
        &self,
        snapshot: &crate::snapshot::RenderSnapshot,
    ) -> Option<(f32, f32)> {
        let (x0, x1) = crate::plan::play_lane_x_extent(snapshot, &self.play_skin_context)?;
        let Some(surface) = self.gpu.as_ref().map(WgpuRenderer::surface_size) else {
            return Some((x0, x1));
        };
        let viewport = CanvasViewport::from_policy(surface, self.play_skin_canvas_render_policy());
        Some((
            viewport.rect.x + x0 * viewport.rect.width,
            viewport.rect.x + x1 * viewport.rect.width,
        ))
    }

    pub fn set_play_skin_user_selected_options(&mut self, enabled_options: Vec<i32>) -> bool {
        self.play_skin_context.set_user_selected_options(enabled_options)
    }

    /// Updates only layout; texture handles, fonts and animation timers stay installed.
    pub fn set_play_qwilight_offsets(
        &mut self,
        values: &std::collections::BTreeMap<i32, bmz_skin_document::QwilightOffsetValue>,
    ) -> bool {
        let updated = self.play_skin_context.apply_qwilight_offsets(values);
        if updated {
            self.deferred.forget_sequences();
        }
        updated
    }

    pub fn play_skin_timer_animation_duration_ms(&self, timer: i32) -> i32 {
        self.play_skin_context.timer_animation_duration_ms(timer)
    }

    /// Result-settled animation a cleared finish without a full combo
    /// waits for. Zero unless the skin opts in with `bmzPlayClearCompletion`,
    /// so other skins keep beatoraja's `finishmargin`.
    pub fn play_skin_clear_completion_ms(&self) -> i32 {
        if self.play_skin_document().is_some_and(|document| document.bmz_play_clear_completion) {
            self.play_skin_timer_animation_duration_ms(crate::skin::SKIN_TIMER_BMZ_RESULT_SETTLED)
        } else {
            0
        }
    }

    /// 決定スキンの document。
    pub fn decide_skin_document(&self) -> Option<&SkinDocument> {
        self.decide_skin_context.document()
    }

    /// リザルトスキンの document。
    pub fn result_skin_document(&self) -> Option<&SkinDocument> {
        self.result_skin_context.document()
    }

    pub fn resize_surface(&mut self, size: SurfaceSize) -> Result<()> {
        let Some(gpu) = &mut self.gpu else {
            return Ok(());
        };
        gpu.resize(size)
    }

    /// Retry only when due. Call from the event loop before building the next
    /// scene, so skin screen-size updates use the successfully applied size.
    pub fn retry_surface_configuration(&mut self, now: Instant) -> bool {
        self.gpu.as_mut().is_some_and(|gpu| gpu.retry_surface(now))
    }

    /// Refresh the physical window dimensions before retrying, including when
    /// Outdated arrives before winit has delivered the corresponding Resized.
    pub fn update_surface_physical_size(&mut self, size: SurfaceSize) {
        if let Some(recovery) = self.gpu.as_mut().and_then(|gpu| gpu.surface_recovery.as_mut()) {
            recovery.refresh_physical_size(size);
        }
    }

    pub fn surface_retry_deadline(&self) -> Option<Instant> {
        self.gpu.as_ref()?.surface_recovery.as_ref()?.retry_deadline()
    }

    /// Offscreen output is not subject to window recovery or minimization.
    pub fn surface_drawing_suspended(&self) -> bool {
        self.gpu
            .as_ref()
            .is_some_and(|gpu| gpu.device_loss.is_lost() || gpu.surface_blocked_status().is_some())
    }

    /// Report a terminal failure once; keep acquisition disabled after reporting.
    pub fn take_surface_failure(&mut self) -> Option<SurfaceFailure> {
        let gpu = self.gpu.as_mut()?;
        let _ = gpu.check_device_loss();
        gpu.surface_recovery.as_mut()?.take_failure()
    }

    /// Final output dimensions, independent of skin coordinates and internal scaling.
    pub fn render_target_size(&self) -> [u32; 2] {
        self.gpu.as_ref().map_or([0, 0], |gpu| {
            let size = gpu.surface_size();
            [size.width, size.height]
        })
    }

    /// Pixel dimensions of the Play canvas after fitting and internal resolution.
    pub fn play_canvas_size(&self) -> [u32; 2] {
        self.gpu.as_ref().map_or([0, 0], |gpu| {
            let surface = gpu.surface_size();
            let policy = self.play_skin_canvas_render_policy();
            let target = policy
                .internal_render_size(surface, self.internal_resolution_mode)
                .unwrap_or(surface);
            let content = CanvasViewport::from_policy(target, policy).content_size();
            [content.width, content.height]
        })
    }

    /// Required full-texture dimensions for the prepared Play draw commands.
    /// An absent texture keeps its previous decode size until it is drawn again.
    pub fn play_video_sample_sizes(&self) -> [Option<(TextureId, [u32; 2])>; 4] {
        let canvas = self.play_canvas_size();
        let (Some(AppSceneSnapshot::Play(snapshot)), Some(plan)) =
            (&self.last_scene, &self.last_plan)
        else {
            return [None; 4];
        };
        let mut sizes =
            [snapshot.bga_base, snapshot.bga_layer, snapshot.bga_layer2, snapshot.bga_poor].map(
                |frame| {
                    frame
                        .filter(|frame| frame.is_video)
                        .map(|frame| (TextureId(frame.texture_id), [0; 2]))
                },
            );
        if !canvas.contains(&0) && sizes.iter().any(Option::is_some) {
            collect_video_sample_sizes(&plan.commands, canvas, &mut sizes);
        }
        sizes.map(|entry| entry.filter(|(_, size)| !size.contains(&0)))
    }

    pub fn render_scene(&mut self, scene: AppSceneSnapshot) -> Result<()> {
        self.render_scene_status(scene).map(|_| ())
    }

    pub fn render_scene_status(&mut self, scene: AppSceneSnapshot) -> Result<RenderSurfaceStatus> {
        self.prepare_scene(scene);
        self.render_last_plan()
    }

    /// Evaluate the scene exactly once before uploading assets needed by the
    /// resulting plan. Call `render_last_plan` to submit the prepared frame.
    pub fn prepare_scene(&mut self, mut scene: AppSceneSnapshot) {
        let size = self.render_target_size();
        match &mut scene {
            AppSceneSnapshot::Select(snapshot) => snapshot.screen_size = size,
            AppSceneSnapshot::Decide(snapshot) | AppSceneSnapshot::Play(snapshot) => {
                snapshot.screen_size = size
            }
            AppSceneSnapshot::Result(snapshot) => snapshot.screen_size = size,
        }
        let entering_scene = self.last_scene.as_ref().is_none_or(|previous| {
            std::mem::discriminant(previous) != std::mem::discriminant(&scene)
        });
        if entering_scene {
            match &scene {
                AppSceneSnapshot::Select(_) => self
                    .select_dynamic_timer_runtime
                    .reset_for_document(self.select_skin_context.document()),
                AppSceneSnapshot::Decide(_) => self
                    .decide_dynamic_timer_runtime
                    .reset_for_document(self.decide_skin_context.document()),
                AppSceneSnapshot::Play(_) => self
                    .play_dynamic_timer_runtime
                    .reset_for_document(self.play_skin_context.document()),
                AppSceneSnapshot::Result(_) => self
                    .result_dynamic_timer_runtime
                    .reset_for_document(self.result_skin_context.document()),
            }
        }
        let plan_start = Instant::now();
        let plan = match &scene {
            AppSceneSnapshot::Select(_) => DrawPlan::from_scene_with_skin(
                &scene,
                &self.select_skin_context,
                &mut self.select_dynamic_timer_runtime,
            ),
            AppSceneSnapshot::Decide(_) => DrawPlan::from_scene_with_skin(
                &scene,
                &self.decide_skin_context,
                &mut self.decide_dynamic_timer_runtime,
            ),
            AppSceneSnapshot::Play(_) => DrawPlan::from_scene_with_skin(
                &scene,
                &self.play_skin_context,
                &mut self.play_dynamic_timer_runtime,
            ),
            AppSceneSnapshot::Result(_) => DrawPlan::from_scene_with_skin(
                &scene,
                &self.result_skin_context,
                &mut self.result_dynamic_timer_runtime,
            ),
        };
        let plan_us = plan_start.elapsed().as_micros();
        let commands = plan.commands.len();
        self.last_plan_canvas_policy = self.canvas_policy_for_scene(&scene);
        self.last_scene = Some(scene);
        self.last_plan = Some(plan);

        self.last_frame_timings =
            Some(RenderFrameTimings { plan_us, commands, ..RenderFrameTimings::default() });
    }

    /// 次の描画フレームで重ねる egui の描画データを差し込む。
    ///
    /// `render_scene_status` / `render_last_plan` の呼び出しで消費される。
    pub fn set_egui_frame(&mut self, frame: EguiFrame) {
        self.pending_egui = Some(frame);
    }

    pub fn set_present_mode(&mut self, present_mode: WgpuPresentMode) -> Result<()> {
        self.present_mode = present_mode;
        if let Some(gpu) = &mut self.gpu {
            gpu.configure_presentation(
                present_mode,
                self.frame_latency_mode,
                SurfaceConfigureReason::PresentMode,
            );
        }
        Ok(())
    }

    pub fn set_frame_latency_mode(&mut self, mode: WgpuFrameLatencyMode) -> Result<()> {
        self.frame_latency_mode = mode;
        if let Some(gpu) = &mut self.gpu {
            gpu.configure_presentation(
                self.present_mode,
                mode,
                SurfaceConfigureReason::FrameLatency,
            );
        }
        Ok(())
    }

    pub fn set_internal_resolution_mode(&mut self, mode: InternalResolutionMode) {
        if self.internal_resolution_mode == mode {
            return;
        }
        self.internal_resolution_mode = mode;
        if let Some(gpu) = &mut self.gpu {
            gpu.clear_internal_scene_target();
        }
        tracing::info!(?mode, "internal resolution mode updated");
    }

    pub fn surface_presentation_status(&self) -> Option<SurfacePresentationStatus> {
        let gpu = self.gpu.as_ref()?;
        if !gpu.surface_size().is_drawable() {
            // An initially zero-sized window has no successful configuration yet.
            return None;
        }
        Some(SurfacePresentationStatus {
            requested_mode: self.present_mode,
            effective_mode: wgpu_present_mode_label(gpu.config.present_mode),
            maximum_frame_latency: gpu.config.desired_maximum_frame_latency,
        })
    }

    pub fn set_backend(&mut self, backend: WgpuBackend) {
        self.backend = backend;
    }

    pub fn requested_backend(&self) -> WgpuBackend {
        self.backend
    }

    /// 未指定テキストの CJK 字形で最優先する地域 coverage を変更する。
    ///
    /// 優先 face に無い文字は、他の全 CJK coverage と一般 sans-serif へ
    /// 文字単位で fallback する。スキンが明示指定したフォントには影響しない。
    pub fn set_default_font_coverage(&mut self, coverage: bmz_font::FontCoverage) {
        if self.default_font_coverage == coverage {
            return;
        }
        self.default_font_coverage = coverage;
        if let Some(gpu) = &mut self.gpu {
            gpu.set_default_font_coverage(coverage);
        }
    }

    /// 未指定テキストの fallback として使う、アプリ同梱フォントの検索ディレクトリを設定する。
    ///
    /// ここで指定した resource font は OS フォントより先に解決される。明示指定された
    /// スキンフォントの選択には影響しない。
    pub fn set_default_font_search_paths(&mut self, paths: Vec<PathBuf>) {
        if self.default_font_search_paths == paths {
            return;
        }
        self.default_font_search_paths = paths;
        if let Some(gpu) = &mut self.gpu {
            gpu.set_default_font_search_paths(self.default_font_search_paths.clone());
        }
    }

    pub fn render_last_plan(&mut self) -> Result<RenderSurfaceStatus> {
        self.render_last_plan_with_pre_present_notify(|| {})
    }

    /// Notify the window system immediately before presenting an acquired surface
    /// texture. Never called for headless output, skipped frames or acquisition
    /// failures: a frame callback requested without a commit could block redraws.
    pub fn render_last_plan_with_pre_present_notify(
        &mut self,
        notify: impl FnOnce(),
    ) -> Result<RenderSurfaceStatus> {
        self.prepare_deferred_images();
        let Some(gpu) = &mut self.gpu else {
            return Ok(RenderSurfaceStatus::SkippedNoSurface);
        };
        let Some(plan) = &self.last_plan else {
            // Viewer can spend several frames loading its first skin. Texture
            // deltas still form an ordered stream before a draw plan exists.
            if !gpu.check_device_loss()?
                && let Some(frame) = self.pending_egui.take()
            {
                gpu.egui.update_textures(&gpu.device, &gpu.queue, &frame);
                gpu.egui.free_textures(&frame);
            }
            return Ok(RenderSurfaceStatus::SkippedNoSurface);
        };
        let egui = self.pending_egui.take();

        let (status, gpu_timings) = gpu.render_plan(
            plan,
            self.last_plan_canvas_policy,
            self.internal_resolution_mode,
            &self.font_sets,
            egui.as_ref(),
            self.pending_screenshot.as_ref(),
            notify,
        )?;
        // A skipped frame has no image to capture. Keep the request until a
        // successful frame has queued the readback, including after recovery.
        if status == RenderSurfaceStatus::Rendered {
            self.pending_screenshot = None;
        }
        self.last_frame_timings = Some(RenderFrameTimings {
            draw_us: gpu_timings.draw_us,
            text_us: gpu_timings.text_us,
            geometry_us: gpu_timings.geometry_us,
            upload_us: gpu_timings.upload_us,
            submit_us: gpu_timings.submit_us,
            surface_us: gpu_timings.surface_us,
            bind_us: gpu_timings.bind_us,
            encode_us: gpu_timings.encode_us,
            queue_us: gpu_timings.queue_us,
            present_us: gpu_timings.present_us,
            steps: gpu_timings.steps,
            rect_steps: gpu_timings.rect_steps,
            image_steps: gpu_timings.image_steps,
            text_steps: gpu_timings.text_steps,
            rect_instances: gpu_timings.rect_instances,
            image_instances: gpu_timings.image_instances,
            text_instances: gpu_timings.text_instances,
            text_instance_upload_us: gpu_timings.text_instance_upload_us,
            text_atlas_upload_us: gpu_timings.text_atlas_upload_us,
            text_atlas_writes: gpu_timings.text_atlas_writes,
            text_atlas_upload_bytes: gpu_timings.text_atlas_upload_bytes,
            text_atlas_full_uploads: gpu_timings.text_atlas_full_uploads,
            text_atlas_region_uploads: gpu_timings.text_atlas_region_uploads,
            text_atlas_rebuilds: gpu_timings.text_atlas_rebuilds,
            ..self.last_frame_timings.unwrap_or_default()
        });
        Ok(status)
    }

    pub fn request_screenshot(&mut self, path: impl Into<PathBuf>) {
        self.pending_screenshot = Some(ScreenshotRequest {
            path: path.into(),
            copy_to_clipboard: false,
            clipboard: None,
        });
    }

    pub fn request_screenshot_with_clipboard(&mut self, path: impl Into<PathBuf>) {
        self.pending_screenshot =
            Some(ScreenshotRequest { path: path.into(), copy_to_clipboard: true, clipboard: None });
    }

    pub fn request_screenshot_with_clipboard_handler(
        &mut self,
        path: impl Into<PathBuf>,
        clipboard: std::sync::Arc<dyn ScreenshotClipboard>,
    ) {
        self.pending_screenshot = Some(ScreenshotRequest {
            path: path.into(),
            copy_to_clipboard: true,
            clipboard: Some(clipboard),
        });
    }

    /// 次の描画フレームでスクリーンショットを撮る予定があるか。
    ///
    /// 撮影フレームではトースト等の一時 UI を隠す判定に使う。
    pub fn has_pending_screenshot(&self) -> bool {
        self.pending_screenshot.is_some()
    }

    pub fn flush_pending_screenshots(&mut self) -> Result<()> {
        let Some(gpu) = &mut self.gpu else {
            return Ok(());
        };
        gpu.flush_pending_screenshots()
    }

    pub fn last_scene(&self) -> Option<&AppSceneSnapshot> {
        self.last_scene.as_ref()
    }

    pub fn last_plan(&self) -> Option<&DrawPlan> {
        self.last_plan.as_ref()
    }

    pub fn last_frame_timings(&self) -> Option<RenderFrameTimings> {
        self.last_frame_timings
    }

    fn select_skin_canvas_point(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let Some(surface) = self.gpu.as_ref().map(WgpuRenderer::surface_size) else {
            return Some((x, y));
        };
        let viewport =
            CanvasViewport::from_policy(surface, self.select_skin_canvas_render_policy());
        viewport.surface_to_canvas_point(x, y)
    }

    fn select_skin_canvas_point_clamped(&self, x: f32, y: f32) -> (f32, f32) {
        let Some(surface) = self.gpu.as_ref().map(WgpuRenderer::surface_size) else {
            return (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        };
        let viewport =
            CanvasViewport::from_policy(surface, self.select_skin_canvas_render_policy());
        viewport.surface_to_canvas_point_clamped(x, y)
    }

    fn result_skin_canvas_point_clamped(&self, x: f32, y: f32) -> (f32, f32) {
        let Some(surface) = self.gpu.as_ref().map(WgpuRenderer::surface_size) else {
            return (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        };
        let viewport =
            CanvasViewport::from_policy(surface, self.result_skin_canvas_render_policy());
        viewport.surface_to_canvas_point_clamped(x, y)
    }

    fn result_skin_canvas_point(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let Some(surface) = self.gpu.as_ref().map(WgpuRenderer::surface_size) else {
            return Some((x, y));
        };
        let viewport =
            CanvasViewport::from_policy(surface, self.result_skin_canvas_render_policy());
        viewport.surface_to_canvas_point(x, y)
    }

    fn canvas_policy_for_scene(&self, scene: &AppSceneSnapshot) -> CanvasRenderPolicy {
        match scene {
            AppSceneSnapshot::Select(_) => self.select_skin_canvas_render_policy(),
            AppSceneSnapshot::Decide(_) => self.decide_skin_canvas_render_policy(),
            AppSceneSnapshot::Play(_) => self.play_skin_canvas_render_policy(),
            AppSceneSnapshot::Result(_) => self.result_skin_canvas_render_policy(),
        }
    }

    /// Lua uses unclipped skin pixels, measured from the bottom left of the viewport.
    pub fn skin_pointer_position(
        &self,
        scene: &AppSceneSnapshot,
        surface: SurfaceSize,
        point: [f64; 2],
    ) -> [f64; 2] {
        let policy = self.canvas_policy_for_scene(scene);
        CanvasViewport::from_policy(surface, policy).skin_pointer_position(
            surface,
            policy.canvas_size,
            point,
        )
    }

    fn select_skin_canvas_render_policy(&self) -> CanvasRenderPolicy {
        self.select_skin_context
            .document()
            .filter(|document| document.skin_type == 5)
            .map(CanvasRenderPolicy::skin_document)
            .unwrap_or_default()
    }

    fn decide_skin_canvas_render_policy(&self) -> CanvasRenderPolicy {
        self.decide_skin_context
            .document()
            .filter(|document| document.skin_type == 6)
            .map(CanvasRenderPolicy::skin_document)
            .unwrap_or_default()
    }

    fn play_skin_canvas_render_policy(&self) -> CanvasRenderPolicy {
        self.play_skin_context.document().map(CanvasRenderPolicy::skin_document).unwrap_or_default()
    }

    fn result_skin_canvas_render_policy(&self) -> CanvasRenderPolicy {
        self.result_skin_context
            .document()
            .filter(|document| matches!(document.skin_type, 7 | 15))
            .map(CanvasRenderPolicy::skin_document)
            .unwrap_or_default()
    }
}
use super::*;

/// The scene whose skin receives a Lua `act` or provides Lua effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinRuntimeScene {
    Play,
    Select,
    Decide,
    Result,
}
