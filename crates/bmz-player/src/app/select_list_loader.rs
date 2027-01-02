use super::*;
use crate::screens::select_model::{SelectCollectionCache, VirtualFolderCatalog};
use bmz_gameplay::input::backend::monotonic_timestamp_ns;

pub(super) struct SelectListRequest {
    pub external_folders: Option<Arc<external_folders::Catalog>>,
    pub action: SelectListAction,
    pub app_config: crate::config::app_config::AppConfig,
    pub profile_config: crate::config::profile_config::ProfileConfig,
    pub library_path: PathBuf,
    pub profile_paths: crate::paths::ProfilePaths,
    pub folder_stack: Vec<String>,
    pub selected_index_stack: Vec<usize>,
    pub selected_index: usize,
    pub selected_key: Option<SelectItemKey>,
    pub history: Vec<String>,
    pub mode: SelectModeFilter,
    pub difficulty: SelectDifficultyFilter,
    pub sort: SelectSort,
}

pub(super) struct LoadedSelectList {
    pub folder_revision: u64,
    pub prepared: Option<PreparedSelectList>,
    pub virtual_folders: Result<VirtualFolderCatalog, String>,
    pub lr2_select_cache: super::select_same_folder::Lr2SelectCache,
}

type Completion = (SelectListAction, Result<LoadedSelectList>);

enum SelectListWorker {
    Query(u64, Receiver<Completion>),
    Retire(Receiver<()>),
}

// data_version は同じ接続で比較する。接続とロックを使うのはワーカーだけ。
struct OwnedKeyModes {
    path: PathBuf,
    library: LibraryDatabase,
    roots: Vec<String>,
    version: i64,
    modes: Vec<String>,
    rules: crate::config::profile_config::ScoreModes,
}

#[derive(Clone, Default)]
struct OwnedKeyCache(Arc<Mutex<Option<OwnedKeyModes>>>);

impl OwnedKeyCache {
    fn modes(
        &self,
        path: &Path,
        roots: Vec<String>,
        rules: crate::config::profile_config::ScoreModes,
    ) -> Result<Vec<String>> {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = slot.as_mut().filter(|entry| entry.path == path) {
            let version =
                entry.library.conn().query_row("PRAGMA data_version", [], |r| r.get(0))?;
            if entry.roots != roots || entry.version != version || entry.rules != rules {
                entry.modes = entry.library.chart_modes_in_song_roots(&roots, rules)?;
                entry.roots = roots;
                entry.rules = rules;
                entry.version = version;
            }
            return Ok(entry.modes.clone());
        }
        let library = LibraryDatabase::open_read_only(path)?;
        let version = library.conn().query_row("PRAGMA data_version", [], |r| r.get(0))?;
        let modes = library.chart_modes_in_song_roots(&roots, rules)?;
        *slot = Some(OwnedKeyModes {
            path: path.to_owned(),
            library,
            roots,
            version,
            modes: modes.clone(),
            rules,
        });
        Ok(modes)
    }
}

/// At most one query worker and one latest request. Invalidated jobs release
/// their large results on the worker whenever possible; none are joined here.
#[derive(Default)]
pub(super) struct SelectListLoader {
    owned_keys: Option<OwnedKeyCache>,
    generation: Arc<AtomicU64>,
    active: Option<SelectListWorker>,
    queued: Option<Box<SelectListRequest>>,
    requested_action: Option<SelectListAction>,
    input_boundary_ns: u128,
    // Refresh the current folder once navigation has installed or been cancelled.
    navigation_refresh: Option<SelectListAction>,
    /// A refresh that arrived or was interrupted outside Select. Every return
    /// path re-issues it, including Decide cancel which does not reload itself.
    deferred: Option<SelectListAction>,
}

impl SelectListLoader {
    pub(in crate::app) fn set_owned_keys(&mut self, enabled: bool, boot: &BootstrappedApp) {
        if !enabled {
            self.owned_keys = None;
        } else if self.owned_keys.is_none() {
            let cache = OwnedKeyCache::default();
            self.owned_keys = Some(cache.clone());
            let path = boot.app_paths.library_db.clone();
            let roots = enabled_root_paths(&boot.app_config);
            let rules = boot.profile_config.score_modes();
            // 先読み失敗時も通常の切り替え要求で再試行する。
            let _ = thread::Builder::new().name("select-owned-keys".into()).spawn(move || {
                let _ = cache.modes(&path, roots, rules);
            });
        }
    }

    pub(super) fn request(&mut self, request: SelectListRequest) {
        // A refresh can wait for the navigation to finish without extending the input lock.
        if let Some(previous) = &self.requested_action {
            match (previous.is_navigation(), request.action.is_navigation()) {
                (true, false) => {
                    if !matches!(self.navigation_refresh, Some(SelectListAction::RefreshDownloads))
                    {
                        self.navigation_refresh = Some(request.action);
                    }
                    return;
                }
                (false, true) => self.navigation_refresh = Some(previous.clone()),
                _ => {}
            }
        }
        self.requested_action = Some(request.action.clone());
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.queued = Some(Box::new(request));
        self.start_queued();
    }

    pub(super) fn loading(&self) -> bool {
        self.queued.is_some()
            || matches!(&self.active, Some(SelectListWorker::Query(generation, _))
                if *generation == self.generation.load(Ordering::Relaxed))
    }

    pub(super) fn navigation_pending(&self) -> bool {
        self.requested_action.as_ref().is_some_and(SelectListAction::is_navigation)
    }

    pub(super) fn input_predates_current_list(&self, timestamp: DeviceTimestamp) -> bool {
        matches!(timestamp, DeviceTimestamp::MonotonicNs(ns) if ns < self.input_boundary_ns)
    }

    pub(super) fn discard_buffered_input(&mut self) {
        self.input_boundary_ns = monotonic_timestamp_ns();
    }

    fn finish_request(&mut self) {
        if self.navigation_pending() {
            self.discard_buffered_input();
        }
        self.requested_action = None;
    }

    pub(super) fn cancel_chart_jump(&mut self, target: ChartJumpTarget) -> bool {
        if !matches!(&self.requested_action, Some(SelectListAction::ShowChart { target: active, .. }) if *active == target)
        {
            return false;
        }
        self.defer_navigation_refresh();
        self.cancel();
        true
    }

    pub(super) fn cancel_folder_entry(&mut self) -> bool {
        if !matches!(
            self.requested_action,
            Some(SelectListAction::Enter(_) | SelectListAction::EnterDifficulty { .. })
        ) {
            return false;
        }
        self.defer_navigation_refresh();
        self.cancel();
        true
    }

    fn defer_navigation_refresh(&mut self) {
        if let Some(refresh) = self.navigation_refresh.take() {
            self.defer(refresh);
        }
    }

    pub(super) fn cancel(&mut self) {
        if self.loading() {
            self.generation.fetch_add(1, Ordering::Relaxed);
            self.queued = None;
            self.finish_request();
            self.navigation_refresh = None;
        }
    }

    /// Keep only the refresh intent. A folder navigation requested against the
    /// old list is meaningless after leaving Select.
    pub(super) fn defer(&mut self, action: SelectListAction) {
        let action = match action {
            action if action.is_navigation() => SelectListAction::Refresh,
            action => action,
        };
        // RefreshDownloads keeps the current folder even if it is empty.
        if !matches!(self.deferred, Some(SelectListAction::RefreshDownloads)) {
            self.deferred = Some(action);
        }
    }

    /// Invalidate the in-flight load and remember it for the next Select frame.
    pub(super) fn suspend(&mut self) {
        if self.loading()
            && let Some(action) = self.requested_action.clone()
        {
            self.defer(action);
            self.defer_navigation_refresh();
            self.cancel();
        }
    }

    pub(super) fn take_deferred(&mut self) -> Option<SelectListAction> {
        self.deferred.take()
    }

    pub(super) fn poll(&mut self) -> Option<Completion> {
        let mut completed = None;
        if let Some(active) = self.active.take() {
            match active {
                SelectListWorker::Retire(rx) => {
                    if matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                        self.active = Some(SelectListWorker::Retire(rx));
                    }
                }
                SelectListWorker::Query(generation, rx) => match rx.try_recv() {
                    Ok(result) if generation == self.generation.load(Ordering::Relaxed) => {
                        completed = Some(result);
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        self.active = Some(SelectListWorker::Query(generation, rx))
                    }
                    Err(mpsc::TryRecvError::Disconnected)
                        if generation == self.generation.load(Ordering::Relaxed) =>
                    {
                        completed = Some((
                            self.requested_action.clone().unwrap_or(SelectListAction::Refresh),
                            Err(anyhow::anyhow!("select list worker disconnected")),
                        ));
                    }
                    Ok(obsolete) => self.retire(obsolete),
                    Err(mpsc::TryRecvError::Disconnected) => {}
                },
            }
        }
        if completed.is_some() {
            self.defer_navigation_refresh();
            self.finish_request();
        }
        self.start_queued();
        completed
    }

    /// Reuse the same one-worker budget for destruction. A fresh query waits
    /// behind this short task while the current list stays visible.
    pub(super) fn retire<T: Send + 'static>(&mut self, value: T) {
        debug_assert!(self.active.is_none());
        let (tx, rx) = mpsc::channel();
        if let Err(error) =
            thread::Builder::new().name("select-list-retire".into()).spawn(move || {
                drop(value);
                let _ = tx.send(());
            })
        {
            tracing::warn!(%error, "failed to start select list retirement");
        }
        self.active = Some(SelectListWorker::Retire(rx));
    }

    fn start_queued(&mut self) {
        if self.active.is_some() {
            return;
        }
        let Some(request) = self.queued.take() else {
            return;
        };
        let generation = self.generation.load(Ordering::Relaxed);
        let current = self.generation.clone();
        let (tx, rx) = mpsc::channel();
        let error_tx = tx.clone();
        let action = request.action.clone();
        let owned_keys = self.owned_keys.clone();
        if let Err(error) = thread::Builder::new().name("select-list".into()).spawn(move || {
            if current.load(Ordering::Relaxed) != generation {
                return;
            }
            let result = load_with_cache(&request, owned_keys.as_ref());
            if current.load(Ordering::Relaxed) == generation {
                let _ = tx.send((request.action.clone(), result));
                // スキャンやルート変更後、一覧の受け渡しを待たせずに次の巡回を準備する。
                if matches!(request.action, SelectListAction::Refresh)
                    && let Some(cache) = owned_keys
                {
                    let _ = cache.modes(
                        &request.library_path,
                        enabled_root_paths(&request.app_config),
                        request.profile_config.score_modes(),
                    );
                }
            }
        }) {
            let _ = error_tx.send((action, Err(error.into())));
        }
        self.active = Some(SelectListWorker::Query(generation, rx));
    }
}

#[cfg(test)]
fn load(request: &SelectListRequest) -> Result<LoadedSelectList> {
    load_with_cache(request, None)
}

fn load_with_cache(
    request: &SelectListRequest,
    cache: Option<&OwnedKeyCache>,
) -> Result<LoadedSelectList> {
    use crate::storage::{
        collection_db::CollectionDatabase, library_db::LibraryDatabase, score_db::ScoreDatabase,
    };
    let mut databases = None;
    let mode = if let SelectListAction::CycleOwnedKeys(forward) = request.action {
        let modes = cache.cloned().unwrap_or_default().modes(
            &request.library_path,
            enabled_root_paths(&request.app_config),
            request.profile_config.score_modes(),
        )?;
        request.mode.cycle_owned(forward, &modes)
    } else {
        request.mode
    };
    let jump = matches!(
        request.action,
        SelectListAction::EnterDifficulty { .. } | SelectListAction::ShowChart { .. }
    );
    let virtual_folders = VirtualFolderCatalog::load(&request.profile_paths.root_dir)
        .map_err(|error| format!("{error:#}"));
    let mut collections = SelectCollectionCache::default();
    let mut prepared = prepare_select_list(
        &request.action,
        &request.folder_stack,
        &request.selected_index_stack,
        request.selected_index,
        request.selected_key.clone(),
        |stack| {
            if let Some(rows) = external_folders::menu(
                request.external_folders.as_deref(),
                stack,
                &request.app_config,
            ) {
                return Ok((rows, mode));
            }
            // Folder-only rows already have their display order and key/difficulty filters keep them.
            if let Some(path) = stack.last() {
                if let Some(items) =
                    virtual_folders.as_ref().ok().and_then(|catalog| catalog.child_folders(path))
                {
                    return Ok((items, mode));
                }
                if path == FAVORITE_ROOT_PATH || path == FAVORITE_SONG_PATH {
                    let collection =
                        CollectionDatabase::open_read_only(&request.profile_paths.collection_db)?;
                    let items = if path == FAVORITE_ROOT_PATH {
                        favorite_root_items(&collection)?
                    } else {
                        load_select_items_for_favorite_songs(&collection)?
                    };
                    return Ok((items, mode));
                }
            }
            let (library_db, score_db, collection_db) = match &mut databases {
                Some(databases) => databases,
                None => databases.insert((
                    LibraryDatabase::open_read_only(&request.library_path)?,
                    ScoreDatabase::open_read_only(&request.profile_paths.score_db)?,
                    CollectionDatabase::open_read_only(&request.profile_paths.collection_db)?,
                )),
            };
            load_items_for_stack(
                SelectListContext {
                    boot: SelectListSource {
                        app_config: &request.app_config,
                        profile_config: &request.profile_config,
                        library_db,
                        score_db,
                        collection_db,
                    },
                    collections: &mut collections,
                    virtual_folders: &virtual_folders,
                },
                stack,
                &request.history,
                if jump { SelectModeFilter::All } else { mode },
                if jump { SelectDifficultyFilter::All } else { request.difficulty },
                request.sort,
            )
            .map(|(mut items, resolved)| {
                if stack.is_empty()
                    && let Some(catalog) = &request.external_folders
                {
                    catalog.prepend_roots(&mut items);
                }
                // A direct chart jump opens a related-song view without
                // changing the filters saved for the parent list.
                (items, if jump { mode } else { resolved })
            })
        },
    )?;
    let mut lr2_select_cache = super::select_same_folder::Lr2SelectCache::default();
    if let (Some(prepared), Some((library_db, score_db, _))) = (&mut prepared, databases) {
        // Table levels already resolved copies before enrichment. For other lists
        // only a replacement needs new metadata and analysis.
        let table_level = matches!(
            prepared.folder_stack.last().and_then(|path| parse_table_path(path)),
            Some(TablePath::Level { .. })
        );
        let charts: Vec<_> = prepared
            .items
            .iter()
            .filter_map(|item| match item {
                SelectItem::Chart(row) if !table_level => row.chart.as_ref(),
                _ => None,
            })
            .collect();
        let sources = library_db.registered_chart_replacements(&charts).unwrap_or_else(|error| {
            tracing::warn!(%error, "failed to resolve select chart sources");
            HashMap::new()
        });
        let replacement_ids: Vec<_> = sources.values().map(|s| s.chart.chart_id).collect();
        let analyses =
            library_db.chart_analysis_summaries_by_chart_ids(&replacement_ids).unwrap_or_default();
        for item in &mut prepared.items {
            if let SelectItem::Chart(row) = item
                && let Some(chart) = &row.chart
                && let Some(source) = sources.get(&chart.chart_id)
            {
                row.has_document = source.chart.has_document;
                row.chart_analysis = analyses.get(&source.chart.chart_id).cloned();
                row.chart = Some(source.chart.clone());
            }
        }
        // A refresh replaces the old cache. Prime the selected song's physical folder
        // here so a large set of alternate charts does not block the first fresh frame.
        if matches!(request.action, SelectListAction::Refresh)
            && let Some(SelectItem::Chart(row)) = prepared.items.get(prepared.selected_index)
            && let Some(chart) = &row.chart
        {
            lr2_select_cache.folder_difficulties(
                &library_db,
                &score_db,
                &chart.folder_path,
                request.profile_config.play.ln_mode_policy,
                request.profile_config.score_modes(),
            );
        }
    }
    let folder_revision = prepared
        .as_ref()
        .and_then(|list| {
            external_folders::list_revision(request.external_folders.as_deref(), &list.folder_stack)
        })
        .unwrap_or_default();
    Ok(LoadedSelectList { prepared, virtual_folders, lr2_select_cache, folder_revision })
}

#[cfg(test)]
mod profile;

#[cfg(test)]
mod table_modes;

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn request(boot: &BootstrappedApp, action: SelectListAction) -> SelectListRequest {
        SelectListRequest {
            external_folders: None,
            action,
            app_config: boot.app_config.clone(),
            profile_config: boot.profile_config.clone(),
            library_path: boot.app_paths.library_db.clone(),
            profile_paths: boot.profile_paths.clone(),
            folder_stack: Vec::new(),
            selected_index_stack: Vec::new(),
            selected_index: 0,
            selected_key: None,
            history: Vec::new(),
            mode: SelectModeFilter::All,
            difficulty: SelectDifficultyFilter::All,
            sort: SelectSort::Title,
        }
    }

    fn complete(loader: &mut SelectListLoader) -> Completion {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(result) = loader.poll() {
                return result;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn refreshes_do_not_invalidate_running_navigation() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let boot = data.boot();
        let mut loader = SelectListLoader::default();
        let (tx, rx) = mpsc::channel();
        let action = SelectListAction::Enter("bmz-filter:level".into());
        loader.active = Some(SelectListWorker::Query(0, rx));
        loader.requested_action = Some(action.clone());
        loader.request(request(&boot, SelectListAction::RefreshDownloads));
        loader.request(request(&boot, SelectListAction::Refresh));
        assert!(loader.navigation_pending());
        assert!(loader.queued.is_none());
        assert!(loader.take_deferred().is_none());
        let result = load(&request(&boot, action.clone()));
        tx.send((action, result)).unwrap();
        let buffered = DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns());
        let (action, result) = loader.poll().expect("apply the original navigation result");
        assert!(matches!(action, SelectListAction::Enter(_)));
        let prepared = result.unwrap().prepared.unwrap();
        assert_eq!(prepared.folder_stack, ["bmz-filter:level"]);
        assert!(!loader.loading());
        assert!(!loader.navigation_pending());
        assert!(loader.input_predates_current_list(buffered));
        assert!(matches!(loader.take_deferred(), Some(SelectListAction::RefreshDownloads)));
    }

    #[test]
    fn list_refresh_left_outside_select_is_reissued_as_refresh() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let boot = data.boot();
        let mut loader = SelectListLoader::default();
        let (_tx, rx) = mpsc::channel();
        loader.active = Some(SelectListWorker::Query(0, rx));
        loader.request(request(&boot, SelectListAction::RefreshDownloads));
        loader.suspend();
        assert!(!loader.loading(), "suspended work is invalidated");
        loader.defer(SelectListAction::Enter("bmz-table:".into()));
        assert!(matches!(loader.take_deferred(), Some(SelectListAction::RefreshDownloads)));
        loader.defer(SelectListAction::Exit);
        assert!(matches!(loader.take_deferred(), Some(SelectListAction::Refresh)));
        assert!(loader.take_deferred().is_none());
        loader.suspend();
        assert!(loader.take_deferred().is_none(), "idle loader defers nothing");
    }

    #[test]
    fn navigation_cancel_discards_even_a_buffered_completion() {
        let mut loader = SelectListLoader::default();
        let (tx, rx) = mpsc::channel();
        loader.active = Some(SelectListWorker::Query(0, rx));
        let action = SelectListAction::Enter("bmz-table:".into());
        loader.requested_action = Some(action.clone());
        tx.send((action, Err(anyhow::anyhow!("obsolete")))).unwrap();
        let buffered = DeviceTimestamp::MonotonicNs(monotonic_timestamp_ns());
        assert!(!loader.input_predates_current_list(buffered));
        assert!(loader.cancel_folder_entry());
        assert!(!loader.loading());
        assert!(!loader.navigation_pending());
        assert!(loader.input_predates_current_list(buffered));
        assert!(
            !loader.input_predates_current_list(DeviceTimestamp::MonotonicNs(
                monotonic_timestamp_ns()
            ))
        );
        assert!(loader.poll().is_none());
        assert!(matches!(loader.active, Some(SelectListWorker::Retire(_))));
    }

    #[test]
    fn navigation_cancel_keeps_a_deferred_download_refresh() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let boot = data.boot();
        let mut loader = SelectListLoader::default();
        let (_tx, rx) = mpsc::channel();
        loader.active = Some(SelectListWorker::Query(0, rx));
        loader.request(request(&boot, SelectListAction::RefreshDownloads));
        assert!(!loader.navigation_pending());
        assert!(!loader.cancel_folder_entry());
        loader.request(request(&boot, SelectListAction::Enter("bmz-table:".into())));
        loader.request(request(&boot, SelectListAction::Refresh));
        assert!(loader.cancel_folder_entry());
        assert!(!loader.navigation_pending());
        assert!(matches!(loader.take_deferred(), Some(SelectListAction::RefreshDownloads)));
    }

    #[test]
    fn registered_chart_jump_can_be_cancelled_while_loading() {
        let mut loader = SelectListLoader::default();
        let (_tx, rx) = mpsc::channel();
        loader.active = Some(SelectListWorker::Query(0, rx));
        let target = ChartJumpTarget::Verified { chart_id: 3, sha256: [1; 32] };
        loader.requested_action =
            Some(SelectListAction::ShowChart { path: same_folder_path("song"), target });
        assert!(loader.navigation_pending());
        assert!(!loader.cancel_chart_jump(ChartJumpTarget::Hash([1; 32])));
        assert!(loader.navigation_pending());
        assert!(loader.cancel_chart_jump(target));
        assert!(!loader.navigation_pending());
        assert!(!loader.loading());
    }

    #[test]
    fn folder_exit_ignores_cancel_but_can_be_suspended() {
        let mut loader = SelectListLoader::default();
        let (_tx, rx) = mpsc::channel();
        loader.active = Some(SelectListWorker::Query(0, rx));
        loader.requested_action = Some(SelectListAction::Exit);
        assert!(!loader.cancel_folder_entry());
        assert!(loader.navigation_pending());
        loader.suspend();
        assert!(!loader.navigation_pending());
        assert!(matches!(loader.take_deferred(), Some(SelectListAction::Refresh)));
    }

    #[test]
    fn list_query_failure_keeps_a_result_error_and_can_be_retried() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let boot = data.boot();
        let mut loader = SelectListLoader::default();
        let mut failed = request(&boot, SelectListAction::Refresh);
        failed.library_path = data.paths.data_dir.join("does-not-exist.db");
        loader.request(failed);
        assert!(complete(&mut loader).1.is_err());
        loader.request(request(&boot, SelectListAction::Refresh));
        assert!(complete(&mut loader).1.unwrap().prepared.is_some());
    }
}
