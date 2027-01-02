use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};

#[test]
#[ignore = "reads the configured library and compares cold and warm KEYS queries"]
fn profile_owned_key_modes() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("BMZ_DATA_DIR").expect("set BMZ_DATA_DIR"));
    let config = toml::from_str(&std::fs::read_to_string(data.join("config.toml"))?)?;
    let roots = enabled_root_paths(&config);
    let path = data.join("library.db");
    let fixture = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let boot = fixture.boot();
    let mut request = tests::request(&boot, SelectListAction::CycleOwnedKeys(true));
    request.library_path = path.clone();
    request.app_config = config;
    let cache = OwnedKeyCache::default();
    let rules = request.profile_config.score_modes();
    let mut expected = cache.modes(&path, roots.clone(), rules)?;
    expected.sort();
    assert!(!expected.is_empty());
    let mut baseline = None;
    for cached in [false, true] {
        let mut times = Vec::new();
        let mut lists = Vec::new();
        for _ in 0..7 {
            let start = Instant::now();
            let mut modes = if cached {
                cache.modes(&path, roots.clone(), rules)?
            } else {
                LibraryDatabase::open_read_only(&path)?.chart_modes_in_song_roots(&roots, rules)?
            };
            times.push(start.elapsed());
            modes.sort();
            assert_eq!(modes, expected);
            let start = Instant::now();
            let prepared = load_with_cache(&request, cached.then_some(&cache))?.prepared.unwrap();
            lists.push(start.elapsed());
            let result = (
                prepared.mode_filter,
                prepared.items.iter().map(select_item_key).collect::<Vec<_>>(),
            );
            assert_eq!(baseline.get_or_insert_with(|| result.clone()), &result);
        }
        times.sort();
        lists.sort();
        eprintln!("owned KEYS root list cached={cached} median={:?} samples={lists:?}", lists[3]);
        eprintln!(
            "owned KEYS cached={cached} roots={} modes={} median={:?} samples={times:?}",
            roots.len(),
            expected.len(),
            times[3]
        );
    }
    Ok(())
}

fn benchmark_request() -> Result<SelectListRequest> {
    anyhow::ensure!(std::env::var_os("BMZ_DATA_DIR").is_some(), "set BMZ_DATA_DIR to a fixture");
    let paths = crate::paths::resolve_app_paths()?;
    let profile = crate::paths::resolve_profile_paths(&paths, "bench")?;
    Ok(SelectListRequest {
        external_folders: None,
        action: SelectListAction::Refresh,
        app_config: toml::from_str(&std::fs::read_to_string(&paths.config_toml)?)?,
        profile_config: toml::from_str(&std::fs::read_to_string(&profile.profile_toml)?)?,
        library_path: paths.library_db,
        profile_paths: profile,
        folder_stack: vec![],
        selected_index_stack: vec![],
        selected_index: 0,
        selected_key: None,
        history: vec![],
        mode: SelectModeFilter::All,
        difficulty: SelectDifficultyFilter::All,
        sort: SelectSort::Title,
    })
}

#[test]
#[ignore = "compares every virtual folder using an explicit benchmark data directory"]
fn profile_virtual_folders() -> Result<()> {
    use crate::screens::select_model::virtual_folder_summary;
    use crate::storage::{library_db::LibraryDatabase, score_db::ScoreDatabase};
    let mut request = benchmark_request()?;
    let profile = &request.profile_paths;
    let roots = enabled_root_paths(&request.app_config);
    let library = LibraryDatabase::open_read_only(&request.library_path)?;
    let scores = ScoreDatabase::open_read_only(&profile.score_db)?;
    let catalog = VirtualFolderCatalog::load(&profile.root_dir)?;
    let mut paths: Vec<_> = catalog
        .root_items()
        .into_iter()
        .filter_map(|item| match item {
            SelectItem::Folder { path, .. } => Some(path),
            _ => None,
        })
        .collect();
    paths.extend([FAVORITE_ROOT_PATH, FAVORITE_CHART_PATH, FAVORITE_SONG_PATH].map(String::from));
    let selected = std::env::var("BMZ_SELECT_BENCH_PATHS").ok();
    if let Some(selected) = &selected {
        paths = selected.split(',').map(str::to_owned).collect();
    }
    while let Some(path) = paths.pop() {
        request.action = SelectListAction::Enter(path.clone());
        let now = Instant::now();
        let list = load(&request)?.prepared;
        let list_us = now.elapsed().as_micros();
        let mut digest = DefaultHasher::new();
        let items = list.as_ref().map_or(&[][..], |list| list.items.as_slice());
        for item in items {
            format!("{item:?}").hash(&mut digest);
            if selected.is_none()
                && let SelectItem::Folder { path, .. } = item
                && (path.starts_with("bmz-filter:")
                    || parse_favorite_song_detail_path(path).is_some())
            {
                paths.push(path.clone());
            }
        }
        let now = Instant::now();
        let summary = if path.starts_with("bmz-filter:") {
            let (ln, modes) = request.profile_config.score_modes_with_fallback();
            Some(virtual_folder_summary(
                &library,
                &scores,
                &request.profile_paths.root_dir,
                &path,
                ln,
                modes,
                &roots,
            )?)
        } else {
            None
        };
        let summary_us = now.elapsed().as_micros();
        println!(
            "FOLDER {path} {list_us} {summary_us} {} {} {summary:?}",
            items.len(),
            digest.finish()
        );
    }
    Ok(())
}

#[test]
#[ignore = "release probe with an explicit local benchmark data directory"]
fn profile_select_navigation() -> Result<()> {
    use crate::screens::select_model::{
        select_folder_summary_for_rule_mode, virtual_folder_summary,
    };
    use crate::storage::{library_db::LibraryDatabase, score_db::ScoreDatabase};
    use bmz_render::scene::SelectRowKind;
    let folder = std::env::var("BMZ_SELECT_BENCH_FOLDER")?;
    let large = std::env::var("BMZ_SELECT_BENCH_LARGE_FOLDER")?;
    let mut request = benchmark_request()?;
    let profile = &request.profile_paths;
    let roots = enabled_root_paths(&request.app_config);
    let library = LibraryDatabase::open_read_only(&request.library_path)?;
    let scores = ScoreDatabase::open_read_only(&profile.score_db)?;
    let (ln, rule) = request.profile_config.score_modes_with_fallback();
    let folder = folder.as_str();
    for (label, action, stack) in [
        ("enter", SelectListAction::Enter(folder.into()), vec![]),
        ("exit", SelectListAction::Exit, vec![folder.into()]),
        ("large", SelectListAction::Enter(large.clone()), vec![]),
        ("virtual", SelectListAction::Enter("bmz-filter:level/7k/level-12".into()), vec![]),
    ] {
        request.action = action;
        request.folder_stack = stack;
        let now = Instant::now();
        let list = load(&request)?.prepared.unwrap();
        let elapsed = now.elapsed();
        let mut digest = DefaultHasher::new();
        for item in &list.items {
            format!("{item:?}").hash(&mut digest);
        }
        println!("PROBE {label} {} {} {}", elapsed.as_micros(), list.items.len(), digest.finish());
    }
    for path in [
        folder,
        large.as_str(),
        "bmz-filter:level/7k/level-12",
        "bmz-filter:my-best",
        "bmz-filter:lamp-update/day-0",
    ] {
        let now = Instant::now();
        let summary = if path.starts_with("bmz-filter:") {
            virtual_folder_summary(&library, &scores, &profile.root_dir, path, ln, rule, &roots)?
        } else {
            select_folder_summary_for_rule_mode(
                &library,
                &scores,
                path,
                SelectRowKind::Folder,
                ln,
                rule,
            )?
            .unwrap()
        };
        println!("PROBE {path} {} {summary:?}", now.elapsed().as_micros());
    }
    let mut items: Vec<_> = (0..10000)
        .map(|i| SelectItem::Folder {
            path: format!("folder/{i}"),
            name: i.to_string(),
            kind: SelectRowKind::Folder,
            summary: None,
        })
        .collect();
    let indices = select_visible_item_indices(items.len(), 0, 25);
    let mut runtime =
        super::super::select_folder_summary::SelectFolderSummaryRuntime::disabled(&[], ln, rule);
    runtime.refresh(&mut items, &indices, ln, rule, &roots, None);
    let now = Instant::now();
    for _ in 0..300 {
        runtime.refresh(std::hint::black_box(&mut items), &indices, ln, rule, &roots, None);
    }
    println!("PROBE poll {}", now.elapsed().as_micros() / 300);
    Ok(())
}
