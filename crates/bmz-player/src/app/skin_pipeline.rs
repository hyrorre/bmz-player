use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::skin_loader::{
    SharedSkinDocumentCache, SharedSkinFontCache, SharedSkinGpuTextureCache,
    SharedSkinSourceAssetCache, SkinDocumentCache, SkinFontCache, SkinFontCacheKey,
    SkinGpuTextureCache, SkinKind, SkinSourceAssetCache,
};

use super::{PendingSkinResult, PendingUploadResult, SkinDecodeRequest};

/// One running decode and one replaceable waiting request per scene. Generations
/// are shared with the workers so stale work stops before asset decode/upload.
#[derive(Default)]
pub(super) struct SkinDecodeControl {
    state: Mutex<SkinDecodeControlState>,
}

#[derive(Default)]
struct SkinDecodeControlState {
    generations: SkinReloadGenerations,
    running: std::collections::HashSet<SkinKind>,
    waiting: HashMap<SkinKind, (SkinDecodeRequest, std::time::Instant)>,
    stopped: bool,
}

impl SkinDecodeControl {
    pub(super) fn generation(&self, kind: SkinKind) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).generations.current(kind)
    }
    fn bump(&self, kind: SkinKind) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).generations.bump(kind)
    }
    pub(super) fn current(&self, kind: SkinKind, generation: u64) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        !state.stopped && state.generations.current(kind) == generation
    }
    /// True assigns ownership of the scene's drain loop to the caller.
    pub(super) fn enqueue(&self, request: SkinDecodeRequest) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopped {
            return false;
        }
        let kind = request.kind;
        state.waiting.insert(kind, (request, std::time::Instant::now()));
        state.running.insert(kind)
    }
    pub(super) fn next(&self, kind: SkinKind) -> Option<(SkinDecodeRequest, std::time::Instant)> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(request) = state.waiting.remove(&kind) {
            return Some(request);
        }
        state.running.remove(&kind);
        None
    }
    fn stop(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stopped = true;
        state.waiting.clear();
    }
}

pub(super) const MAX_PENDING_SKIN_UPLOADS: usize = 1;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct SkinReloadGenerations {
    select: u64,
    decide: u64,
    play: u64,
    result: u64,
}

impl SkinReloadGenerations {
    pub(super) fn current(self, kind: SkinKind) -> u64 {
        match kind {
            SkinKind::Select => self.select,
            SkinKind::Decide => self.decide,
            SkinKind::Play => self.play,
            SkinKind::Result => self.result,
        }
    }

    pub(super) fn bump(&mut self, kind: SkinKind) -> u64 {
        let generation = match kind {
            SkinKind::Select => &mut self.select,
            SkinKind::Decide => &mut self.decide,
            SkinKind::Play => &mut self.play,
            SkinKind::Result => &mut self.result,
        };
        *generation = generation.wrapping_add(1);
        *generation
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct PendingSkinKinds {
    select: bool,
    decide: bool,
    play: bool,
    result: bool,
}

#[derive(Default)]
pub(super) struct Lr2SceneAssets {
    pub(super) play: Arc<bmz_skin::Lr2ContinueAssets>,
    /// The installed Play skin and whether it is an LR2 skin.
    pub(super) play_skin: Option<(PathBuf, bool)>,
    pub(super) result: Arc<bmz_skin::Lr2ContinueAssets>,
    pub(super) inherited: Arc<bmz_skin::Lr2ContinueAssets>,
    /// `inherited` came from the Play scene (not from a stage Result).
    pub(super) inherited_from_play: bool,
    /// Same-theme LR2 Play skin standing in for the attempt's Play skin.
    pub(super) continue_fallback: Option<Lr2ContinueFallback>,
    pub(super) previous_scene: Option<SkinKind>,
}

/// A Result's CONTINUE assets resolved from an LR2 Play skin of the Result's theme
/// when the attempt was played with a Lua / JSON skin or another theme (BMZ extension).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Lr2ContinueFallback {
    pub(super) play_skin: PathBuf,
    /// Load-time options of that Play skin, such as the pre-play best clear (100..105).
    pub(super) runtime_state: bmz_skin::LuaLoadRuntimeState,
}

/// The fallback skin's assets win; its empty CONTINUE slots keep the inherited ones.
pub(super) fn merge_lr2_continue_assets(
    fallback: bmz_skin::Lr2ContinueAssets,
    inherited: &bmz_skin::Lr2ContinueAssets,
) -> bmz_skin::Lr2ContinueAssets {
    let mut merged = inherited.clone();
    merged.sources.extend(
        fallback.sources.into_iter().filter(|(_, source)| source.path != "bmz://lr2/empty"),
    );
    merged.fonts.extend(fallback.fonts);
    if !fallback.system_fonts.is_empty() {
        merged.system_fonts = fallback.system_fonts;
    }
    merged
}

/// Fills the CONTINUE slots that are still empty from a same-theme provider skin,
/// as LR2's shared slots would still hold them (BMZ extension). Assets already
/// inherited win, and the provider's own empty or missing images are skipped.
pub(super) fn fill_empty_lr2_continue_assets(
    provider: bmz_skin::Lr2ContinueAssets,
    current: &bmz_skin::Lr2ContinueAssets,
) -> bmz_skin::Lr2ContinueAssets {
    let mut filled = current.clone();
    for (id, source) in provider.sources {
        let usable = if source.path.starts_with("bmz://") {
            source.path != "bmz://lr2/empty"
        } else {
            std::path::Path::new(&source.path).is_file()
        };
        let empty =
            filled.sources.get(&id).is_none_or(|existing| existing.path == "bmz://lr2/empty");
        if usable && empty {
            filled.sources.insert(id, source);
        }
    }
    for (id, font) in provider.fonts {
        filled.fonts.entry(id).or_insert(font);
    }
    if filled.system_fonts.is_empty() {
        filled.system_fonts = provider.system_fonts;
    }
    filled
}

/// skin decode (CPU) と upload (GPU) workerをつなぐchannel、共有cache、世代状態。
///
/// Rendererへのinstallとscene固有のskin選択は `WinitApp` に残し、この型は
/// pipelineのライフサイクルとstale結果判定に必要な状態だけを所有する。
pub(super) struct SkinPipelineRuntime {
    pub(super) external_access: BTreeMap<String, crate::config::profile_config::SkinAccessGrant>,
    pub(super) screen_size: [u32; 2],
    /// Initial Result request retained until first present or direct Result entry.
    pub(super) initial_result_decode: Option<SkinDecodeRequest>,
    screen_requests: Mutex<HashMap<SkinKind, SkinDecodeRequest>>,
    screen_dependencies: Mutex<HashMap<SkinKind, (u64, bmz_skin::SkinLoadDependencies)>>,
    load_errors: Mutex<HashMap<std::path::PathBuf, String>>,
    pub(super) decode_tx: mpsc::Sender<PendingSkinResult>,
    pub(super) decode_rx: Option<Receiver<PendingSkinResult>>,
    pub(super) upload_tx: mpsc::SyncSender<PendingUploadResult>,
    pub(super) upload_rx: Receiver<PendingUploadResult>,
    pub(super) upload_worker: Option<JoinHandle<()>>,
    decode_workers: Mutex<Vec<JoinHandle<()>>>,
    pub(super) source_asset_cache: SharedSkinSourceAssetCache,
    pub(super) document_cache: SharedSkinDocumentCache,
    pub(super) result_refresh_generation: Option<u64>,
    pub(super) result_load_dependencies: Option<bmz_skin::SkinLoadDependencies>,
    pub(super) result_source_selections: BTreeMap<String, String>,
    pub(super) lr2_assets: Lr2SceneAssets,
    pub(super) result_random_file_selections: BTreeMap<String, Vec<String>>,
    pub(super) font_cache: SharedSkinFontCache,
    pub(super) installed_font_cache: HashMap<String, SkinFontCacheKey>,
    pub(super) gpu_texture_cache: SharedSkinGpuTextureCache,
    pending: PendingSkinKinds,
    pub(super) decode_control: Arc<SkinDecodeControl>,
    /// Files Lua skins write (rotation logs, play history); beatoraja keeps
    /// them in the skin folder, BMZ in memory until the app exits.
    pub(super) lua_file_store: bmz_skin::LuaSkinFileStore,
}

impl SkinPipelineRuntime {
    pub(super) fn update_access(
        &mut self,
        access: &BTreeMap<String, crate::config::profile_config::SkinAccessGrant>,
    ) -> bool {
        if self.external_access == *access {
            return false;
        }
        self.external_access.clone_from(access);
        for kind in [SkinKind::Select, SkinKind::Decide, SkinKind::Play, SkinKind::Result] {
            self.bump_generation(kind);
            self.set_pending(kind, false);
        }
        // Detach caches: in-flight workers retain only the old cache instances
        // and their obsolete generations can no longer be installed.
        self.document_cache = Arc::new(Mutex::new(SkinDocumentCache::default()));
        self.source_asset_cache = Arc::new(Mutex::new(SkinSourceAssetCache::default()));
        self.font_cache = Arc::new(Mutex::new(SkinFontCache::default()));
        self.gpu_texture_cache = Arc::new(Mutex::new(SkinGpuTextureCache::default()));
        self.installed_font_cache.clear();
        self.lua_file_store = Default::default();
        self.lr2_assets = Default::default();
        self.result_source_selections.clear();
        self.result_random_file_selections.clear();
        self.result_load_dependencies = None;
        self.result_refresh_generation = None;
        self.screen_requests.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
        self.screen_dependencies.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
        self.load_errors.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
        true
    }
    /// The renderer was recreated, so every uploaded skin texture is gone.
    /// Loads in flight become stale and the next loads upload every image
    /// again. CPU caches, fonts and Lua session files are kept. The cache is
    /// cleared in place: the upload worker holds the same instance, and chart
    /// thumbnail IDs stay reserved by their owners.
    pub(super) fn forget_gpu_textures(&mut self) {
        for kind in [SkinKind::Select, SkinKind::Decide, SkinKind::Play, SkinKind::Result] {
            self.bump_generation(kind);
            self.set_pending(kind, false);
        }
        self.gpu_texture_cache.lock().unwrap_or_else(|error| error.into_inner()).clear();
        self.initial_result_decode = None;
        self.result_refresh_generation = None;
    }

    /// Freeze CONTINUE slots on entry so Result refreshes cannot inherit from
    /// their own replacement document. Course Result can follow a stage Result.
    pub(super) fn begin_lr2_result_entry(&mut self, course: bool, finished: bool) {
        let from_result = course && self.lr2_assets.previous_scene == Some(SkinKind::Result);
        self.lr2_assets.inherited = if !finished {
            Default::default()
        } else if from_result {
            self.lr2_assets.result.clone()
        } else {
            self.lr2_assets.play.clone()
        };
        self.lr2_assets.inherited_from_play = finished && !from_result;
        self.lr2_assets.continue_fallback = None;
    }

    pub(super) fn new() -> Self {
        let (decode_tx, decode_rx) = mpsc::channel();
        let (upload_tx, upload_rx) = mpsc::sync_channel(MAX_PENDING_SKIN_UPLOADS);
        Self {
            external_access: BTreeMap::new(),
            screen_size: [0, 0],
            initial_result_decode: None,
            screen_requests: Mutex::new(HashMap::new()),
            screen_dependencies: Mutex::new(HashMap::new()),
            load_errors: Mutex::new(HashMap::new()),
            decode_tx,
            decode_rx: Some(decode_rx),
            upload_tx,
            upload_rx,
            upload_worker: None,
            decode_workers: Mutex::new(Vec::new()),
            source_asset_cache: Arc::new(Mutex::new(SkinSourceAssetCache::default())),
            document_cache: Arc::new(Mutex::new(SkinDocumentCache::default())),
            result_refresh_generation: None,
            result_load_dependencies: None,
            result_source_selections: BTreeMap::new(),
            lr2_assets: Default::default(),
            result_random_file_selections: BTreeMap::new(),
            font_cache: Arc::new(Mutex::new(SkinFontCache::default())),
            installed_font_cache: HashMap::new(),
            gpu_texture_cache: Arc::new(Mutex::new(SkinGpuTextureCache::default())),
            pending: PendingSkinKinds::default(),
            decode_control: Arc::default(),
            lua_file_store: bmz_skin::LuaSkinFileStore::default(),
        }
    }

    pub(super) fn start_initial_result_decode(&mut self) {
        // A direct Result or profile change can supersede the startup request.
        if let Some(request) = self.initial_result_decode.take()
            && self.decode_control.current(request.kind, request.generation)
        {
            super::spawn_skin_decode(self, request.reuse_installed_fonts(self));
        }
    }

    pub(super) fn track_decode_worker(&self, worker: JoinHandle<()>) {
        let mut workers = self.decode_workers.lock().unwrap_or_else(|error| error.into_inner());
        let mut index = 0;
        while index < workers.len() {
            if workers[index].is_finished() {
                if workers.swap_remove(index).join().is_err() {
                    tracing::warn!("skin decode worker panicked");
                }
            } else {
                index += 1;
            }
        }
        workers.push(worker);
    }

    pub(super) fn record_screen_request(&self, request: SkinDecodeRequest) {
        if let Ok(mut requests) = self.screen_requests.lock() {
            requests.insert(request.kind, request);
        }
    }

    pub(super) fn screen_request(&self, kind: SkinKind) -> Option<SkinDecodeRequest> {
        self.screen_requests
            .lock()
            .ok()?
            .get(&kind)
            .cloned()
            .filter(|request| request.generation == self.generation(kind))
    }

    pub(super) fn record_screen_dependencies(
        &self,
        kind: SkinKind,
        dependencies: bmz_skin::SkinLoadDependencies,
    ) {
        if let Ok(mut installed) = self.screen_dependencies.lock() {
            installed.insert(kind, (self.generation(kind), dependencies));
        }
    }

    pub(super) fn screen_dependencies(
        &self,
        kind: SkinKind,
    ) -> Option<bmz_skin::SkinLoadDependencies> {
        self.screen_dependencies
            .lock()
            .ok()?
            .get(&kind)
            .cloned()
            .filter(|(generation, _)| *generation == self.generation(kind))
            .map(|(_, dependencies)| dependencies)
    }

    pub(super) fn screen_load_needs_refresh(&self, kind: SkinKind) -> bool {
        let Some(request) = self.screen_request(kind) else { return false };
        self.screen_dependencies(kind)
            .is_some_and(|dependencies| dependencies.screen_size_changed(self.screen_size))
            || (request.runtime_state.screen_size == [0, 0]
                && self.screen_size != [0, 0]
                && self.load_error(&request.path).is_some())
    }

    pub(super) fn uploaded_screen_size_is_stale(&self, pending: &PendingUploadResult) -> bool {
        if pending.generation != self.generation(pending.kind) {
            return false;
        }
        match &pending.uploaded {
            Ok(uploaded) => uploaded.load_dependencies.screen_size_changed(self.screen_size),
            Err(_) => {
                self.screen_size != [0, 0]
                    && self
                        .screen_request(pending.kind)
                        .is_some_and(|request| request.runtime_state.screen_size == [0, 0])
            }
        }
    }

    /// GPU/cache を持つ worker が native driver の終了処理まで生き残らないようにする。
    pub(super) fn shutdown_workers(&mut self) {
        self.decode_control.stop();
        // A Play decode can still be waiting for its chart worker. Release it
        // before joining, including when the app exits during chart import.
        for request in
            self.screen_requests.lock().unwrap_or_else(|error| error.into_inner()).values()
        {
            request.cancel_play_chart_wait();
        }
        // worker を join する前に、main が受信しなくなった bounded upload queue を
        // 切断して send 待ちの uploader を解放する。
        drop(std::mem::replace(&mut self.upload_rx, mpsc::sync_channel(1).1));
        drop(std::mem::replace(&mut self.decode_tx, mpsc::channel().0));
        let workers = self.decode_workers.get_mut().unwrap_or_else(|error| error.into_inner());
        for worker in workers.drain(..) {
            if worker.join().is_err() {
                tracing::warn!("skin decode worker panicked during shutdown");
            }
        }
        if let Some(worker) = self.upload_worker.take()
            && worker.join().is_err()
        {
            tracing::warn!("skin upload worker panicked during shutdown");
        }
        // upload 未開始の場合も、decode 結果が持つ GPU cache 参照を解放する。
        self.decode_rx = None;
    }

    pub(super) fn is_pending(&self, kind: SkinKind) -> bool {
        match kind {
            SkinKind::Select => self.pending.select,
            SkinKind::Decide => self.pending.decide,
            SkinKind::Play => self.pending.play,
            SkinKind::Result => self.pending.result,
        }
    }

    pub(super) fn record_load_result(&self, path: &std::path::Path, error: Option<String>) {
        if let Ok(mut errors) = self.load_errors.lock() {
            if let Some(error) = error {
                errors.insert(path.to_path_buf(), error);
            } else {
                errors.remove(path);
            }
        }
    }

    pub(super) fn load_error(&self, path: &std::path::Path) -> Option<String> {
        self.load_errors.lock().ok()?.get(path).cloned()
    }

    pub(super) fn set_pending(&mut self, kind: SkinKind, pending: bool) {
        match kind {
            SkinKind::Select => self.pending.select = pending,
            SkinKind::Decide => self.pending.decide = pending,
            SkinKind::Play => self.pending.play = pending,
            SkinKind::Result => self.pending.result = pending,
        }
    }

    pub(super) fn has_pending(&self) -> bool {
        self.pending.select || self.pending.decide || self.pending.play || self.pending.result
    }

    pub(super) fn generation(&self, kind: SkinKind) -> u64 {
        self.decode_control.generation(kind)
    }

    pub(super) fn has_current_install(&self, kind: SkinKind) -> bool {
        self.screen_dependencies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&kind)
            .is_some_and(|(generation, _)| *generation == self.generation(kind))
    }

    pub(super) fn bump_generation(&mut self, kind: SkinKind) -> u64 {
        self.decode_control.bump(kind)
    }

    pub(super) fn begin_result_load(&mut self, refresh: bool) -> u64 {
        self.set_pending(SkinKind::Result, false);
        let generation = self.bump_generation(SkinKind::Result);
        self.result_refresh_generation = refresh.then_some(generation);
        generation
    }

    pub(super) fn install_result_load_dependencies(
        &mut self,
        dependencies: bmz_skin::SkinLoadDependencies,
        refresh: bool,
    ) {
        if !refresh {
            self.result_random_file_selections.clear();
        }
        // Keep choices even if an IR-dependent branch temporarily omits a get_path call.
        // Newly introduced patterns/calls become pinned once that refresh is installed.
        for (pattern, paths) in &dependencies.random_file_paths {
            let pinned = self.result_random_file_selections.entry(pattern.clone()).or_default();
            pinned.extend(paths.iter().skip(pinned.len()).cloned());
        }
        self.result_load_dependencies = Some(dependencies);
    }

    /// Installed dependencies and the last requested/observed values are separate:
    /// a pending decode has not replaced `result_load_dependencies` yet.
    pub(super) fn result_load_numbers_need_refresh(
        &mut self,
        previous: &mut bmz_skin::LuaLoadRuntimeState,
        current: bmz_skin::LuaLoadRuntimeState,
    ) -> bool {
        let pending = self.is_pending(SkinKind::Result);
        let pending_refresh =
            pending && self.result_refresh_generation == Some(self.generation(SkinKind::Result));
        // A full load may change the path/options/files. Its dependencies are
        // not installed yet, so keep it and recheck IR after it completes.
        if pending && !pending_refresh {
            return false;
        }
        // Compare only the inputs polled below. The request also carries skin
        // settings absent from per-frame snapshots. A mismatch there must not
        // let live mixer writes supersede the same in-flight IR refresh.
        if previous.number_values == current.number_values
            && previous.text_values == current.text_values
            && previous.option_values == current.option_values
            && previous.event_index_values == current.event_index_values
            && previous.screen_size == current.screen_size
        {
            return false;
        }
        let Some(dependencies) = self.result_load_dependencies.as_ref() else {
            return false;
        };
        if dependencies
            .text_values
            .iter()
            .any(|(id, value)| current.text_values.get(id).map_or("", String::as_str) != value)
            || dependencies.option_values.iter().any(|(id, value)| {
                current.option_values.get(id).is_some_and(|current| current != value)
            })
            || dependencies.event_index_values.iter().any(|(id, value)| {
                current.event_index_values.get(id).copied().unwrap_or_default() != *value
            })
            || dependencies.numbers_changed(&current.number_values)
            || dependencies.screen_size_changed(current.screen_size)
        {
            return true;
        }
        if pending_refresh {
            // A -> B -> A: the installed A is already correct. Invalidate B
            // before recording A as observed, or B can overwrite A later and
            // the previous == current fast path will hide that stale install.
            self.bump_generation(SkinKind::Result);
            self.set_pending(SkinKind::Result, false);
            self.result_refresh_generation = None;
        }
        previous.number_values = current.number_values;
        previous.text_values = current.text_values;
        previous.option_values = current.option_values;
        previous.event_index_values = current.event_index_values;
        previous.screen_size = current.screen_size;
        false
    }

    /// Stale uploads must not clear the pending flag of a newer request.
    pub(super) fn finish_upload(&mut self, kind: SkinKind, generation: u64) -> bool {
        if generation != self.generation(kind) {
            return false;
        }
        self.set_pending(kind, false);
        true
    }
}

impl Drop for SkinPipelineRuntime {
    fn drop(&mut self) {
        self.shutdown_workers();
    }
}

#[cfg(test)]
mod result_refresh_tests;
#[cfg(test)]
mod screen_size_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn lr2_result_continue_slots_follow_scene_entry_and_stay_frozen_on_refresh() {
        let mut runtime = SkinPipelineRuntime::new();
        let assets = |name: &str| -> Arc<bmz_skin::Lr2ContinueAssets> {
            bmz_skin::Lr2ContinueAssets {
                sources: BTreeMap::from([(
                    "0".into(),
                    bmz_render::skin::SkinSourceDef {
                        id: "0".into(),
                        path: name.into(),
                        lr2_color_key: Some([0, 255, 0]),
                        ..Default::default()
                    },
                )]),
                ..Default::default()
            }
            .into()
        };
        runtime.lr2_assets.play = assets("play-selected.png");
        runtime.lr2_assets.result = assets("result-selected.png");
        runtime.lr2_assets.previous_scene = Some(SkinKind::Play);
        runtime.begin_lr2_result_entry(false, true);
        assert_eq!(runtime.lr2_assets.inherited, assets("play-selected.png"));
        assert!(runtime.lr2_assets.inherited_from_play);
        runtime.lr2_assets.result = assets("refreshed-result.png");
        runtime.lr2_assets.previous_scene = Some(SkinKind::Result);
        assert_eq!(runtime.lr2_assets.inherited, assets("play-selected.png"));
        runtime.begin_lr2_result_entry(true, true);
        assert_eq!(runtime.lr2_assets.inherited, assets("refreshed-result.png"));
        // A Course Result after a stage Result keeps that Result's (fallback) assets.
        assert!(!runtime.lr2_assets.inherited_from_play);
        runtime.lr2_assets.previous_scene = Some(SkinKind::Play);
        runtime.begin_lr2_result_entry(true, true);
        assert_eq!(runtime.lr2_assets.inherited, assets("play-selected.png"));
        assert!(runtime.lr2_assets.inherited_from_play);
        runtime.begin_lr2_result_entry(false, false);
        assert_eq!(runtime.lr2_assets.inherited, Default::default());
        assert!(!runtime.lr2_assets.inherited_from_play);
    }

    fn failed_upload() -> PendingUploadResult {
        let now = Instant::now();
        PendingUploadResult {
            generation: 0,
            path: "test.json".into(),
            kind: SkinKind::Select,
            queued_at: now,
            decode_started_at: now,
            decode_finished_at: now,
            upload_started_at: now,
            upload_finished_at: now,
            uploaded: Err(anyhow::anyhow!("test upload")),
        }
    }

    #[test]
    fn shutdown_unblocks_full_upload_queue_and_joins_decode_workers() {
        let mut runtime = SkinPipelineRuntime::new();
        let tx = runtime.upload_tx.clone();
        let (filled_tx, filled_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        runtime.upload_worker = Some(thread::spawn(move || {
            assert!(tx.send(failed_upload()).is_ok());
            filled_tx.send(()).unwrap();
            assert!(tx.send(failed_upload()).is_err());
            release_tx.send(()).unwrap();
        }));
        let decode_tx = runtime.decode_tx.clone();
        let finished = Arc::new(AtomicBool::new(false));
        let worker_finished = Arc::clone(&finished);
        runtime.track_decode_worker(thread::spawn(move || {
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            drop(decode_tx);
            worker_finished.store(true, Ordering::SeqCst);
        }));
        filled_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        runtime.shutdown_workers();

        assert!(finished.load(Ordering::SeqCst));
        assert!(runtime.upload_worker.is_none());
        assert!(runtime.decode_workers.lock().unwrap().is_empty());
        runtime.shutdown_workers();
    }

    #[test]
    fn drop_disconnects_and_joins_idle_upload_worker() {
        let mut runtime = SkinPipelineRuntime::new();
        let rx = runtime.decode_rx.take().unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let worker_finished = Arc::clone(&finished);
        runtime.upload_worker = Some(thread::spawn(move || {
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(5)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
            worker_finished.store(true, Ordering::SeqCst);
        }));

        drop(runtime);

        assert!(finished.load(Ordering::SeqCst));
    }

    #[test]
    fn skin_failure_is_retained_until_that_path_loads_successfully() {
        let runtime = SkinPipelineRuntime::new();
        let path = std::path::Path::new("custom/play7.json");
        runtime.record_load_result(path, Some("decode failed".into()));
        runtime.record_load_result(std::path::Path::new("default/play7.json"), None);
        assert_eq!(runtime.load_error(path).as_deref(), Some("decode failed"));
        runtime.record_load_result(path, None);
        assert_eq!(runtime.load_error(path), None);
    }

    #[test]
    fn pending_kinds_and_generations_are_isolated() {
        let mut runtime = SkinPipelineRuntime::new();

        runtime.set_pending(SkinKind::Select, true);
        runtime.set_pending(SkinKind::Play, true);
        assert!(runtime.is_pending(SkinKind::Select));
        assert!(!runtime.is_pending(SkinKind::Decide));
        assert!(runtime.is_pending(SkinKind::Play));
        assert!(runtime.has_pending());

        assert_eq!(runtime.bump_generation(SkinKind::Play), 1);
        assert_eq!(runtime.bump_generation(SkinKind::Play), 2);
        assert_eq!(runtime.generation(SkinKind::Play), 2);
        assert_eq!(runtime.generation(SkinKind::Result), 0);

        runtime.set_pending(SkinKind::Select, false);
        runtime.set_pending(SkinKind::Play, false);
        assert!(!runtime.has_pending());
    }
    #[test]
    fn decode_requests_coalesce_per_scene_and_stale_work_is_cancelled() {
        let control = SkinDecodeControl::default();
        let request = |kind, generation| {
            SkinDecodeRequest::new(
                generation,
                "test.json".into(),
                kind,
                Default::default(),
                Default::default(),
                Default::default(),
            )
        };
        let first = control.bump(SkinKind::Play);
        assert!(control.enqueue(request(SkinKind::Play, first)));
        assert_eq!(control.next(SkinKind::Play).unwrap().0.generation, first);
        for _ in 0..200 {
            let generation = control.bump(SkinKind::Play);
            assert!(!control.enqueue(request(SkinKind::Play, generation)), "no extra worker");
        }
        assert!(!control.current(SkinKind::Play, first));
        let latest = control.generation(SkinKind::Play);
        let other = control.bump(SkinKind::Result);
        assert!(control.enqueue(request(SkinKind::Result, other)));
        assert_eq!(control.next(SkinKind::Play).unwrap().0.generation, latest);
        assert!(control.current(SkinKind::Play, latest));
        assert!(control.next(SkinKind::Play).is_none());
        assert!(control.enqueue(request(SkinKind::Play, latest)), "idle worker may restart");
        control.stop();
        assert!(!control.current(SkinKind::Play, latest));
        assert!(control.next(SkinKind::Play).is_none());
        assert!(!control.enqueue(request(SkinKind::Play, latest)));
    }

    #[test]
    fn superseding_a_decode_releases_its_chart_wait_without_poisoning_shared_facts() {
        use super::super::{PlaySkinChartState, spawn_skin_decode};
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("skin.json");
        std::fs::write(&path, r#"{"type":0,"name":"latest"}"#).unwrap();
        let mut runtime = SkinPipelineRuntime::new();
        let facts = PlaySkinChartState::default();
        let generation = runtime.bump_generation(SkinKind::Play);
        spawn_skin_decode(
            &runtime,
            SkinDecodeRequest::new(
                generation,
                path.clone(),
                SkinKind::Play,
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .with_play_chart_state(Some(facts.clone()))
            .with_library_roots(vec![root.path().to_path_buf()]),
        );
        let generation = runtime.bump_generation(SkinKind::Play);
        spawn_skin_decode(
            &runtime,
            SkinDecodeRequest::new(
                generation,
                path,
                SkinKind::Play,
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .with_library_roots(vec![root.path().to_path_buf()]),
        );
        let result = runtime
            .decode_rx
            .as_ref()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(result.generation, generation);
        assert_eq!(result.result.unwrap().document.name, "latest");
        // The old skin's cancellation must not finish the chart shared by a newer request.
        facts.finish(Err("chart still owned by its loader".into()));
        assert_eq!(facts.wait().unwrap_err(), "chart still owned by its loader");
        runtime.shutdown_workers();
    }
}
