use std::sync::atomic::{AtomicBool, Ordering};

use bmz_render::skin::{SKIN_TEXT_BMZ_CHART_MISS_TEXT, SKIN_TEXT_BMZ_CHART_TEXT, SkinLuaEffect};

/// Clicked `act`s waiting for the skin's next frame; more are dropped.
const LUA_PENDING_ACT_LIMIT: usize = 64;

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextureCacheStatus {
    Hit,
    Miss,
    Uncacheable,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FontCacheStatus {
    Hit,
    Miss,
    SkippedInstalled,
    Uncacheable,
    Disabled,
}

/// GPU アップロード済みの 1 ソース。upload worker が `DecodedSource` から生成する。
pub struct PreparedSource {
    /// Original image for re-entering a scene with a non-looping movie.
    pub poster: Option<RgbaImageAsset>,
    pub deferred: Option<Arc<bmz_render::assets::deferred::DeferredImage>>,
    pub texture_lease: Option<Arc<()>>,
    pub source_id: String,
    pub path: PathBuf,
    pub texture: SkinTextureId,
    pub prepared: Option<PreparedTexture>,
    pub size: SkinImageSize,
    pub is_video: bool,
    pub cache_key: Option<SkinSourceAssetCacheKey>,
}

/// decode + GPU アップロードまで終わった 1 スキンぶん。upload worker → main で渡す。
/// `PreparedTexture` (= wgpu::Texture/View) は `Send` なのでスレッド間で受け渡せる。
pub struct UploadedSkin {
    pub load_dependencies: SkinLoadDependencies,
    pub kind: SkinKind,
    pub document: SkinDocument,
    pub detail_menu_warning: Option<String>,
    pub lua_runtime: Option<LuaSkinRuntime>,
    pub fonts: Vec<DecodedFont>,
    pub prepared: Vec<PreparedSource>,
    pub audio_assets: Vec<DecodedSkinAudio>,
    pub decode_stats: SkinDecodeStats,
    pub upload_stats: SkinUploadStats,
}

use bmz_skin::LuaRuntimeInput as PendingLuaInput;

#[derive(Debug)]
pub(super) struct LuaSkinDrawRuntimeAdapter {
    // `take` before evaluation makes it impossible to hold this mutex while Lua
    // executes. Renderer evaluation is single-threaded; a concurrent/reentrant
    // attempt observes None and safely falls back to false.
    pub(super) runtime: Mutex<Option<LuaSkinRuntime>>,
    bound_state: Mutex<Option<RenderLuaStateKey>>,
    /// Set once a callback reads BMS chart text (20100 / 20103) via `main_state.text`.
    chart_text_read: AtomicBool,
    /// Clicked `act` callbacks and their arguments, run on the next frame.
    pending_acts: Mutex<Vec<PendingLuaInput>>,
    /// `draw` results and custom timers of the last drawn frame, for hit tests.
    last_draws: Mutex<HashMap<usize, bool>>,
    last_timer_values: Mutex<HashMap<usize, Option<i64>>>,
    last_custom_timers: Mutex<BTreeMap<i32, Option<i64>>>,
}

impl LuaSkinDrawRuntimeAdapter {
    pub(super) fn new(runtime: LuaSkinRuntime) -> Self {
        Self {
            runtime: Mutex::new(Some(runtime)),
            bound_state: Mutex::new(None),
            chart_text_read: AtomicBool::new(false),
            pending_acts: Mutex::new(Vec::new()),
            last_draws: Mutex::new(HashMap::new()),
            last_timer_values: Mutex::new(HashMap::new()),
            last_custom_timers: Mutex::new(BTreeMap::new()),
        }
    }

    fn state_is_bound(
        &self,
        state: &SkinDrawState,
        options: &[i32],
        text: &BTreeMap<i32, String>,
    ) -> bool {
        self.bound_state
            .lock()
            .is_ok_and(|key| *key == Some(RenderLuaStateKey::new(state, options, text)))
    }
}

/// Addresses are only compared, never dereferenced. The with_state borrow keeps
/// these objects alive and immutable until the guard removes the key. In
/// particular, a cloned/mutated Select row cannot reuse the outer provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RenderLuaStateKey {
    state: usize,
    options: usize,
    options_len: usize,
    text: usize,
    thread: std::thread::ThreadId,
}

impl RenderLuaStateKey {
    fn new(state: &SkinDrawState, options: &[i32], text: &BTreeMap<i32, String>) -> Self {
        Self {
            state: std::ptr::from_ref(state) as usize,
            options: options.as_ptr() as usize,
            options_len: options.len(),
            text: std::ptr::from_ref(text) as usize,
            thread: std::thread::current().id(),
        }
    }
}

struct RenderLuaStateGuard<'a> {
    slot: &'a Mutex<Option<RenderLuaStateKey>>,
    previous: Option<RenderLuaStateKey>,
}

impl Drop for RenderLuaStateGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.slot.lock() {
            *slot = self.previous;
        }
    }
}

pub(super) struct RenderLuaMainState<'a> {
    pub(super) state: &'a SkinDrawState,
    pub(super) enabled_options: &'a [i32],
    pub(super) text_values: &'a BTreeMap<i32, String>,
    pub(super) chart_text_read: &'a AtomicBool,
}

impl LuaMainState for RenderLuaMainState<'_> {
    fn chart_records(&self) -> Option<bmz_skin::SkinChartRecords> {
        self.state.play_screen.then_some(self.state.skin_attempt.chart_records)
    }

    fn mixer(&self) -> bmz_core::audio_mixer::MixerSettings {
        self.state.mixer
    }

    fn select_mixer_panel(&self) -> bool {
        self.state.select_screen
    }

    fn mixer_supported(&self) -> bool {
        self.state.mixer_supported
    }

    fn screen_size(&self) -> [u32; 2] {
        self.state.screen_size
    }

    fn result_panel(&self) -> Option<i32> {
        self.state.result_panel
    }

    fn option(&self, id: i32) -> bool {
        lua_main_state_option(id, self.enabled_options, self.state)
    }

    fn number(&self, id: i32) -> i64 {
        lua_main_state_number(id, self.state)
    }

    fn float(&self, id: i32) -> f64 {
        lua_main_state_float(id, self.state)
    }

    fn text(&self, id: i32) -> String {
        if matches!(id, SKIN_TEXT_BMZ_CHART_TEXT | SKIN_TEXT_BMZ_CHART_MISS_TEXT) {
            self.chart_text_read.store(true, Ordering::Relaxed);
        }
        self.text_values.get(&self.state.battle_text_ref(id)).cloned().unwrap_or_default()
    }

    fn difficulty_tables(&self) -> Vec<bmz_skin::LuaDifficultyTableEntry<'_>> {
        self.state
            .difficulty_tables
            .entries()
            .iter()
            .map(|entry| bmz_skin::LuaDifficultyTableEntry {
                symbol: &entry.symbol,
                level: &entry.level,
                name: &entry.name,
                source_url: &entry.source_url,
            })
            .collect()
    }

    fn timer(&self, id: i32) -> Option<i32> {
        lua_main_state_timer(id, self.state)
    }

    fn event_index(&self, id: i32) -> i32 {
        lua_main_state_event_index(id, self.state)
    }

    fn gauge_type(&self) -> i32 {
        self.state.gauge_type
    }

    fn gauge(&self) -> f64 {
        // beatoraja reads `BMSPlayer.getGauge()` only during play.
        if self.state.play_screen { f64::from(self.state.gauge) } else { 0.0 }
    }

    fn key_pressed(&self, keycode: i32) -> bool {
        bmz_skin::lua_keyboard_pressed(&self.state.keyboard_held, keycode)
    }

    fn skin_input(&self) -> Option<&bmz_skin::SkinLuaInput> {
        Some(&self.state.lua_input)
    }

    fn key_log(&self) -> Option<&bmz_skin::SkinKeyLogFrame> {
        self.state.key_log.as_ref()
    }

    fn key_press_totals(&self) -> Option<&Arc<bmz_skin::KeyPressTotals>> {
        self.state.key_press_totals.as_ref()
    }

    fn time_us(&self) -> i32 {
        self.state.elapsed_ms.saturating_mul(1_000)
    }

    fn time_us_i64(&self) -> i64 {
        i64::from(self.state.elapsed_ms) * 1_000
    }

    fn timer_start_us(&self, id: i32) -> Option<i64> {
        self.state.lua_custom_timer_us.get(&id).copied().unwrap_or_else(|| {
            self.timer(id).map(|elapsed| self.time_us_i64() - i64::from(elapsed) * 1_000)
        })
    }

    fn total_play_counts_in_session(&self) -> i64 {
        self.state.player_stats.session_play_count.min(i64::MAX as u64) as i64
    }

    fn total_play_notes_in_session(&self) -> i64 {
        self.state.player_stats.session_play_notes.min(i64::MAX as u64) as i64
    }

    fn score_date_sec_time(&self) -> i64 {
        self.state.score_date_sec
    }

    fn offset(&self, id: i32) -> bmz_skin::LuaSkinOffsetValue {
        let value = self.state.skin_offsets.get(id).unwrap_or_default();
        bmz_skin::LuaSkinOffsetValue {
            x: value.x,
            y: value.y,
            w: value.w,
            h: value.h,
            r: value.r,
            a: value.a,
        }
    }
}

impl SkinLuaDrawRuntime for LuaSkinDrawRuntimeAdapter {
    fn advance_custom_timers(
        &self,
        state: &SkinDrawState,
        enabled_options: &[i32],
        text_values: &BTreeMap<i32, String>,
    ) -> BTreeMap<i32, Option<i64>> {
        let Some(mut runtime) = self.runtime.lock().ok().and_then(|mut slot| slot.take()) else {
            return BTreeMap::new();
        };
        let provider = RenderLuaMainState {
            state,
            enabled_options,
            text_values,
            chart_text_read: &self.chart_text_read,
        };
        // beatoraja handles clicks before `Skin.updateCustomObjects`, which
        // updates the custom timers and then the custom events.
        let acts = self.pending_acts.lock().map(|mut acts| std::mem::take(&mut *acts));
        let result = runtime.advance_frame(&provider, &acts.unwrap_or_default());
        if let Ok(mut slot) = self.runtime.lock() {
            *slot = Some(runtime);
        }
        if let Ok(mut last) = self.last_custom_timers.lock() {
            last.clone_from(&result);
        }
        result
    }

    fn last_draw(&self, callback_id: usize) -> Option<bool> {
        self.last_draws.lock().ok()?.get(&callback_id).copied()
    }

    fn last_custom_timers(&self) -> BTreeMap<i32, Option<i64>> {
        self.last_custom_timers.lock().map(|timers| timers.clone()).unwrap_or_default()
    }

    fn last_timer(&self, callback_id: usize) -> Option<i64> {
        self.last_timer_values.lock().ok()?.get(&callback_id).copied().flatten()
    }

    fn queue_act(&self, callback_id: usize, arg1: i32, arg2: i32) -> bool {
        let Ok(mut pending) = self.pending_acts.lock() else { return false };
        if pending.len() >= LUA_PENDING_ACT_LIMIT {
            return false;
        }
        pending.push(PendingLuaInput::Act(callback_id, arg1, arg2));
        true
    }

    fn queue_float_writer(&self, callback_id: usize, value: f32) -> bool {
        if !value.is_finite() {
            return false;
        }
        let Ok(mut pending) = self.pending_acts.lock() else { return false };
        if pending.len() >= LUA_PENDING_ACT_LIMIT {
            return false;
        }
        pending.push(PendingLuaInput::FloatWriter(callback_id, value.clamp(0.0, 1.0)));
        true
    }

    fn take_effects(&self) -> Vec<SkinLuaEffect> {
        // Drain the VM's bounded queue after drawing so setters in value and
        // draw callbacks reach the app in the same frame as acts and events.
        self.runtime
            .lock()
            .ok()
            .and_then(|mut slot| slot.as_mut().map(LuaSkinRuntime::take_effects))
            .unwrap_or_default()
    }

    fn with_state(
        &self,
        state: &SkinDrawState,
        enabled_options: &[i32],
        text_values: &BTreeMap<i32, String>,
        run: &mut dyn FnMut(),
    ) {
        let scope = self
            .runtime
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(LuaSkinRuntime::state_scope));
        let Some(scope) = scope else {
            run();
            return;
        };
        let key = RenderLuaStateKey::new(state, enabled_options, text_values);
        let guard = self.bound_state.lock().ok().and_then(|mut slot| {
            // Do not interleave scope guards from different threads.
            if slot.is_some_and(|bound| bound.thread != key.thread) {
                return None;
            }
            Some(RenderLuaStateGuard { slot: &self.bound_state, previous: slot.replace(key) })
        });
        let Some(guard) = guard else {
            run();
            return;
        };
        let provider = RenderLuaMainState {
            state,
            enabled_options,
            text_values,
            chart_text_read: &self.chart_text_read,
        };
        let mut called = false;
        let _ = scope.with_state(&provider, || {
            called = true;
            run();
        });
        drop(guard);
        // If scope setup fails, preserve the ordinary per-callback fallback.
        if !called {
            run();
        }
    }

    fn chart_text_read(&self) -> bool {
        self.chart_text_read.load(Ordering::Relaxed)
    }

    fn begin_frame(&self) {
        if let Ok(mut slot) = self.runtime.lock()
            && let Some(runtime) = slot.as_mut()
        {
            runtime.begin_frame();
        }
        if let Ok(mut draws) = self.last_draws.lock() {
            draws.clear();
        }
        if let Ok(mut values) = self.last_timer_values.lock() {
            values.clear();
        }
    }

    fn evaluate_draw(
        &self,
        callback_id: usize,
        state: &SkinDrawState,
        enabled_options: &[i32],
        text_values: &BTreeMap<i32, String>,
    ) -> bool {
        let Some(mut runtime) = self.runtime.lock().ok().and_then(|mut slot| slot.take()) else {
            return false;
        };
        let provider = RenderLuaMainState {
            state,
            enabled_options,
            text_values,
            chart_text_read: &self.chart_text_read,
        };
        let result = if self.state_is_bound(state, enabled_options, text_values) {
            runtime.evaluate_draw_in_scope(callback_id)
        } else {
            runtime.evaluate_draw(callback_id, &provider)
        };
        if let Ok(mut slot) = self.runtime.lock() {
            *slot = Some(runtime);
        }
        if let Ok(mut draws) = self.last_draws.lock() {
            draws.insert(callback_id, result);
        }
        result
    }

    fn evaluate_timer(
        &self,
        callback_id: usize,
        state: &SkinDrawState,
        enabled_options: &[i32],
        text_values: &BTreeMap<i32, String>,
    ) -> Option<i64> {
        let mut runtime = self.runtime.lock().ok().and_then(|mut slot| slot.take())?;
        let provider = RenderLuaMainState {
            state,
            enabled_options,
            text_values,
            chart_text_read: &self.chart_text_read,
        };
        let result = if self.state_is_bound(state, enabled_options, text_values) {
            runtime.evaluate_timer_in_scope(callback_id)
        } else {
            runtime.evaluate_timer(callback_id, &provider)
        };
        if let Ok(mut slot) = self.runtime.lock() {
            *slot = Some(runtime);
        }
        if let Ok(mut values) = self.last_timer_values.lock() {
            values.insert(callback_id, result);
        }
        result
    }

    fn evaluate_number(
        &self,
        callback_id: usize,
        state: &SkinDrawState,
        enabled_options: &[i32],
        text_values: &BTreeMap<i32, String>,
    ) -> Option<f64> {
        let mut runtime = self.runtime.lock().ok().and_then(|mut slot| slot.take())?;
        let provider = RenderLuaMainState {
            state,
            enabled_options,
            text_values,
            chart_text_read: &self.chart_text_read,
        };
        let result = if self.state_is_bound(state, enabled_options, text_values) {
            runtime.evaluate_number_in_scope(callback_id)
        } else {
            runtime.evaluate_number(callback_id, &provider)
        };
        if let Ok(mut slot) = self.runtime.lock() {
            *slot = Some(runtime);
        }
        result
    }

    fn evaluate_text(
        &self,
        callback_id: usize,
        state: &SkinDrawState,
        enabled_options: &[i32],
        text_values: &BTreeMap<i32, String>,
    ) -> Option<String> {
        let mut runtime = self.runtime.lock().ok().and_then(|mut slot| slot.take())?;
        let provider = RenderLuaMainState {
            state,
            enabled_options,
            text_values,
            chart_text_read: &self.chart_text_read,
        };
        let result = if self.state_is_bound(state, enabled_options, text_values) {
            runtime.evaluate_text_in_scope(callback_id)
        } else {
            runtime.evaluate_text(callback_id, &provider)
        };
        if let Ok(mut slot) = self.runtime.lock() {
            *slot = Some(runtime);
        }
        result
    }
}

#[derive(Debug, Clone, Default)]
pub struct SkinUploadStats {
    pub upload_us: u64,
    pub source_count: usize,
    pub texture_cache_hits: usize,
    pub texture_cache_misses: usize,
    pub texture_cache_uncacheable: usize,
    pub texture_cache_disabled: usize,
    pub video_texture_cache_hits: usize,
    pub video_texture_cache_misses: usize,
    pub video_texture_cache_uncacheable: usize,
    pub video_texture_cache_disabled: usize,
    pub uploaded_source_count: usize,
    pub uploaded_source_bytes: usize,
    pub uploaded_video_source_count: usize,
    pub uploaded_video_source_bytes: usize,
}

/// `DecodedSkin` の全ソースを GPU へアップロードして `UploadedSkin` を返す。
/// upload worker スレッドから呼ぶ (`uploader` は `Renderer::gpu_uploader` の clone)。
pub fn upload_decoded_skin(uploader: &GpuUploader, decoded: DecodedSkin) -> UploadedSkin {
    upload_decoded_skin_with_texture_cache(uploader, decoded, None)
}

pub fn upload_decoded_skin_with_texture_cache(
    uploader: &GpuUploader,
    decoded: DecodedSkin,
    texture_cache: Option<&SharedSkinGpuTextureCache>,
) -> UploadedSkin {
    let upload_start = Instant::now();
    let DecodedSkin {
        load_dependencies,
        kind,
        document,
        detail_menu_warning,
        lua_runtime,
        fonts,
        sources,
        audio_assets,
        stats: decode_stats,
    } = decoded;
    let mut upload_stats = SkinUploadStats::default();
    let prepared = sources
        .into_iter()
        .filter_map(|source| {
            upload_stats.source_count += 1;
            let DecodedSource {
                deferred,
                source_id,
                path,
                texture,
                asset,
                animation,
                size,
                cache_key,
                is_video,
                texture_lease,
            } = source;
            // Lay out animated sheets for this device; the frames are dropped right after.
            let (asset, size) = match animation {
                Some(animation) => {
                    let limit = uploader.max_texture_dimension_2d();
                    match bmz_render::assets::build_skin_sprite_sheet(&animation, limit) {
                        Ok(sheet) => {
                            let size = SkinImageSize {
                                width: sheet.width as f32,
                                height: sheet.height as f32,
                            };
                            (Some(sheet), size)
                        }
                        Err(error) => {
                            tracing::warn!(
                                %source_id,
                                path = %path.display(),
                                error = %format!("{error:#}"),
                                "skipping animated skin texture that does not fit the GPU"
                            );
                            return None;
                        }
                    }
                }
                None => (asset, size),
            };
            let Some(asset) = asset else {
                let (texture, texture_lease) = if deferred.is_some() {
                    texture_cache
                        .and_then(|cache| {
                            cache.lock().ok().map(|mut cache| {
                                let texture = cache.allocate_texture_id(kind);
                                let lease = cache.lease_texture(texture);
                                (texture, Some(lease))
                            })
                        })
                        .unwrap_or((texture, texture_lease))
                } else {
                    upload_stats.texture_cache_hits += 1;
                    (texture, texture_lease)
                };
                if is_video {
                    upload_stats.video_texture_cache_hits += 1;
                }
                return Some(PreparedSource {
                    poster: None,
                    deferred,
                    texture_lease,
                    source_id,
                    path,
                    texture,
                    prepared: None,
                    size,
                    is_video,
                    cache_key: None,
                });
            };
            if let Err(error) = asset.validate() {
                tracing::warn!(
                    source_id = %source_id,
                    path = %path.display(),
                    %error,
                    "skipping invalid beatoraja skin source"
                );
                return None;
            }
            match (texture_cache, cache_key.as_ref()) {
                (Some(texture_cache), Some(cache_key)) => {
                    if let Ok(mut cache) = texture_cache.lock()
                        && let Some(cached) = cache.get(cache_key)
                    {
                        upload_stats.texture_cache_hits += 1;
                        if is_video {
                            upload_stats.video_texture_cache_hits += 1;
                        }
                        return Some(PreparedSource {
                            poster: None,
                            deferred: None,
                            texture_lease: Some(cached.lease),
                            source_id,
                            path,
                            texture: cached.texture,
                            prepared: None,
                            size: cached.size,
                            is_video,
                            cache_key: None,
                        });
                    }
                    upload_stats.texture_cache_misses += 1;
                    if is_video {
                        upload_stats.video_texture_cache_misses += 1;
                    }
                }
                (Some(_), None) => {
                    upload_stats.texture_cache_uncacheable += 1;
                    if is_video {
                        upload_stats.video_texture_cache_uncacheable += 1;
                    }
                }
                (None, _) => {
                    upload_stats.texture_cache_disabled += 1;
                    if is_video {
                        upload_stats.video_texture_cache_disabled += 1;
                    }
                }
            }
            let (texture, texture_lease) = texture_cache
                .and_then(|cache| {
                    cache.lock().ok().map(|mut cache| {
                        let texture = cache.allocate_texture_id(kind);
                        let lease = cache.lease_texture(texture);
                        (texture, Some(lease))
                    })
                })
                .unwrap_or((texture, None));
            let prepared = match uploader.upload(asset.width, asset.height, &asset.pixels) {
                Ok(prepared) => prepared,
                Err(error) => {
                    tracing::warn!(%source_id, path = %path.display(), %error, "skipping unsupported skin texture");
                    return None;
                }
            };
            upload_stats.uploaded_source_count += 1;
            upload_stats.uploaded_source_bytes =
                upload_stats.uploaded_source_bytes.saturating_add(asset.pixels.len());
            if is_video {
                upload_stats.uploaded_video_source_count += 1;
                upload_stats.uploaded_video_source_bytes =
                    upload_stats.uploaded_video_source_bytes.saturating_add(asset.pixels.len());
            }
            Some(PreparedSource {
                poster: (is_video && document_video_options(&document, &source_id).play_once)
                    .then_some(asset),
                deferred: None,
                texture_lease,
                source_id,
                path,
                texture,
                prepared: Some(prepared),
                size,
                is_video,
                cache_key,
            })
        })
        .collect();
    upload_stats.upload_us = elapsed_us(upload_start);
    UploadedSkin {
        load_dependencies,
        kind,
        document,
        detail_menu_warning,
        lua_runtime,
        fonts,
        prepared,
        audio_assets,
        decode_stats,
        upload_stats,
    }
}

/// Phase A でデコードした成果物を Renderer に取り込み、scene context を更新する。
/// `default_manifest` は `load_default_skin_into_renderer` で取得した値を渡す。
/// 一括 install するので、PNG/フォント数が多いと 1 フレーム分のコストになる。
/// 起動直後や同期パスではこちらを使うが、ランタイム中はフレーム分散する方が望ましい。
pub fn install_decoded_skin(
    renderer: &mut Renderer,
    decoded: DecodedSkin,
    default_manifest: SkinManifest,
) -> Result<()> {
    let DecodedSkin {
        kind,
        document,
        detail_menu_warning: _,
        lua_runtime,
        fonts,
        sources,
        audio_assets: _,
        stats: _,
        load_dependencies: _,
    } = decoded;

    for font in fonts {
        install_decoded_font(renderer, font);
    }

    let document_textures: Vec<SkinDocumentTexture> =
        sources.into_iter().filter_map(|source| install_decoded_source(renderer, source)).collect();

    set_decoded_skin_context(
        renderer,
        kind,
        default_manifest,
        document,
        lua_runtime,
        document_textures,
        false,
    );
    Ok(())
}

/// 1 個のフォントを renderer に登録する。フレーム分散インストールから呼ばれる。
pub fn install_decoded_font(renderer: &mut Renderer, font: DecodedFont) -> bool {
    let DecodedFont { stored_id, path, data, cache_key: _, fallbacks } = font;
    renderer.set_font_fallbacks(stored_id.clone(), fallbacks);
    let Some(data) = data else {
        tracing::debug!(
            font_id = %stored_id,
            path = %path.display(),
            "skipping beatoraja skin font install because payload is already installed"
        );
        return false;
    };
    let result: Result<()> = match data {
        DecodedFontData::Vector(bytes) => renderer.install_font_bytes(stored_id.clone(), bytes),
        DecodedFontData::Bitmap(bitmap) => {
            renderer.install_bitmap_font(stored_id.clone(), bitmap);
            Ok(())
        }
    };
    let success = result.is_ok();
    match result {
        Ok(()) => tracing::info!(
            font_id = %stored_id,
            path = %path.display(),
            "loaded beatoraja skin font"
        ),
        Err(error) => tracing::warn!(
            font_id = %stored_id,
            path = %path.display(),
            %error,
            "failed to install beatoraja skin font"
        ),
    }
    success
}

/// 1 個の PNG ソースを renderer にアップロードし、対応する SkinDocumentTexture を返す。
/// アップロードに失敗した場合は None。
pub fn install_decoded_source(
    renderer: &mut Renderer,
    source: DecodedSource,
) -> Option<SkinDocumentTexture> {
    let DecodedSource {
        deferred,
        source_id,
        path,
        texture,
        asset,
        animation,
        size,
        cache_key: _,
        is_video: _,
        texture_lease: _texture_lease,
    } = source;
    if let Some(deferred) = deferred {
        renderer.upsert_deferred_image(TextureId(texture.0), deferred);
        return Some(SkinDocumentTexture { source_id, texture, source_size: size });
    }
    if let Some(animation) = animation {
        return match renderer.upsert_skin_sprite_sheet(TextureId(texture.0), animation) {
            Ok(source_size) => Some(SkinDocumentTexture { source_id, texture, source_size }),
            Err(error) => {
                tracing::warn!(
                    source_id = %source_id,
                    texture_id = texture.0,
                    path = %path.display(),
                    error = %format!("{error:#}"),
                    "skipping animated skin texture that does not fit the GPU"
                );
                None
            }
        };
    }
    let Some(asset) = asset else {
        tracing::debug!(
            source_id = %source_id,
            texture_id = texture.0,
            path = %path.display(),
            "reusing beatoraja skin source texture"
        );
        return Some(SkinDocumentTexture { source_id, texture, source_size: size });
    };
    let source_size = SkinImageSize { width: asset.width as f32, height: asset.height as f32 };
    if let Err(error) = renderer.upsert_image_asset(TextureId(texture.0), &asset) {
        tracing::warn!(
            source_id = %source_id,
            texture_id = texture.0,
            path = %path.display(),
            %error,
            "failed to upload beatoraja skin source"
        );
        return None;
    }
    tracing::info!(
        source_id = %source_id,
        texture_id = texture.0,
        path = %path.display(),
        "loaded beatoraja skin source"
    );
    Some(SkinDocumentTexture { source_id, texture, source_size })
}

/// 取り込み済みのフォント/PNG から SkinContext を組み立てて scene context にセットする。
///
/// プレイ中に `play7_files` などだけ変えた場合、`preserve_play_dynamic_timers` を true にすると
/// グルーヴ枠など `timer_observe_boolean` 由来のアニメ経過を維持できる。
pub fn set_decoded_skin_context(
    renderer: &mut Renderer,
    kind: SkinKind,
    default_manifest: SkinManifest,
    document: SkinDocument,
    lua_runtime: Option<LuaSkinRuntime>,
    document_textures: Vec<SkinDocumentTexture>,
    preserve_dynamic_timers: bool,
) {
    let mut context =
        SkinContext::from_manifest_and_document(default_manifest, document, document_textures);
    context.set_lua_draw_runtime(lua_runtime.map(|runtime| {
        Arc::new(LuaSkinDrawRuntimeAdapter::new(runtime)) as Arc<dyn SkinLuaDrawRuntime>
    }));
    match kind {
        SkinKind::Play => {
            renderer.set_play_skin_context(context, preserve_dynamic_timers);
        }
        SkinKind::Select => renderer.set_select_skin_context(context),
        SkinKind::Decide => renderer.set_decide_skin_context(context),
        SkinKind::Result if preserve_dynamic_timers => {
            renderer.refresh_result_skin_context(context);
        }
        SkinKind::Result => renderer.set_result_skin_context(context),
    }
}
