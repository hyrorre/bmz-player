use super::*;
use crate::app::tests::{select_chart_row, select_course_row};
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::config::app_config::DifficultyTableSource;
use crate::difficulty_table::{FetchedDifficultyTable, FetchedTableEntry};
use crate::storage::common::hash_to_hex;

const SOURCE_URL: &str = "https://example.com/table";

fn boot_with_source(data: &ProfileTestDir) -> BootstrappedApp {
    let mut boot = data.boot();
    boot.app_config.tables.sources =
        vec![DifficultyTableSource { url: SOURCE_URL.into(), enabled: true }];
    boot
}

fn store_table(boot: &mut BootstrappedApp, levels: &[(u8, &str)]) {
    store_table_for(boot, SOURCE_URL, "★", levels);
}

fn store_table_for(boot: &mut BootstrappedApp, source: &str, symbol: &str, levels: &[(u8, &str)]) {
    boot.library_db
        .upsert_difficulty_table(&FetchedDifficultyTable {
            source_url: source.into(),
            head_url: source.into(),
            name: "Difficulty table".into(),
            symbol: symbol.into(),
            level_order: Vec::new(),
            entries: levels
                .iter()
                .map(|(hash, level)| FetchedTableEntry {
                    level: (*level).into(),
                    sha256: hash_to_hex(&[*hash; 32]),
                    ..Default::default()
                })
                .collect(),
            courses: Vec::new(),
            fetched_at: 1,
        })
        .unwrap();
}

#[test]
fn dedicated_viewer_reads_local_difficulty_tables_from_the_primary_library() {
    let data = ProfileTestDir::new();
    let mut normal = boot_with_source(&data);
    crate::config::save::save_app_config(&normal.app_paths.config_toml, &normal.app_config)
        .unwrap();
    let path = data.paths.data_dir.join("preview.bms");
    std::fs::write(&path, "#TITLE Preview\n#BPM 120\n#00111:01\n").unwrap();
    let viewer =
        bootstrap::bootstrap_viewer_with_paths(data.paths.clone(), &path, 0, 1, None).unwrap();
    let sha256 = viewer.app.library_db.chart_sha256_by_chart_id(viewer.chart_id).unwrap().unwrap();
    normal
        .library_db
        .upsert_difficulty_table(&FetchedDifficultyTable {
            source_url: SOURCE_URL.into(),
            head_url: SOURCE_URL.into(),
            name: "Local table".into(),
            symbol: "sl".into(),
            level_order: vec![],
            entries: vec![FetchedTableEntry {
                level: "12".into(),
                sha256: hash_to_hex(&sha256),
                ..Default::default()
            }],
            courses: vec![],
            fetched_at: 1,
        })
        .unwrap();
    let hashes = ChartTableHashes { sha256: Some(sha256), md5: None };
    assert_eq!(PlayDifficultyTables::capture(&viewer.app, hashes, 0).memberships.joined(), "sl12");
    assert!(viewer.app.library_db.list_difficulty_tables().unwrap().is_empty());
    assert!(normal.library_db.chart_id_by_chart_file_path(&viewer.chart_path).unwrap().is_none());
    drop(viewer);
}

#[test]
fn select_and_result_memberships_follow_table_reordering_and_refetch() {
    const SECOND_SOURCE: &str = "https://example.com/second";
    let data = ProfileTestDir::new();
    let mut boot = boot_with_source(&data);
    boot.app_config
        .tables
        .sources
        .push(DifficultyTableSource { url: SECOND_SOURCE.into(), enabled: true });
    store_table_for(&mut boot, SECOND_SOURCE, "sl", &[(1, "07")]);
    store_table(&mut boot, &[(1, "11")]);

    let row = SelectItem::Chart(select_chart_row(1));
    let chart = ChartTableHashes { sha256: Some([1; 32]), md5: Some([0; 16]) };
    let mut cache = None;
    let selected = select_memberships(&boot, &mut cache, Some(&row));
    assert_eq!(selected.joined(), "★11 sl07");

    let old_stage = PlayDifficultyTables::capture(&boot, chart, 0);
    boot.app_config.tables.sources.swap(0, 1);
    assert!(!old_stage.is_current(&boot, chart, 0));
    assert_eq!(old_stage.for_result(chart, false).joined(), "★11 sl07");
    assert_eq!(select_memberships(&boot, &mut cache, Some(&row)).joined(), "sl07 ★11");

    store_table_for(&mut boot, SECOND_SOURCE, "sl", &[(1, "08")]);
    // The refetch handler drops the Select cache and bumps the Play revision.
    cache = None;
    let selected = select_memberships(&boot, &mut cache, Some(&row));
    assert_eq!(selected.joined(), "sl08 ★11");
    assert_eq!(selected.label(0), "sl08");
    assert_eq!(selected.label(1), "★11");
    assert_eq!(selected.label(2), "");

    let sources = table_source_order(&boot.app_config);
    let folders = crate::screens::select_model::table_folder_items_for_active_sources(
        &boot.library_db,
        &sources,
        Some(&sources),
    )
    .unwrap();
    let paths: Vec<_> = folders
        .iter()
        .map(|item| match item {
            SelectItem::Folder { path, .. } => path.as_str(),
            _ => panic!("expected a difficulty table folder"),
        })
        .collect();
    assert_eq!(
        paths,
        selected
            .entries()
            .iter()
            .map(|entry| format!("{TABLE_ROOT_PATH}{}", entry.source_url))
            .collect::<Vec<_>>()
    );
    let stage = PlayDifficultyTables::capture(&boot, chart, 1);
    assert_eq!(stage.for_result(chart, false).entries(), selected.entries());
}

#[test]
fn select_memberships_follow_the_cursor_and_cache_empty_results() {
    let data = ProfileTestDir::new();
    let mut boot = boot_with_source(&data);
    store_table(&mut boot, &[(1, "11"), (2, "EX")]);
    let folder = SelectItem::Folder {
        path: COURSE_ROOT_PATH.into(),
        name: "Course folder".into(),
        kind: bmz_render::scene::SelectRowKind::Folder,
        summary: None,
    };
    let course = SelectItem::Course(select_course_row(2, 2));
    let first = SelectItem::Chart(select_chart_row(1));
    let second = SelectItem::Chart(select_chart_row(2));
    let mut missing = select_chart_row(3);
    missing.entry_sha256 = missing.score_sha256();
    missing.chart = None;
    let missing = SelectItem::Chart(missing);
    let mut without_hashes = select_chart_row(4);
    without_hashes.chart = None;
    let without_hashes = SelectItem::Chart(without_hashes);

    let mut cache = None;
    for (row, label) in [
        (&first, "★11"),
        (&second, "★EX"),
        (&folder, ""),
        (&course, ""),
        (&without_hashes, ""),
        (&missing, ""),
    ] {
        assert_eq!(select_memberships(&boot, &mut cache, Some(row)).joined(), label);
    }
    store_table(&mut boot, &[(1, "11"), (2, "EX"), (3, "07")]);
    assert!(select_memberships(&boot, &mut cache, Some(&missing)).entries().is_empty());
    cache = None;
    assert_eq!(select_memberships(&boot, &mut cache, Some(&missing)).joined(), "★07");

    boot.app_config.tables.sources[0].enabled = false;
    assert!(select_memberships(&boot, &mut cache, Some(&missing)).entries().is_empty());
    boot.app_config.tables.sources[0].enabled = true;
    assert_eq!(select_memberships(&boot, &mut cache, Some(&missing)).joined(), "★07");
    assert!(boot.library_db.delete_difficulty_table(SOURCE_URL).unwrap());
    cache = None;
    assert!(select_memberships(&boot, &mut cache, Some(&missing)).entries().is_empty());
}

#[test]
fn select_memberships_retry_failed_reads_and_keep_the_recovered_result() {
    let data = ProfileTestDir::new();
    let mut boot = boot_with_source(&data);
    store_table(&mut boot, &[(1, "11")]);
    let row = SelectItem::Chart(select_chart_row(1));
    let mut cache = None;
    boot.library_db
        .conn()
        .execute_batch("ALTER TABLE difficulty_table_entries RENAME TO unavailable_entries;")
        .unwrap();
    let select = |cache: &mut Option<_>| select_memberships(&boot, cache, Some(&row));
    let started = Instant::now();
    assert!(select(&mut cache).entries().is_empty());
    let Some(SelectedMemberships::RetryAt(retry_at)) = cache.as_ref().map(|cached| &cached.state)
    else {
        panic!("failed read must schedule a retry");
    };
    assert!(*retry_at >= started + Duration::from_secs(1));

    boot.library_db
        .conn()
        .execute_batch("ALTER TABLE unavailable_entries RENAME TO difficulty_table_entries;")
        .unwrap();
    cache.as_mut().unwrap().state =
        SelectedMemberships::RetryAt(Instant::now() + Duration::from_secs(60));
    assert!(select(&mut cache).entries().is_empty());
    cache.as_mut().unwrap().state = SelectedMemberships::RetryAt(Instant::now());
    assert_eq!(select(&mut cache).joined(), "★11");
    assert!(matches!(cache.unwrap().state, SelectedMemberships::Loaded(_)));
}

#[test]
fn select_memberships_use_the_sha256_of_an_unowned_table_folder_row() {
    let data = ProfileTestDir::new();
    let mut boot = boot_with_source(&data);
    store_table(&mut boot, &[(0xab, "11"), (0xcd, "11")]);
    // A table folder also reads rows from older importers that did not normalize hashes.
    boot.library_db
        .conn()
        .execute(
            "UPDATE difficulty_table_entries SET sha256 = ?1 WHERE sha256 = ?2",
            rusqlite::params![format!("\u{3000}{}\t", "AB".repeat(32)), "ab".repeat(32)],
        )
        .unwrap();
    let rows = crate::screens::select_model::load_select_items_in_table_level(
        &boot.library_db,
        &boot.score_db,
        SOURCE_URL,
        "11",
        crate::ln_policy::LnPolicySetting::AutoLn,
    )
    .unwrap();
    assert_eq!(rows.len(), 2);
    let row = rows.iter().find(|row| matches!(row, SelectItem::Chart(chart) if chart.score_sha256() == Some([0xab; 32]))).unwrap();
    assert!(
        matches!(row, SelectItem::Chart(chart) if !chart.in_library() && chart.score_md5().is_none())
    );

    // A table refresh normalizes the stored hash. Select still holds the row built before it.
    store_table(&mut boot, &[(0xab, "11"), (0xcd, "11")]);
    assert_eq!(select_memberships(&boot, &mut None, Some(row)).joined(), "★11");
}

#[test]
fn decide_and_result_exclude_courses_and_play_freezes_each_stages_memberships() {
    let data = ProfileTestDir::new();
    let mut boot = boot_with_source(&data);
    store_table(&mut boot, &[(1, "11"), (2, "EX")]);
    let first = ChartTableHashes { sha256: Some([1; 32]), md5: Some([0; 16]) };
    let second = ChartTableHashes { sha256: Some([2; 32]), md5: Some([0; 16]) };
    assert_eq!(decide_memberships(&boot, first, false).joined(), "★11");
    assert!(decide_memberships(&boot, first, true).entries().is_empty());
    assert!(decide_memberships(&boot, ChartTableHashes::default(), false).entries().is_empty());

    let stage = PlayDifficultyTables::capture(&boot, first, 0);
    store_table(&mut boot, &[(1, "12"), (2, "EX")]);
    assert_eq!(stage.memberships.joined(), "★11");
    assert_eq!(stage.for_result(first, false).joined(), "★11");
    assert!(stage.for_result(first, true).entries().is_empty());
    assert!(stage.for_result(second, false).entries().is_empty());

    let stage = PlayDifficultyTables::capture(&boot, second, 0);
    assert_eq!(stage.memberships.joined(), "★EX");
    assert!(stage.for_result(second, true).entries().is_empty());
    assert_eq!(decide_memberships(&boot, first, false).joined(), "★12");
}

#[test]
fn play_memberships_reload_after_a_table_refetch_or_account_and_source_changes() {
    let data = ProfileTestDir::new();
    let mut boot = boot_with_source(&data);
    store_table(&mut boot, &[(1, "11")]);
    let chart = ChartTableHashes { sha256: Some([1; 32]), md5: Some([0; 16]) };
    let other = ChartTableHashes { sha256: Some([2; 32]), md5: Some([0; 16]) };
    let stage = PlayDifficultyTables::capture(&boot, chart, 0);
    assert_eq!(stage.memberships.joined(), "★11");
    assert!(stage.is_current(&boot, chart, 0));
    assert!(!stage.is_current(&boot, other, 0));

    // Replaying the same chart after the table was fetched again must not reuse the old level.
    store_table(&mut boot, &[(1, "12")]);
    assert!(!stage.is_current(&boot, chart, 1));
    let stage = PlayDifficultyTables::capture(&boot, chart, 1);
    assert_eq!(stage.memberships.joined(), "★12");
    assert!(stage.is_current(&boot, chart, 1));

    boot.app_config.tables.sources[0].enabled = false;
    assert!(!stage.is_current(&boot, chart, 1));
    assert!(PlayDifficultyTables::capture(&boot, chart, 1).memberships.entries().is_empty());
    boot.app_config.tables.sources[0].enabled = true;
    assert!(stage.is_current(&boot, chart, 1));

    // Switching the IR account changes which account tables the lookup may return.
    use crate::config::profile_config::{IrConfig, IrProviderConfig, IrProviderRoleConfig};
    let ir = |account: &str| IrConfig {
        primary_provider: "rian-ir".into(),
        providers: vec![IrProviderConfig {
            provider: "rian-ir".into(),
            provider_key: "rian-ir".into(),
            base_url: "https://example.invalid/ir/".into(),
            enabled: true,
            account_display_name: account.into(),
            account_id: account.into(),
            send_policy: Default::default(),
            role: IrProviderRoleConfig::Primary,
            last_login_at: Some(1),
            last_success_at: None,
        }],
        ..Default::default()
    };
    boot.profile_config.ir = ir("first");
    let stage = PlayDifficultyTables::capture(&boot, chart, 1);
    assert!(stage.is_current(&boot, chart, 1));
    boot.profile_config.ir = ir("second");
    assert!(RianTableIdentity::from_ir_config(&boot.profile_config.ir).is_some());
    assert!(!stage.is_current(&boot, chart, 1));
}
