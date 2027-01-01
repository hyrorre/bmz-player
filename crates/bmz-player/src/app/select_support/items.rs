pub(in crate::app) struct SelectListContext<'a> {
    pub boot: SelectListSource<'a>,
    pub collections: &'a mut crate::screens::select_model::SelectCollectionCache,
    pub virtual_folders: &'a Result<crate::screens::select_model::VirtualFolderCatalog, String>,
}

/// Only immutable settings and query connections are needed to build a list.
/// Workers open their own read-only connections instead of sharing the app's DBs.
#[derive(Clone, Copy)]
pub(in crate::app) struct SelectListSource<'a> {
    pub app_config: &'a crate::config::app_config::AppConfig,
    pub profile_config: &'a crate::config::profile_config::ProfileConfig,
    pub library_db: &'a crate::storage::library_db::LibraryDatabase,
    pub score_db: &'a crate::storage::score_db::ScoreDatabase,
    pub collection_db: &'a crate::storage::collection_db::CollectionDatabase,
}

impl<'a> From<&'a BootstrappedApp> for SelectListSource<'a> {
    fn from(boot: &'a BootstrappedApp) -> Self {
        Self {
            app_config: &boot.app_config,
            profile_config: &boot.profile_config,
            library_db: &boot.library_db,
            score_db: &boot.score_db,
            collection_db: &boot.collection_db,
        }
    }
}

pub(in crate::app) fn enabled_root_paths(
    app_config: &crate::config::app_config::AppConfig,
) -> Vec<String> {
    app_config.songs.roots.iter().filter(|p| p.enabled).map(|p| p.path.clone()).collect()
}

pub(in crate::app) fn table_source_order(
    app_config: &crate::config::app_config::AppConfig,
) -> Vec<String> {
    enabled_table_source_urls(app_config).map(str::to_owned).collect()
}

pub(in crate::app) fn enabled_table_source_urls(
    app_config: &crate::config::app_config::AppConfig,
) -> impl Iterator<Item = &str> {
    app_config
        .tables
        .sources
        .iter()
        .filter(|source| source.enabled)
        .map(|source| source.url.as_str())
}

/// 選曲リストを構築し、mode filter / sort を適用して返す。
///
/// mode filter は beatoraja `BarManager` 準拠で、指定モードがこの一覧の
/// チャートを「全て」消してしまう場合のみ、チャートが残るモードへ前方向に
/// 自動送りする。実際に適用したモードを items と共に返すので、呼び出し側で
/// 永続化 / 表示状態を更新できる。
pub(in crate::app) fn load_items_for_stack(
    context: SelectListContext<'_>,
    stack: &[String],
    search_history: &[String],
    mode_filter: SelectModeFilter,
    difficulty_filter: SelectDifficultyFilter,
    sort: SelectSort,
) -> Result<(Vec<SelectItem>, SelectModeFilter)> {
    load_items_for_stack_with_startup(
        context,
        stack,
        search_history,
        mode_filter,
        difficulty_filter,
        sort,
        None,
    )
}

pub(in crate::app) fn load_items_for_stack_at_startup(
    context: SelectListContext<'_>,
    stack: &[String],
    search_history: &[String],
    mode_filter: SelectModeFilter,
    difficulty_filter: SelectDifficultyFilter,
    sort: SelectSort,
    startup: Instant,
) -> Result<(Vec<SelectItem>, SelectModeFilter)> {
    load_items_for_stack_with_startup(
        context,
        stack,
        search_history,
        mode_filter,
        difficulty_filter,
        sort,
        Some(startup),
    )
}

fn load_items_for_stack_with_startup(
    context: SelectListContext<'_>,
    stack: &[String],
    search_history: &[String],
    mode_filter: SelectModeFilter,
    difficulty_filter: SelectDifficultyFilter,
    sort: SelectSort,
    startup: Option<Instant>,
) -> Result<(Vec<SelectItem>, SelectModeFilter)> {
    let boot = context.boot;
    let phase = StartupPhase::optional(startup, "select_list_build");
    let mut items = phase.result(build_select_items_for_stack_with_startup(
        &boot,
        context.virtual_folders,
        stack,
        search_history,
        startup,
    ))?;
    let phase = StartupPhase::optional(startup, "select_list_db_and_formatting");
    let result = (|| {
        let collection_cache = context.collections;
        let chart_ids = items
            .iter()
            .filter_map(|item| match item {
                SelectItem::Chart(row) => row.chart.as_ref().map(|chart| chart.chart_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        let first_seen = boot.library_db.chart_first_seen_at_by_chart_ids(&chart_ids)?;
        for item in &mut items {
            if let SelectItem::Chart(row) = item {
                row.lr2_added_at =
                    row.chart.as_ref().and_then(|chart| first_seen.get(&chart.chart_id).copied());
            }
        }
        let ordered_course_contents =
            stack.last().and_then(|path| parse_course_contents_path(path));
        if ordered_course_contents.is_some() {
            if let Err(error) = StartupPhase::optional(startup, "select_list_collection_flags")
                .result(collection_cache.apply(boot.library_db, boot.collection_db, &mut items))
            {
                tracing::error!(%error, "failed to apply collection flags to course contents");
            }
            return Ok((items, mode_filter));
        }
        let rules = boot.profile_config.score_modes();
        let resolved = resolve_non_empty_mode_filter(&items, mode_filter, rules);
        apply_select_mode_filter(&mut items, resolved, rules);
        apply_select_difficulty_filter(&mut items, difficulty_filter);
        apply_select_sort(&mut items, sort);
        // Favorite chart and song detail loaders already attach flags for their public callers.
        let flags_loaded = stack.last().is_some_and(|p| {
            p == FAVORITE_CHART_PATH || parse_favorite_song_detail_path(p).is_some()
        });
        if !flags_loaded
            && let Err(error) = StartupPhase::optional(startup, "select_list_collection_flags")
                .result(collection_cache.apply(boot.library_db, boot.collection_db, &mut items))
        {
            tracing::error!(%error, "failed to apply collection flags to select items");
        }
        // A picker returns one specific chart. Random play commands have no target here.
        if !external_folders::in_picker(stack) {
            let random_items = random_select_items_from_items(&items, &boot.profile_config.select);
            items.splice(0..0, random_items);
        }
        Ok((items, resolved))
    })();
    phase.result(result)
}

pub(in crate::app) fn build_select_items_for_stack(
    boot: &SelectListSource<'_>,
    virtual_folders: &Result<crate::screens::select_model::VirtualFolderCatalog, String>,
    stack: &[String],
    search_history: &[String],
) -> Result<Vec<SelectItem>> {
    build_select_items_for_stack_with_startup(boot, virtual_folders, stack, search_history, None)
}

fn build_select_items_for_stack_with_startup(
    boot: &SelectListSource<'_>,
    virtual_folders: &Result<crate::screens::select_model::VirtualFolderCatalog, String>,
    stack: &[String],
    search_history: &[String],
    startup: Option<Instant>,
) -> Result<Vec<SelectItem>> {
    let phase = StartupPhase::optional(startup, "select_list_sources");
    let active_song_roots = enabled_root_paths(boot.app_config);
    if let Some(path) = stack.last().filter(|p| p.starts_with(VIRTUAL_FOLDER_PATH_PREFIX)) {
        phase.complete();
        return virtual_folders.as_ref().map_err(|error| anyhow::anyhow!("{error}"))?.load_items(
            boot.library_db,
            boot.score_db,
            path,
            boot.profile_config.play.ln_mode_policy,
            boot.profile_config.score_modes(),
            Some(&active_song_roots),
        );
    }
    let mut active_table_sources = table_source_order(boot.app_config);
    if let Some(identity) = RianTableIdentity::from_ir_config(&boot.profile_config.ir) {
        match StartupPhase::optional(startup, "select_list_cached_ir_sources")
            .result(active_rian_table_source_urls(boot.library_db, &identity))
        {
            Ok(sources) => active_table_sources.extend(sources),
            Err(error) => tracing::warn!(%error, "failed to load cached rianIR table sources"),
        }
    }
    phase.complete();
    Ok(match stack.last() {
        Some(path) if path.starts_with(crate::screens::settings_model::CONFIG_ROOT_PATH) => {
            crate::screens::settings_model::load_settings_items_for_config(
                path,
                boot.profile_config.ui.locale(),
                boot.app_config,
                boot.profile_config,
            )
        }
        Some(path) if path == COURSE_ROOT_PATH => {
            let mut items = load_select_items_for_courses(
                boot.library_db,
                boot.score_db,
                boot.profile_config.play.ln_mode_policy,
                boot.profile_config.score_modes(),
            )?;
            items.push(new_course_item_for_locale(boot.profile_config.ui.locale()));
            items.push(random_mix_item());
            items
        }
        Some(path) if parse_course_contents_path(path).is_some() => {
            let course_id = parse_course_contents_path(path).unwrap();
            load_select_items_for_course_contents(
                boot.library_db,
                boot.score_db,
                course_id,
                boot.profile_config.play.ln_mode_policy,
                boot.profile_config.score_modes(),
            )?
        }
        Some(path) if path == FAVORITE_ROOT_PATH => favorite_root_items(boot.collection_db)?,
        Some(path) if path == FAVORITE_CHART_PATH => load_select_items_for_favorite_charts(
            boot.library_db,
            boot.score_db,
            boot.collection_db,
            boot.profile_config.play.ln_mode_policy,
            boot.profile_config.score_modes(),
            &active_table_sources,
            Some(&active_song_roots),
            Some(&active_table_sources),
        )?,
        Some(path) if path == FAVORITE_SONG_PATH => {
            load_select_items_for_favorite_songs(boot.collection_db)?
        }
        Some(path) if parse_favorite_song_detail_path(path).is_some() => {
            let representative_sha256 = parse_favorite_song_detail_path(path).unwrap();
            load_select_items_for_favorite_song(
                boot.library_db,
                boot.score_db,
                boot.collection_db,
                representative_sha256,
                boot.profile_config.play.ln_mode_policy,
                boot.profile_config.score_modes(),
                &active_table_sources,
                Some(&active_song_roots),
                Some(&active_table_sources),
            )?
        }
        Some(path) if path.starts_with(SEARCH_PATH_PREFIX) => match parse_search_query(path) {
            Some(query) => load_select_items_for_search_for_rule_mode_with_filters(
                boot.library_db,
                boot.score_db,
                query,
                boot.profile_config.play.ln_mode_policy,
                boot.profile_config.score_modes(),
                &active_table_sources,
                Some(&active_song_roots),
                Some(&active_table_sources),
            )?,
            None => Vec::new(),
        },
        Some(path) if parse_same_folder_path(path).is_some() => {
            let folder = parse_same_folder_path(path).unwrap();
            load_select_items_in_folder_for_rule_mode_with_filters(
                boot.library_db,
                boot.score_db,
                folder,
                boot.profile_config.play.ln_mode_policy,
                boot.profile_config.score_modes(),
                &active_table_sources,
                Some(&active_song_roots),
                Some(&active_table_sources),
            )?
        }
        Some(path) if path.starts_with(TABLE_ROOT_PATH) => match parse_table_path(path) {
            Some(TablePath::Root) => table_folder_items_for_active_sources(
                boot.library_db,
                &active_table_sources,
                Some(&active_table_sources),
            )?,
            Some(TablePath::Table { source_url }) => {
                if !active_table_sources.iter().any(|url| url == source_url) {
                    return Ok(Vec::new());
                }
                table_level_folder_items(
                    boot.library_db,
                    boot.score_db,
                    source_url,
                    boot.profile_config.play.ln_mode_policy,
                    boot.profile_config.score_modes(),
                )?
            }
            Some(TablePath::Level { source_url, level }) => {
                if !active_table_sources.iter().any(|url| url == source_url) {
                    return Ok(Vec::new());
                }
                load_select_items_in_table_level_for_rule_mode(
                    boot.library_db,
                    boot.score_db,
                    source_url,
                    level,
                    boot.profile_config.play.ln_mode_policy,
                    boot.profile_config.score_modes(),
                )?
            }
            None => Vec::new(),
        },
        Some(folder) => load_select_items_in_folder_for_rule_mode_with_filters(
            boot.library_db,
            boot.score_db,
            folder,
            boot.profile_config.play.ln_mode_policy,
            boot.profile_config.score_modes(),
            &active_table_sources,
            Some(&active_song_roots),
            Some(&active_table_sources),
        )?,
        None => {
            let phase = StartupPhase::optional(startup, "select_root_base_items");
            // ルートには曲フォルダに続けて、コースフォルダ・各難易度表フォルダを並べる。
            // COURSE は選曲画面からの新規作成入口も兼ねるため、保存済みコースがなくても表示する。
            let mut items = root_folder_items(&active_song_roots);
            items.push(course_root_item());
            phase.complete();
            let phase = StartupPhase::optional(startup, "select_root_difficulty_table_folders");
            match phase.result(table_folder_items_for_active_sources(
                boot.library_db,
                &active_table_sources,
                Some(&active_table_sources),
            )) {
                Ok(tables) => items.extend(tables),
                Err(error) => {
                    tracing::error!(%error, "failed to load difficulty table folders");
                }
            }
            let phase = StartupPhase::optional(startup, "select_root_virtual_folders");
            match phase.result(virtual_folders.as_ref().map(|catalog| catalog.root_items())) {
                Ok(folders) => items.extend(folders),
                Err(error) => {
                    tracing::error!(%error, "failed to load virtual-folder catalog");
                }
            }
            let phase = StartupPhase::optional(startup, "select_root_favorite_folders");
            match phase.result(favorite_root_items(boot.collection_db)) {
                Ok(favorites) if !favorites.is_empty() => {
                    let after_best = items
                        .iter()
                        .position(|item| {
                            matches!(item, SelectItem::Folder { path, .. }
                                if path == "bmz-filter:my-best")
                        })
                        .map_or(items.len(), |index| index + 1);
                    items.insert(after_best, favorite_root_item());
                }
                Ok(_) => {}
                Err(error) => tracing::error!(%error, "failed to check favorite root"),
            }
            let phase = StartupPhase::optional(startup, "select_root_settings_and_history");
            items.push(settings_root_item_for_locale(boot.profile_config.ui.locale()));
            if !search_history.is_empty() {
                items.extend(search_history_folder_items_for_locale(
                    search_history,
                    boot.profile_config.ui.locale(),
                ));
            }
            phase.complete();
            items
        }
    })
}
use super::*;
