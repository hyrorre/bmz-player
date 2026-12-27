//! Partial scans (F5 on a folder) below a configured library root.
//!
//! A configured ancestor root must not keep registrations that the partial scan
//! proved missing, while every scope the partial scan did not verify stays intact.

use std::io::Write;

use rusqlite::Connection;

use super::*;
use crate::storage::common::configure_connection;
use crate::storage::library_db::{LibraryDatabase, PruneRequest, library_path_key};
use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

fn config() -> ScanConfig {
    ScanConfig {
        follow_symlinks: true,
        use_everything: false,
        auto_rescan_on_startup: false,
        rescan_missing_files: true,
    }
}

fn temp() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("bmz-partial-scan-").tempdir().unwrap()
}

fn chart_text(title: &str) -> String {
    format!("#TITLE {title}\n#BPM 120\n#00011:01\n")
}

fn chart(path: &Path, title: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = std::fs::File::create(path).unwrap();
    file.write_all(chart_text(title).as_bytes()).unwrap();
}

#[test]
fn rescans_reuse_second_precision_and_refresh_old_development_metadata() {
    use std::time::{Duration, UNIX_EPOCH};
    let root = temp();
    let path = root.path().join("chart.bms");
    let roots = [entry(root.path(), true)];
    let mut library = db();
    let write = |title, seconds, nanos| {
        chart(&path, title);
        let time = UNIX_EPOCH + Duration::new(seconds, nanos);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
    };
    let scan = |db: &mut LibraryDatabase| {
        scan_song_roots(db, &roots, &config(), 1, false).unwrap().summary
    };
    write("Alpha", 1_700_000_000, 100_000_000);
    assert_eq!(scan(&mut library).imported, 1);
    let fingerprint = library.chart_file_fingerprint(&path).unwrap().unwrap();
    assert_eq!(
        (fingerprint.import_version, fingerprint.modified_at),
        (CHART_IMPORT_VERSION, 1_700_000_000)
    );

    write("Bravo", 1_700_000_000, 900_000_000);
    assert_eq!(scan(&mut library).skipped, 1);
    library
        .conn()
        .execute_batch(
            "UPDATE charts SET import_version = 14;
             UPDATE chart_files SET modified_at = 1700000000100000000;",
        )
        .unwrap();
    // Development timestamps still represent v13 metadata, including stale previews.
    assert_eq!(scan(&mut library).imported, 1);
    assert_eq!(scan(&mut library).skipped, 1);
    write("Bravo", 1_700_000_001, 0);
    assert_eq!(scan(&mut library).imported, 1);
    write("Longer", 1_700_000_001, 0);
    assert_eq!(scan(&mut library).imported, 1);
}

#[test]
fn everything_and_native_timestamps_agree_to_one_second() {
    use crate::storage::common::{chart_filetime_seconds, chart_mtime_seconds};
    use std::time::{Duration, UNIX_EPOCH};
    let epoch = 116_444_736_000_000_000;
    for ticks in [-1_i32, 0, 1, 9_999_999, 10_000_000] {
        let delta = Duration::from_nanos(u64::from(ticks.unsigned_abs()) * 100);
        let time = if ticks < 0 { UNIX_EPOCH - delta } else { UNIX_EPOCH + delta };
        assert_eq!(
            chart_filetime_seconds(u64::try_from(epoch + i64::from(ticks)).unwrap()),
            chart_mtime_seconds(Some(time))
        );
    }
}

fn write_zip(path: &Path, entries: &[(&str, &str)]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut writer = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, text) in entries {
        writer.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
}

fn write_7z(path: &Path, entries: &[(&str, &str)]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut writer = sevenz_rust2::ArchiveWriter::create(path).unwrap();
    let metadata =
        entries.iter().map(|(name, _)| sevenz_rust2::ArchiveEntry::new_file(name)).collect();
    let sources = entries
        .iter()
        .map(|(_, text)| sevenz_rust2::SourceReader::new(std::io::Cursor::new(text.as_bytes())))
        .collect();
    writer.push_archive_entries(metadata, sources).unwrap();
    writer.finish().unwrap();
}

#[test]
fn multi_folder_archives_register_deep_charts_and_browse_only_to_song_folders() {
    use crate::screens::select_model::reachable_chart_folders;

    let titles = [chart_text("First"), chart_text("Hidden"), chart_text("Deep")];
    let entries = [
        ("group_a/song/chart.bms", titles[0].as_str()),
        ("group_a/song/sabun/chart.bms", titles[1].as_str()),
        ("group_b/subgroup/song/chart.bms", titles[2].as_str()),
    ];
    for name in ["pack.zip", "pack.7z"] {
        let root = temp();
        let archive = root.path().join(name);
        if name.ends_with(".zip") {
            write_zip(&archive, &entries);
        } else {
            write_7z(&archive, &entries);
        }
        let mut library = db();
        // Non-recursive applies to the filesystem, not directories inside an archive.
        configure_and_scan(&mut library, &[entry(root.path(), false)]);
        assert_eq!(registered(&library, root.path()).len(), 3);
        let folder = format!("{}!", library_path_key(&archive));
        let mut reachable = reachable_chart_folders(&library, &folder).unwrap();
        reachable.sort();
        assert_eq!(
            reachable,
            [format!("{folder}/group_a/song"), format!("{folder}/group_b/subgroup/song")]
        );
        let chart = crate::song_archive::read_chart(
            &archive,
            "group_b/subgroup/song/chart.bms",
            &Default::default(),
        )
        .unwrap();
        assert_eq!(chart.bytes, titles[2].as_bytes());
    }
}

#[test]
fn rescan_prunes_charts_below_a_song_folder_and_restores_them_when_it_opens() {
    let base = temp();
    let root = base.path();
    let group = root.join("group");
    let song = group.join("song");
    let target = entry(&group, true);
    let direct = song.join("main.bms");
    let nested = song.join("sabun/b.bms");
    let archive = song.join("sabun.zip");
    chart(&nested, "Nested");
    write_zip(&archive, &[("c.bms", &chart_text("Archive"))]);
    chart(&group.join("sibling/d.bms"), "Sibling");
    let mut db = db();
    configure_and_scan(&mut db, &[entry(root, true)]);
    assert_eq!(registered(&db, root).len(), 3);

    chart(&direct, "Main");
    // The enclosing configured root must not keep an intentionally omitted entry.
    let report = partial_scan(&mut db, target.clone(), 2);
    assert_eq!(report.summary.removed_files, 2);
    assert_eq!(registered(&db, root), ["group/sibling/d.bms", "group/song/main.bms"]);
    assert!(nested.is_file());
    assert!(archive.is_file());
    assert_consistent(&db);

    std::fs::remove_file(direct).unwrap();
    let report = partial_scan(&mut db, target, 3);
    assert_eq!(report.summary.imported, 2);
    assert_eq!(report.summary.removed_files, 1);
    assert_eq!(
        registered(&db, root),
        ["group/sibling/d.bms", "group/song/sabun.zip!/c.bms", "group/song/sabun/b.bms"]
    );
    assert_consistent(&db);
}

#[test]
fn indexed_prune_checks_the_filesystem_before_removing_charts_below_a_song_folder() {
    let base = temp();
    let root = base.path();
    let mut db = db();
    chart(&root.join("song/sabun/a.bms"), "Nested");
    write_zip(&root.join("song/pack.zip"), &[("a.bms", &chart_text("Archive"))]);
    chart(&root.join("sibling/a.bms"), "Sibling");
    configure_and_scan(&mut db, &[entry(root, true)]);
    let request = PruneRequest {
        root,
        recursive: true,
        omission_proves_absence: false,
        protected_roots: &[],
    };
    let mut index = db.chart_paths_not_discovered(&HashSet::new(), Some(root)).unwrap();
    assert_eq!(db.prune_missing_chart_files(&mut index, &request, &HashSet::new()).unwrap(), 0);
    chart(&root.join("song/main.bms"), "Main");
    assert_eq!(db.prune_missing_chart_files(&mut index, &request, &HashSet::new()).unwrap(), 2);
    assert_eq!(registered(&db, root), ["sibling/a.bms"]);
    assert_consistent(&db);
}

fn db() -> LibraryDatabase {
    let mut conn = Connection::open_in_memory().unwrap();
    configure_connection(&conn).unwrap();
    run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();
    LibraryDatabase::from_connection(conn)
}

fn seed_missing_files(db: &LibraryDatabase, id: i64, dir: &Path, n: usize) {
    db.conn().execute(
        "WITH RECURSIVE numbers(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM numbers WHERE i<?3)
         INSERT INTO chart_files(root_id,path,file_size,modified_at,md5,sha256,scanned_at,parse_status)
         SELECT ?1,?2||'/'||i||'.bms',1,1,'','',1,'Failed' FROM numbers",
        rusqlite::params![id, library_path_key(dir), n]).unwrap();
}

#[test]
fn cleanup_api_reports_holds_and_only_allows_verified_merge_paths() {
    let dir = temp();
    let root = entry(dir.path(), true);
    let mut db = db();
    let id = db.upsert_root(dir.path(), true, true).unwrap();
    seed_missing_files(&db, id, dir.path(), REMOVAL_CONFIRMATION_LIMIT);
    let report = scan_song_roots(&mut db, &[root], &config(), 1, false).unwrap();
    assert_eq!(report.pending_removal_count(), REMOVAL_CONFIRMATION_LIMIT);
    assert_eq!(report.summary.removed_files, 0);
    let error = db.reconcile_configured_song_roots(&[]).unwrap_err();
    assert!(error.to_string().contains("retained pending confirmation"));
    let prune = |db: &mut LibraryDatabase, moved: &HashSet<String>| {
        let mut index = db.chart_paths_not_discovered(&HashSet::new(), Some(dir.path())).unwrap();
        db.prune_missing_chart_files(
            &mut index,
            &PruneRequest {
                root: dir.path(),
                recursive: true,
                omission_proves_absence: false,
                protected_roots: &[],
            },
            moved,
        )
    };
    let mut moved: HashSet<_> = report.removals.into_values().collect();
    let one = library_path_key(&dir.path().join("1.bms"));
    assert!(moved.remove(&one));
    assert!(
        prune(&mut db, &moved).unwrap_err().to_string().contains("retained pending confirmation")
    );
    assert_eq!(count(&db, "SELECT count(*) FROM chart_files"), REMOVAL_CONFIRMATION_LIMIT as i64);
    moved.insert(one);
    assert_eq!(prune(&mut db, &moved).unwrap(), REMOVAL_CONFIRMATION_LIMIT);
    assert_eq!(count(&db, "SELECT count(*) FROM chart_files"), 0);
}

#[test]
fn stale_cleanup_reports_the_same_error_for_missing_and_changed_registrations() {
    let mut db = db();
    let dir = temp();
    chart(&dir.path().join("one.bms"), "One");
    configure_and_scan(&mut db, &[entry(dir.path(), true)]);
    let id: i64 = db.conn().query_row("SELECT id FROM chart_files", [], |row| row.get(0)).unwrap();
    for candidate in [id, id + 1] {
        let mut report = ScanReport::default();
        report.removals.insert(candidate, "other.bms".into());
        let error = db.finish_song_scan(&mut report, None, None).unwrap_err();
        assert!(error.to_string().contains("registration changed during scan"));
    }
    assert_eq!(count(&db, "SELECT count(*) FROM chart_files"), 1);
}

#[test]
fn mass_removal_combines_missing_and_out_of_scope_and_requires_exact_rescan() {
    let dir = temp();
    let root = entry(dir.path(), true);
    let mut db = db();
    db.set_configured_song_roots(std::slice::from_ref(&root)).unwrap();
    let id = db.upsert_root(dir.path(), true, true).unwrap();
    seed_missing_files(&db, id, dir.path(), REMOVAL_CONFIRMATION_LIMIT / 2);
    seed_missing_files(&db, id, &dir.path().with_extension("old"), REMOVAL_CONFIRMATION_LIMIT / 2);
    let scan = |db: &mut LibraryDatabase, approved| {
        let roots = std::slice::from_ref(&root);
        let mut report =
            scan_before_cleanup(db, roots, &config(), 2, false, &Default::default(), |_| {})
                .unwrap();
        assert_eq!(report.removals.len(), REMOVAL_CONFIRMATION_LIMIT / 2);
        db.finish_song_scan(&mut report, Some(roots), approved).unwrap();
        report
    };
    let held = scan(&mut db, None);
    assert_eq!(held.summary.removed_files, 0);
    assert_eq!(held.removals.len(), REMOVAL_CONFIRMATION_LIMIT);
    assert_eq!(count(&db, "SELECT count(*) FROM chart_files"), REMOVAL_CONFIRMATION_LIMIT as i64);
    db.conn().execute("UPDATE chart_files SET path=path||'.bms' WHERE id=1", []).unwrap();
    let changed = scan(&mut db, Some(&held.removals));
    assert_eq!(changed.summary.removed_files, 0);
    assert_ne!(changed.removals, held.removals);
    let mut smaller = ScanReport { removals: changed.removals.clone(), ..Default::default() };
    smaller.removals.pop_last();
    db.finish_song_scan(&mut smaller, None, Some(&Default::default())).unwrap();
    assert_eq!(smaller.summary.removed_files, 0);
    assert_eq!(smaller.removals.len(), REMOVAL_CONFIRMATION_LIMIT - 1);
    db.set_configured_song_roots(&[]).unwrap();
    let mut stale = changed.clone();
    assert!(
        db.finish_song_scan(&mut stale, Some(std::slice::from_ref(&root)), Some(&changed.removals))
            .is_err()
    );
    assert_eq!(count(&db, "SELECT count(*) FROM chart_files"), REMOVAL_CONFIRMATION_LIMIT as i64);
    assert_eq!(db.configured_song_roots().unwrap(), Some(vec![]));
    db.set_configured_song_roots(std::slice::from_ref(&root)).unwrap();
    let accepted = scan(&mut db, Some(&changed.removals));
    assert_eq!(accepted.summary.removed_files, REMOVAL_CONFIRMATION_LIMIT);
    assert!(accepted.removals.is_empty());
    assert_eq!(count(&db, "SELECT count(*) FROM chart_files"), 0);
}

fn entry(path: &Path, recursive: bool) -> PathEntry {
    PathEntry {
        path: path.to_string_lossy().into_owned(),
        enabled: true,
        recursive,
        disable_ir: false,
    }
}

/// Configure `roots` as the library and run the full scan the settings screen runs.
fn configure_and_scan(db: &mut LibraryDatabase, roots: &[PathEntry]) {
    db.set_configured_song_roots(roots).unwrap();
    let report = scan_song_roots(db, roots, &config(), 1, false).unwrap();
    assert!(report.discovery_issues.is_empty(), "{:?}", report.discovery_issues);
}

/// The select screen's F5: scan one folder, then remember it as a partial scope.
fn partial_scan(db: &mut LibraryDatabase, target: PathEntry, scanned_at: i64) -> ScanReport {
    let report =
        scan_song_roots(db, std::slice::from_ref(&target), &config(), scanned_at, false).unwrap();
    db.register_partial_song_roots(&[target]).unwrap();
    report
}

/// Registered paths relative to `root`, sorted, with `/` separators.
fn registered(db: &LibraryDatabase, root: &Path) -> Vec<String> {
    let mut stmt = db.conn().prepare("SELECT path FROM chart_files ORDER BY path").unwrap();
    let prefix = format!("{}/", library_path_key(root));
    stmt.query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|path| path.unwrap().strip_prefix(&prefix).unwrap().to_string())
        .collect()
}

fn count(db: &LibraryDatabase, sql: &str) -> i64 {
    db.conn().query_row(sql, [], |row| row.get(0)).unwrap()
}

/// Links, charts and warnings never outlive the file registrations they belong to.
fn assert_consistent(db: &LibraryDatabase) {
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM chart_file_links
             WHERE chart_file_id NOT IN (SELECT id FROM chart_files)
                OR chart_id NOT IN (SELECT id FROM charts)"
        ),
        0
    );
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM charts WHERE id NOT IN (SELECT chart_id FROM chart_file_links)"
        ),
        0
    );
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM chart_import_warnings
             WHERE chart_file_id NOT IN (SELECT id FROM chart_files)"
        ),
        0
    );
}

fn last_scan_at(db: &LibraryDatabase, root: &Path) -> Option<i64> {
    db.conn()
        .query_row(
            "SELECT last_scan_at FROM roots WHERE path = ?1",
            [library_path_key(root)],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn qwilight_migration_refreshes_unchanged_loose_and_archived_charts_once() {
    let root = temp();
    let loose = root.path().join("loose");
    std::fs::create_dir(&loose).unwrap();
    for (mode, hold, adjacent) in [("4K", 14, 15), ("6K", 15, 18), ("8K", 11, 16)] {
        let text = format!(
            "#TITLE {mode}\n#{mode}\n#BPM 120\n#LNMODE 1\n#LNOBJ ZZ\n\
             #WAV01 key.wav\n#000{hold}:01ZZ\n#000{adjacent}:0101\n"
        );
        if mode == "8K" {
            write_zip(&root.path().join("pack.zip"), &[("8K.bms", &text)]);
        } else {
            std::fs::write(loose.join(format!("{mode}.bms")), text).unwrap();
        }
    }
    std::fs::write(loose.join("7K.bms"), "#TITLE 7K\n#BPM 120\n#00019:01\n").unwrap();
    let roots = [entry(root.path(), true)];
    let mut db = db();
    configure_and_scan(&mut db, &roots);
    let rescan = |db: &mut LibraryDatabase| {
        scan_song_roots(db, &roots, &config(), 2, false).unwrap().summary
    };
    // Simulate the stale totals from the previous importer, without touching the files.
    db.conn().execute("UPDATE charts SET total_notes = 2 WHERE mode <> '7K'", []).unwrap();
    db.conn().pragma_update(None, "user_version", 51).unwrap();
    assert_eq!(rescan(&mut db).skipped, 4);
    db.conn().execute("ALTER TABLE charts DROP COLUMN lr2_dsc", []).unwrap();
    run_migrations(db.conn_mut(), LIBRARY_MIGRATIONS).unwrap();
    let report = rescan(&mut db);
    assert_eq!((report.imported, report.skipped), (3, 1));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM charts WHERE total_notes = 3"), 3);
    assert_eq!(rescan(&mut db).skipped, 4);
}

#[test]
fn keyboard_files_and_unchanged_archives_reimport_only_after_failure_invalidation() {
    use crate::screens::play_session::load_source_chart_for_chart;
    use bmz_core::lane::KeyMode;
    for mode in [KeyMode::K24, KeyMode::K48] {
        for format in ["loose", "zip", "7z"] {
            let root = temp();
            let hint = if mode.is_double() { "keyboard-24k-double" } else { "keyboard-24k" };
            let data = format!(
                "\u{feff}{}",
                serde_json::json!({
                    "version":"1.0.0","info":{"title":"Keys","artist":"T","genre":"T","level":1,
                        "init_bpm":120,"resolution":240,"mode_hint":hint,"judge_rank":2},
                    "sound_channels":[{"name":"key.wav","notes":[
                        {"x":1,"y":240,"l":0,"c":false},
                        {"x":mode.lane_count(),"y":480,"l":0,"c":false}
                    ]}]
                })
            );
            let entries = [("song/chart.bmson", data.as_str())];
            match format {
                "loose" => std::fs::write(root.path().join("keys.bmson"), &data).unwrap(),
                "zip" => write_zip(&root.path().join("pack.zip"), &entries),
                _ => write_7z(&root.path().join("pack.7z"), &entries),
            }
            let roots = [entry(root.path(), true)];
            let mut db = db();
            configure_and_scan(&mut db, &roots);
            let rescan = |db: &mut LibraryDatabase| {
                scan_song_roots(db, &roots, &config(), 2, false).unwrap().summary
            };
            let first = rescan(&mut db);
            assert_eq!((first.imported, first.skipped), (0, 1));
            // This is the state of a failed, unchanged entry after migration.
            db.conn()
                .execute(
                    "UPDATE chart_files SET parse_status = 'Failed', failed_import_version = -1",
                    [],
                )
                .unwrap();
            let retried = rescan(&mut db);
            assert_eq!((retried.imported, retried.failed), (1, 0), "{mode:?} {format}");
            assert_eq!(rescan(&mut db).skipped, 1);
            assert_eq!(
                count(&db, "SELECT COUNT(*) FROM chart_files WHERE parse_status = 'Parsed'"),
                1
            );
            let id = db
                .conn()
                .query_row(
                    "SELECT id FROM charts WHERE mode = ?1 AND total_notes = 2",
                    [mode.as_str()],
                    |r| r.get(0),
                )
                .unwrap();
            let analysis = db.chart_analysis_by_chart_id(id).unwrap().unwrap();
            assert_eq!(analysis.lane_notes.len(), mode.pattern_len());
            assert_eq!(analysis.scratch_notes, 1);
            let imported = load_source_chart_for_chart(&db, id, None).unwrap();
            assert_eq!(
                imported.identity.file_sha256,
                bmz_chart::hash::compute_chart_identity(data.as_bytes()).file_sha256
            );
            assert_eq!(imported.source_key_mode().raw(), mode);
            assert_eq!(imported.notes_for_lane(*mode.active_lanes().last().unwrap()).len(), 1);
            assert_consistent(&db);
        }
    }
}

#[test]
fn partial_and_full_scans_reuse_unchanged_loose_and_archived_files() {
    let base = temp();
    let child = base.path().join("child");
    chart(&child.join("song/a.bms"), "First");
    write_zip(&child.join("set.zip"), &[("inside.bms", &chart_text("Archive"))]);
    let mut db = db();
    let roots = [entry(base.path(), true)];
    configure_and_scan(&mut db, &roots);
    // Refresh old archive previews once, then resume skipping unchanged charts.
    db.conn().execute("UPDATE song_archive_scans SET import_version = 14", []).unwrap();
    let report = partial_scan(&mut db, entry(&child, true), 2);
    assert_eq!((report.summary.imported, report.summary.skipped), (1, 1));
    let report = partial_scan(&mut db, entry(&child, true), 2);
    assert_eq!((report.summary.imported, report.summary.skipped), (0, 2));

    chart(&child.join("song/a.bms"), "Changed size");
    let report = partial_scan(&mut db, entry(&child, true), 3);
    assert_eq!((report.summary.imported, report.summary.skipped), (1, 1));
    let report = scan_song_roots(&mut db, &roots, &config(), 4, false).unwrap();
    assert_eq!((report.summary.imported, report.summary.skipped), (0, 2));
    // Standalone imports still need adoption by their first scanned root.
    db.conn().execute("UPDATE chart_files SET root_id = NULL", []).unwrap();
    let report = scan_song_roots(&mut db, &roots, &config(), 5, false).unwrap();
    assert_eq!((report.summary.imported, report.summary.skipped), (2, 0));
    let report = scan_song_roots(&mut db, &roots, &config(), 6, true).unwrap();
    assert_eq!((report.summary.imported, report.summary.skipped), (2, 0));
    assert_consistent(&db);
}

/// Issue #69: F5 on `BMS/INSANE2` while `BMS` is the configured library root.
#[test]
fn partial_scan_below_configured_root_prunes_deleted_charts() {
    let base = temp();
    let bms = base.path().join("BMS");
    let insane2 = bms.join("INSANE2");
    chart(&bms.join("INSANE1/song_X/x.bms"), "X");
    chart(&bms.join("INSANE1/song_Y/y.bms"), "Y");
    chart(&insane2.join("song_A/a.bms"), "A");
    chart(&insane2.join("song_A/a.bme"), "A another");
    chart(&insane2.join("song_B/b.bms"), "B");
    chart(&insane2.join("song_B/b.bme"), "B another");
    chart(&insane2.join("song_B/b.bml"), "B long");
    chart(&insane2.join("song_B/b.pms"), "B pop");
    chart(&insane2.join("song_D/d.bms"), "D");
    write_zip(&insane2.join("song_C.zip"), &[("song_C/c.bms", &chart_text("C"))]);
    chart(&bms.join("EVENT/song_E/e.bms"), "E");
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM chart_files"), 11);

    std::fs::remove_dir_all(insane2.join("song_B")).unwrap();
    std::fs::remove_file(insane2.join("song_C.zip")).unwrap();
    std::fs::remove_file(insane2.join("song_D/d.bms")).unwrap();
    // Outside the partial scan: it must wait for a scan that covers it.
    std::fs::remove_file(bms.join("INSANE1/song_Y/y.bms")).unwrap();

    let report = partial_scan(&mut db, entry(&insane2, true), 2);

    assert_eq!(report.summary.removed_files, 6);
    assert_eq!(
        registered(&db, &bms),
        [
            "EVENT/song_E/e.bms",
            "INSANE1/song_X/x.bms",
            "INSANE1/song_Y/y.bms",
            "INSANE2/song_A/a.bme",
            "INSANE2/song_A/a.bms",
        ]
    );
    assert_eq!(count(&db, "SELECT COUNT(*) FROM charts"), 5);
    assert_consistent(&db);
    assert_eq!(last_scan_at(&db, &insane2), Some(2));

    // The full library scan still removes what the partial scan could not verify.
    let report = scan_song_roots(&mut db, &[entry(&bms, true)], &config(), 3, false).unwrap();
    assert_eq!(report.summary.removed_files, 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM chart_files"), 4);
    assert_consistent(&db);
}

/// Issue #69 as a full re-parse of one folder: with `force`, every remaining chart is
/// imported again alongside the pruning. (F5 now runs the same scan without `force`.)
#[test]
fn forced_partial_scan_below_configured_root_prunes_deleted_charts() {
    let base = temp();
    let bms = base.path().join("BMS");
    let insane2 = bms.join("INSANE2");
    chart(&bms.join("INSANE1/song_X/x.bms"), "X");
    chart(&insane2.join("song_A/a.bms"), "A");
    chart(&insane2.join("song_A/a.bme"), "A another");
    chart(&insane2.join("song_B/b.bms"), "B");
    write_zip(&insane2.join("song_C.zip"), &[("song_C/c.bms", &chart_text("C"))]);
    write_zip(&insane2.join("song_K.zip"), &[("song_K/k.bms", &chart_text("K"))]);
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);
    let chart_ids = |db: &LibraryDatabase| -> Vec<(String, i64)> {
        let mut stmt = db
            .conn()
            .prepare(
                "SELECT chart_files.path, chart_file_links.chart_id FROM chart_files
                 JOIN chart_file_links ON chart_file_links.chart_file_id = chart_files.id
                 ORDER BY chart_files.path",
            )
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let before = chart_ids(&db);

    std::fs::remove_dir_all(insane2.join("song_B")).unwrap();
    std::fs::remove_file(insane2.join("song_C.zip")).unwrap();
    let target = entry(&insane2, true);
    let report =
        scan_song_roots(&mut db, std::slice::from_ref(&target), &config(), 2, true).unwrap();
    db.register_partial_song_roots(&[target]).unwrap();

    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(report.summary.imported, 3);
    assert_eq!(report.summary.skipped, 0);
    assert_eq!(report.summary.removed_files, 2);
    assert_eq!(
        registered(&db, &bms),
        [
            "INSANE1/song_X/x.bms",
            "INSANE2/song_A/a.bme",
            "INSANE2/song_A/a.bms",
            "INSANE2/song_K.zip!/song_K/k.bms",
        ]
    );
    // Re-imported charts keep their rows, so scores and favorites keep their target.
    let expected: Vec<_> = before
        .into_iter()
        .filter(|(path, _)| !path.contains("/song_B/") && !path.contains("/song_C.zip!"))
        .collect();
    assert_eq!(chart_ids(&db), expected);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM charts"), 4);
    assert_consistent(&db);
    assert_eq!(last_scan_at(&db, &insane2), Some(2));
}

#[test]
fn partial_scan_prunes_deleted_song_folder_with_several_charts() {
    let base = temp();
    let bms = base.path().join("BMS");
    let insane2 = bms.join("INSANE2");
    for name in ["7key.bms", "14key.bme", "ln.bml", "pop.pms"] {
        chart(&insane2.join("pack/song_B").join(name), name);
    }
    chart(&insane2.join("pack/song_A/a.bms"), "A");
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);

    std::fs::remove_dir_all(insane2.join("pack/song_B")).unwrap();
    // A deeper subfolder than the deleted song, not the configured root, is scanned.
    let report = partial_scan(&mut db, entry(&insane2.join("pack"), true), 2);

    assert_eq!(report.summary.removed_files, 4);
    assert_eq!(registered(&db, &bms), ["INSANE2/pack/song_A/a.bms"]);
    assert_consistent(&db);
}

#[test]
fn partial_scan_prunes_charts_replaced_by_encrypted_documents_only_after_scan() {
    use zip::unstable::write::FileOptionsExt;

    let base = temp();
    let root = base.path();
    let folder = root.join("songs");
    let pack = folder.join("pack.zip");
    write_zip(&pack, &[("song.bms", &chart_text("Old"))]);
    let mut db = db();
    configure_and_scan(&mut db, &[entry(root, true)]);
    assert_eq!(registered(&db, root), ["songs/pack.zip!/song.bms"]);

    let mut writer = zip::ZipWriter::new(std::fs::File::create(&pack).unwrap());
    let options =
        zip::write::SimpleFileOptions::default().with_deprecated_encryption(b"fixture").unwrap();
    writer.start_file("secret.txt", options).unwrap();
    writer.write_all(b"Document").unwrap();
    drop(writer.finish().unwrap());

    let request = PruneRequest {
        root,
        recursive: true,
        omission_proves_absence: false,
        protected_roots: &[],
    };
    let mut index = db.chart_paths_not_discovered(&HashSet::new(), Some(root)).unwrap();
    assert_eq!(db.prune_missing_chart_files(&mut index, &request, &HashSet::new()).unwrap(), 0);

    let report = partial_scan(&mut db, entry(&folder, true), 2);
    assert!(report.failures.is_empty());
    assert!(report.discovery_issues.is_empty());
    assert_eq!(report.summary.removed_files, 1);
    assert!(registered(&db, root).is_empty());
    assert_consistent(&db);
}

#[test]
fn partial_scan_prunes_deleted_and_changed_archives() {
    let base = temp();
    let bms = base.path().join("BMS");
    let insane2 = bms.join("INSANE2");
    write_zip(
        &insane2.join("kept.zip"),
        &[("song/a.bms", &chart_text("A")), ("song/b.bms", &chart_text("B"))],
    );
    write_zip(&insane2.join("gone.zip"), &[("song/c.bms", &chart_text("C"))]);
    write_7z(&insane2.join("gone.7z"), &[("song/d.bms", &chart_text("D"))]);
    write_7z(&insane2.join("kept.7z"), &[("song/e.bms", &chart_text("E"))]);
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM chart_files"), 5);

    std::fs::remove_file(insane2.join("gone.zip")).unwrap();
    std::fs::remove_file(insane2.join("gone.7z")).unwrap();
    // One chart deleted from an archive that still exists, another updated.
    write_zip(&insane2.join("kept.zip"), &[("song/a.bms", &chart_text("A updated"))]);

    let report = partial_scan(&mut db, entry(&insane2, true), 2);

    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(report.summary.removed_files, 3);
    assert_eq!(
        registered(&db, &bms),
        ["INSANE2/kept.7z!/song/e.bms", "INSANE2/kept.zip!/song/a.bms"]
    );
    let titles: Vec<String> = {
        let mut stmt = db.conn().prepare("SELECT title FROM charts ORDER BY title").unwrap();
        stmt.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(titles, ["A updated", "E"]);
    assert_consistent(&db);
}

#[test]
fn partial_scan_keeps_chart_shared_with_a_file_outside_the_scan() {
    let base = temp();
    let bms = base.path().join("BMS");
    chart(&bms.join("INSANE1/dup/song.bms"), "Same");
    chart(&bms.join("INSANE2/dup/song.bms"), "Same");
    write_zip(&bms.join("INSANE2/dup.zip"), &[("song.bms", &chart_text("Same"))]);
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM chart_files"), 3);
    assert_eq!(count(&db, "SELECT COUNT(DISTINCT sha256) FROM chart_files"), 1);
    // Every file keeps its own chart row; remember the one the survivor links to.
    let survivor = library_path_key(&bms.join("INSANE1/dup/song.bms"));
    let linked = |db: &LibraryDatabase| -> (i64, String, String) {
        db.conn()
            .query_row(
                "SELECT charts.id, charts.sha256, chart_files.sha256 FROM charts
                 JOIN chart_file_links ON chart_file_links.chart_id = charts.id
                 JOIN chart_files ON chart_files.id = chart_file_links.chart_file_id
                 WHERE chart_files.path = ?1",
                [&survivor],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
    };
    let before = linked(&db);
    assert_eq!(before.1, before.2);
    // The survivor inherits the earliest "new song" date of the removed copies.
    db.conn()
        .execute("UPDATE chart_files SET first_seen_at = 5 WHERE path = ?1", [&survivor])
        .unwrap();

    std::fs::remove_dir_all(bms.join("INSANE2/dup")).unwrap();
    std::fs::remove_file(bms.join("INSANE2/dup.zip")).unwrap();
    let report = partial_scan(&mut db, entry(&bms.join("INSANE2"), true), 2);

    assert_eq!(report.summary.removed_files, 2);
    assert_eq!(registered(&db, &bms), ["INSANE1/dup/song.bms"]);
    // The chart row, its id and its hash survive through the remaining file.
    assert_eq!(linked(&db), before);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM charts"), 1);
    assert_eq!(count(&db, "SELECT first_seen_at FROM chart_files"), 1);
    assert_consistent(&db);
}

#[test]
fn shallow_partial_scan_keeps_descendants_it_did_not_read() {
    let base = temp();
    let bms = base.path().join("BMS");
    let insane2 = bms.join("INSANE2");
    chart(&insane2.join("song_B/nested.bms"), "Nested");
    write_zip(&insane2.join("song_C/nested.zip"), &[("n.bms", &chart_text("Nested zip"))]);
    write_zip(&insane2.join("direct.zip"), &[("a.bms", &chart_text("Direct zip"))]);
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);

    std::fs::remove_file(insane2.join("direct.zip")).unwrap();
    std::fs::remove_dir_all(insane2.join("song_B")).unwrap();
    let report = partial_scan(&mut db, entry(&insane2, false), 2);

    assert_eq!(report.summary.removed_files, 1);
    assert_eq!(
        registered(&db, &bms),
        ["INSANE2/song_B/nested.bms", "INSANE2/song_C/nested.zip!/n.bms"]
    );
    assert_consistent(&db);
}

#[test]
fn partial_scan_of_one_root_keeps_independent_and_nested_roots() {
    let base = temp();
    let first = base.path().join("first");
    let second = base.path().join("second");
    let nested = first.join("nested");
    chart(&first.join("a.bms"), "A");
    chart(&first.join("gone.bms"), "Gone");
    chart(&nested.join("n.bms"), "Nested");
    chart(&second.join("b.bms"), "B");
    chart(&second.join("gone.bms"), "Gone too");
    let mut db = db();
    // `nested` is configured on its own (non-recursive), inside `first`.
    configure_and_scan(
        &mut db,
        &[entry(&first, true), entry(&second, true), entry(&nested, false)],
    );

    std::fs::remove_file(first.join("gone.bms")).unwrap();
    std::fs::remove_file(nested.join("n.bms")).unwrap();
    std::fs::remove_file(second.join("gone.bms")).unwrap();
    let report = partial_scan(&mut db, entry(&first, true), 2);

    // A scan of `first` cannot speak for `second`, nor for the unscanned root
    // configured below it.
    assert_eq!(report.summary.removed_files, 1);
    assert_eq!(
        registered(&db, base.path()),
        ["first/a.bms", "first/nested/n.bms", "second/b.bms", "second/gone.bms"]
    );
    assert_consistent(&db);
}

#[test]
fn incomplete_partial_scan_keeps_unverified_registrations() {
    let base = temp();
    let bms = base.path().join("BMS");
    let insane2 = bms.join("INSANE2");
    chart(&insane2.join("song_A/a.bms"), "A");
    chart(&insane2.join("song_B/b.bms"), "B");
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);

    std::fs::remove_dir_all(insane2.join("song_B")).unwrap();
    // An archive that cannot be read makes discovery of INSANE2 incomplete.
    std::fs::write(insane2.join("broken.zip"), b"not an archive").unwrap();
    let report = partial_scan(&mut db, entry(&insane2, true), 2);

    assert!(!report.discovery_issues.is_empty());
    assert_eq!(report.summary.removed_files, 0);
    assert_eq!(registered(&db, &bms), ["INSANE2/song_A/a.bms", "INSANE2/song_B/b.bms"]);
    assert_eq!(last_scan_at(&db, &insane2), None);

    std::fs::remove_file(insane2.join("broken.zip")).unwrap();
    let report = partial_scan(&mut db, entry(&insane2, true), 3);
    assert_eq!(report.summary.removed_files, 1);
    assert_eq!(registered(&db, &bms), ["INSANE2/song_A/a.bms"]);
}

#[cfg(unix)]
#[test]
fn inaccessible_folder_in_partial_scan_keeps_unverified_registrations() {
    use std::os::unix::fs::PermissionsExt;
    // Root ignores permission bits, so the folder would stay readable.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipping: permission bits are not enforced for root");
        return;
    }
    let base = temp();
    let bms = base.path().join("BMS");
    let insane2 = bms.join("INSANE2");
    chart(&insane2.join("song_A/a.bms"), "A");
    chart(&insane2.join("song_B/b.bms"), "B");
    chart(&insane2.join("locked/c.bms"), "C");
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);

    std::fs::remove_dir_all(insane2.join("song_B")).unwrap();
    let locked = insane2.join("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = scan_song_roots(&mut db, &[entry(&insane2, true)], &config(), 2, false);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let report = result.unwrap();

    assert_eq!(report.summary.discovery_skipped, 1);
    assert_eq!(report.summary.removed_files, 0);
    assert_eq!(
        registered(&db, &bms),
        ["INSANE2/locked/c.bms", "INSANE2/song_A/a.bms", "INSANE2/song_B/b.bms"]
    );
}

#[test]
fn unreadable_partial_scan_target_keeps_registrations() {
    let base = temp();
    let bms = base.path().join("BMS");
    let insane2 = bms.join("INSANE2");
    chart(&insane2.join("song_A/a.bms"), "A");
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);

    std::fs::rename(&insane2, base.path().join("offline")).unwrap();
    let report = partial_scan(&mut db, entry(&insane2, true), 2);

    assert_eq!(report.summary.roots_unreadable, 1);
    assert_eq!(report.summary.removed_files, 0);
    assert_eq!(registered(&db, &bms), ["INSANE2/song_A/a.bms"]);
}

/// Dot-named charts are ordinary charts: discovered, kept while present, and pruned.
#[test]
fn partial_scan_treats_dot_named_charts_like_others() {
    let base = temp();
    let bms = base.path().join("BMS");
    let insane2 = bms.join("INSANE2");
    chart(&insane2.join(".hidden/song.bms"), "Hidden");
    chart(&insane2.join("song/.gone.bms"), "Hidden gone");
    write_zip(&insane2.join("pack.zip"), &[(".hidden/z.bms", &chart_text("Hidden zip"))]);
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM chart_files"), 3);

    std::fs::remove_file(insane2.join("song/.gone.bms")).unwrap();
    let report = partial_scan(&mut db, entry(&insane2, true), 2);

    assert_eq!(report.summary.files_seen, 2);
    assert_eq!(report.summary.removed_files, 1);
    assert_eq!(
        registered(&db, &bms),
        ["INSANE2/.hidden/song.bms", "INSANE2/pack.zip!/.hidden/z.bms"]
    );

    write_zip(&insane2.join("pack.zip"), &[]);
    let report = partial_scan(&mut db, entry(&insane2, true), 3);
    assert_eq!(report.summary.removed_files, 1);
    assert_eq!(registered(&db, &bms), ["INSANE2/.hidden/song.bms"]);
}

#[test]
fn archive_rewritten_during_partial_scan_keeps_registrations() {
    let base = temp();
    let bms = base.path().join("BMS");
    let insane2 = bms.join("INSANE2");
    let pack = insane2.join("pack.zip");
    let text = chart_text("Song");
    write_zip(&pack, &[("a.bms", &text), ("b.bms", &text)]);
    chart(&insane2.join("song_B/b.bms"), "B");
    let mut db = db();
    configure_and_scan(&mut db, &[entry(&bms, true)]);

    std::fs::remove_dir_all(insane2.join("song_B")).unwrap();
    write_zip(&pack, &[("a.bms", &text)]);
    let mut replaced = false;
    let target = entry(&insane2, true);
    let report = scan_song_roots_with_progress(
        &mut db,
        std::slice::from_ref(&target),
        &config(),
        2,
        false,
        |progress| {
            // After the archive was imported, before its generation is checked.
            if !replaced && progress.done == 1 && progress.total == 1 {
                write_zip(&pack, &[("a.bms", &text), ("b.bms", &text)]);
                replaced = true;
            }
        },
    )
    .unwrap();
    db.register_partial_song_roots(&[target]).unwrap();

    assert!(replaced);
    assert!(!report.failures.is_empty());
    assert_eq!(report.summary.removed_files, 0);
    assert_eq!(
        registered(&db, &bms),
        ["INSANE2/pack.zip!/a.bms", "INSANE2/pack.zip!/b.bms", "INSANE2/song_B/b.bms"]
    );
    assert_eq!(last_scan_at(&db, &insane2), None);
}

/// Windows spellings of the configured root and the scanned folder, checked
/// without touching the disk: the rows point at paths that do not exist.
#[test]
fn enclosing_root_spellings_do_not_block_pruning() {
    let base = temp();
    let source = base.path().join("source");
    for name in ["a", "b", "c", "d", "e", "f"] {
        chart(&source.join(format!("{name}.bms")), name);
    }
    let mut db = db();
    scan_song_roots(&mut db, &[entry(&source, true)], &config(), 1, false).unwrap();
    let drive = "C:/bmz-issue69-missing/BMS";
    for (name, path) in [
        ("a", r"\\?\C:\bmz-issue69-missing\BMS\INSANE2\song_B\a.bms".into()),
        ("b", format!("//?/{drive}/INSANE2/b.bms")),
        ("c", format!("{drive}/INSANE2/protected/c.bms")),
        ("d", format!("{drive}/INSANE2-old/d.bms")),
        ("e", "G:/bmz-issue69-missing/BMS/INSANE2/e.bms".into()),
        ("f", if cfg!(windows) { drive.to_lowercase() } else { drive.into() } + "/INSANE2/f.bms"),
    ] {
        db.conn()
            .execute(
                "UPDATE chart_files SET path = ?1 WHERE path = ?2",
                [path, library_path_key(&source.join(format!("{name}.bms")))],
            )
            .unwrap();
    }
    let protect = |path: &str, recursive| PathEntry {
        path: path.into(),
        enabled: true,
        recursive,
        disable_ir: false,
    };
    let mut protected_roots = vec![
        protect(r"C:\bmz-issue69-missing\BMS\", true),
        protect(r"\\?\C:\bmz-issue69-missing\BMS", true),
        // Non-recursive ancestors cover none of the scanned folder's charts.
        protect(r"C:\bmz-issue69-missing\BMS", false),
        protect(r"C:\bmz-issue69-missing", false),
    ];
    #[cfg(windows)]
    protected_roots.push(protect(r"c:\BMZ-ISSUE69-MISSING\bms", true));
    // A configured root below the scanned folder still owns its registrations.
    protected_roots.push(protect(r"C:\bmz-issue69-missing\BMS\INSANE2\protected", true));
    let discovered = HashSet::new();

    let scanned_root = Path::new(r"\\?\C:\bmz-issue69-missing\BMS\INSANE2");
    let mut index = db.chart_paths_not_discovered(&discovered, Some(scanned_root)).unwrap();
    let removed = db
        .prune_missing_chart_files(
            &mut index,
            &PruneRequest {
                root: scanned_root,
                recursive: true,
                omission_proves_absence: true,
                protected_roots: &protected_roots,
            },
            &HashSet::new(),
        )
        .unwrap();

    assert_eq!(removed, 3);
    let mut stmt = db.conn().prepare("SELECT path FROM chart_files ORDER BY path").unwrap();
    let paths: Vec<String> =
        stmt.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(
        paths,
        [
            format!("{drive}/INSANE2-old/d.bms"),
            format!("{drive}/INSANE2/protected/c.bms"),
            "G:/bmz-issue69-missing/BMS/INSANE2/e.bms".into()
        ]
    );
}

/// UNC shares resolve to `//server/share`, whichever way they are spelled.
#[cfg(not(windows))]
#[test]
fn enclosing_unc_root_does_not_block_pruning() {
    let base = temp();
    let source = base.path().join("source");
    chart(&source.join("a.bms"), "A");
    chart(&source.join("b.bms"), "B");
    let mut db = db();
    scan_song_roots(&mut db, &[entry(&source, true)], &config(), 1, false).unwrap();
    for (name, path) in [
        ("a", "//bmz-issue69/share/BMS/INSANE2/a.bms"),
        ("b", "//bmz-issue69/share/BMS/EVENT/b.bms"),
    ] {
        db.conn()
            .execute(
                "UPDATE chart_files SET path = ?1 WHERE path = ?2",
                [path.to_string(), library_path_key(&source.join(format!("{name}.bms")))],
            )
            .unwrap();
    }
    let protected_roots = [PathEntry {
        path: r"\\bmz-issue69\share\BMS".into(),
        enabled: true,
        recursive: true,
        disable_ir: false,
    }];
    let discovered = HashSet::new();

    let scanned_root = Path::new(r"\\?\UNC\bmz-issue69\share\BMS\INSANE2");
    let mut index = db.chart_paths_not_discovered(&discovered, Some(scanned_root)).unwrap();
    let removed = db
        .prune_missing_chart_files(
            &mut index,
            &PruneRequest {
                root: scanned_root,
                recursive: true,
                omission_proves_absence: true,
                protected_roots: &protected_roots,
            },
            &HashSet::new(),
        )
        .unwrap();

    assert_eq!(removed, 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM chart_files"), 1);
}

fn file_db(folder: &Path) -> (PathBuf, LibraryDatabase) {
    let path = folder.join("library.db");
    crate::storage::migration::migrate_library_db(&path).unwrap();
    let db = LibraryDatabase::open(&path).unwrap();
    (path, db)
}

#[test]
fn paused_scan_writes_nothing_until_resumed() {
    let songs = temp();
    chart(&songs.path().join("song/a.bms"), "Loose");
    write_zip(&songs.path().join("pack.zip"), &[("song/b.bms", &chart_text("Archived"))]);
    let data = temp();
    let (path, mut db) = file_db(data.path());
    let roots = [entry(songs.path(), true)];
    let pause = ScanPause::new();
    pause.set_paused(true);
    let worker = {
        let pause = pause.clone();
        std::thread::spawn(move || {
            scan_song_roots_with_pause(&mut db, &roots, &config(), 1, false, &pause, |_| {})
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!worker.is_finished());
    let observer = Connection::open(&path).unwrap();
    let rows = |table: &str| -> i64 {
        observer.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0)).unwrap()
    };
    assert_eq!((rows("roots"), rows("chart_files")), (0, 0));

    pause.set_paused(false);
    let report = worker.join().unwrap().unwrap();
    assert_eq!((report.summary.imported, report.summary.failed), (2, 0));
    assert_eq!(rows("chart_files"), 2);
}

#[test]
fn scan_paused_repeatedly_still_imports_and_prunes_everything_once() {
    let songs = temp();
    for index in 0..600 {
        chart(&songs.path().join(format!("song{}/{index}.bms", index % 40)), &format!("C{index}"));
    }
    for index in 0..6 {
        let text = chart_text(&format!("Z{index}"));
        write_zip(&songs.path().join(format!("packs/{index}.zip")), &[("song/z.bms", &text)]);
    }
    let mut db = db();
    let roots = [entry(songs.path(), true)];
    let pause = ScanPause::new();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let toggler = {
        let (pause, done) = (pause.clone(), std::sync::Arc::clone(&done));
        std::thread::spawn(move || {
            let mut paused = false;
            let mut pauses = 0;
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                paused = !paused;
                pauses += usize::from(paused);
                pause.set_paused(paused);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            pause.set_paused(false);
            pauses
        })
    };
    let report = scan_song_roots_with_pause(&mut db, &roots, &config(), 1, false, &pause, |_| {});
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(toggler.join().unwrap() > 0);
    let report = report.unwrap();
    assert_eq!((report.summary.imported, report.summary.failed), (606, 0));
    assert!(report.discovery_issues.is_empty());
    assert_consistent(&db);

    std::fs::remove_file(songs.path().join("song0/0.bms")).unwrap();
    std::fs::remove_file(songs.path().join("packs/0.zip")).unwrap();
    let again =
        scan_song_roots_with_pause(&mut db, &roots, &config(), 2, false, &pause, |_| {}).unwrap();
    assert_eq!((again.summary.skipped, again.summary.removed_files), (604, 2));
}
