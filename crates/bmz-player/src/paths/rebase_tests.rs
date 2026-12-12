use super::*;

fn rebaser(skin_refs: SkinRefs) -> PathRebaser {
    PathRebaser::new(Path::new("/old/bmz/data"), Path::new("/new/bmz/data"), skin_refs)
}

#[test]
fn only_paths_under_the_old_folder_are_moved() {
    let rebaser = rebaser(SkinRefs::DataRelative);
    assert_eq!(
        rebaser.rebase_absolute("/old/bmz/data/songs/http").as_deref(),
        Some("/new/bmz/data/songs/http")
    );
    assert_eq!(rebaser.rebase_absolute("/old/bmz/data").as_deref(), Some("/new/bmz/data"));
    assert_eq!(
        rebaser.rebase_absolute("/old/bmz/data/songs/../skins/a").as_deref(),
        Some("/new/bmz/data/skins/a")
    );
    // 名前が前方一致するだけの隣のフォルダ、外のフォルダ、相対パスは変えない。
    assert_eq!(rebaser.rebase_absolute("/old/bmz/data-backup/songs"), None);
    assert_eq!(rebaser.rebase_absolute("/media/bms"), None);
    assert_eq!(rebaser.rebase_absolute("songs/http"), None);
    assert_eq!(rebaser.rebase_absolute(""), None);
}

#[cfg(not(windows))]
#[test]
fn folder_names_differing_only_in_case_are_different_folders_outside_windows() {
    assert_eq!(rebaser(SkinRefs::DataRelative).rebase_absolute("/old/BMZ/data/songs"), None);
}

#[test]
fn skins_moved_into_the_data_folder_are_saved_relative_to_it() {
    let data = rebaser(SkinRefs::DataRelative);
    assert_eq!(
        data.rebase_skin_ref("/old/bmz/data/skins/x/select.luaskin").as_deref(),
        Some("data:skins/x/select.luaskin")
    );
    assert_eq!(data.rebase_skin_ref("data:skins/x/select.luaskin"), None);
    assert_eq!(data.rebase_skin_ref("resource:skins/default/select.json"), None);

    let absolute = rebaser(SkinRefs::Absolute);
    assert_eq!(
        absolute.rebase_skin_ref("/old/bmz/data/skins/x/select.luaskin").as_deref(),
        Some("/new/bmz/data/skins/x/select.luaskin")
    );
}

#[test]
#[cfg(unix)]
fn windows_network_paths_remain_distinct_from_posix_paths_with_the_same_names() {
    let rebaser =
        PathRebaser::new(Path::new("/server/share"), Path::new("/new"), SkinRefs::Absolute);
    for value in ["//server/share/a/../outside", "//server/share/..songs/a"] {
        assert_eq!(rebaser.rebase_absolute(value), None);
    }
}

#[test]
fn drive_relative_values_never_match_a_drive_root() {
    let rebaser = PathRebaser::new(Path::new("C:/"), Path::new("/new"), SkinRefs::Absolute);
    assert_eq!(rebaser.rebase_absolute("C:"), None);
    assert_eq!(rebaser.rebase_absolute("C:relative"), None);
    assert_eq!(rebaser.rebase_absolute("C:/file").as_deref(), Some("/new/file"));
}

#[test]
fn roots_keep_their_separator_without_doubling_it_for_children() {
    let check = |root: &str| {
        let rebaser = PathRebaser::new(Path::new("/old"), Path::new(root), SkinRefs::Absolute);
        assert_eq!(rebaser.rebase_absolute("/old").as_deref(), Some(root));
        assert_eq!(rebaser.rebase_absolute("/old/a"), Some(format!("{root}a")));
        let mut report = RebaseReport::default();
        let text =
            rebase_config_text("[songs]\nroots = [{ path = '/old' }]\n", &rebaser, &mut report)
                .unwrap()
                .unwrap();
        let doc: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(doc["songs"]["roots"][0]["path"].as_str(), Some(root));
    };
    check("/");
    #[cfg(windows)]
    check("C:/");
}

#[test]
fn paths_already_in_a_new_folder_inside_the_old_one_are_not_moved_twice() {
    let rebaser =
        PathRebaser::new(Path::new("/old/bmz"), Path::new("/old/bmz/data"), SkinRefs::Absolute);
    assert_eq!(rebaser.rebase_absolute("/old/bmz/songs").as_deref(), Some("/old/bmz/data/songs"));
    assert_eq!(rebaser.rebase_absolute("/old/bmz/data/songs"), None);
    assert_eq!(rebaser.rebase_absolute("/old/bmz/data"), None);
}

#[test]
fn config_song_folders_are_moved_without_registering_one_twice() {
    let text = r#"
[songs]
roots = [
    { path = "/old/bmz/data/songs/http", enabled = true },
    { path = "/new/bmz/data/songs/ipfs" },
    { path = "/old/bmz/data/songs/ipfs" },
    { path = "/media/bms" },
]

[screenshot]
dir = "/old/bmz/data/screenshots"

[downloads]
http_save_dir = "/old/bmz/data/songs/http"
merge_prefer_roots = ["/old/bmz/data/songs/http", "/media/bms"]
"#;
    let mut report = RebaseReport::default();
    let updated = rebase_config_text(text, &rebaser(SkinRefs::DataRelative), &mut report)
        .unwrap()
        .expect("config changes");
    let doc: toml::Table = toml::from_str(&updated).unwrap();
    let roots: Vec<&str> = doc["songs"]["roots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|root| root["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        roots,
        [
            "/new/bmz/data/songs/http",
            "/new/bmz/data/songs/ipfs",
            // 付け替え先が既に登録されているので、元のまま残す。
            "/old/bmz/data/songs/ipfs",
            "/media/bms",
        ]
    );
    assert_eq!(doc["songs"]["roots"][0]["enabled"].as_bool(), Some(true));
    assert_eq!(doc["screenshot"]["dir"].as_str(), Some("/new/bmz/data/screenshots"));
    assert_eq!(doc["downloads"]["http_save_dir"].as_str(), Some("/new/bmz/data/songs/http"));
    assert_eq!(
        doc["downloads"]["merge_prefer_roots"].as_array().unwrap()[0].as_str(),
        Some("/new/bmz/data/songs/http")
    );
    assert_eq!(report.changed, 4);
    assert_eq!(report.skipped, 1);
    assert_eq!(
        report.examples[0],
        ("/old/bmz/data/songs/http".to_string(), "/new/bmz/data/songs/http".to_string())
    );
}

#[test]
fn unchanged_settings_are_left_as_they_are() {
    let mut report = RebaseReport::default();
    let text = "[songs]\nroots = [{ path = \"/media/bms\" }]\n";
    assert_eq!(
        rebase_config_text(text, &rebaser(SkinRefs::DataRelative), &mut report).unwrap(),
        None
    );
    assert_eq!(report, RebaseReport::default());
}

#[test]
fn profile_skins_sounds_and_rivals_are_moved() {
    let text = r#"
[system_sound]
bgm_dir = "/old/bmz/data/sound/bgm"

[rival]
entries = [{ path = "/old/bmz/data/rivals/a.db" }]

[skin]
select = "/old/bmz/data/skins/x/select.luaskin"
play7 = "data:skins/y/play7.luaskin"

[skin.history]
"select::/old/bmz/data/skins/x/select.luaskin" = { offset = 1 }

[skin.external_access."/old/bmz/data/skins/z/play.luaskin"]
entry = "/old/bmz/data/skins/z/play.luaskin"
roots = ["/old/bmz/data/skins/z"]
"#;
    let mut report = RebaseReport::default();
    let updated = rebase_profile_text(text, &rebaser(SkinRefs::DataRelative), &mut report)
        .unwrap()
        .expect("profile changes");
    let doc: toml::Table = toml::from_str(&updated).unwrap();
    assert_eq!(doc["system_sound"]["bgm_dir"].as_str(), Some("/new/bmz/data/sound/bgm"));
    assert_eq!(doc["rival"]["entries"][0]["path"].as_str(), Some("/new/bmz/data/rivals/a.db"));
    assert_eq!(doc["skin"]["select"].as_str(), Some("data:skins/x/select.luaskin"));
    assert_eq!(doc["skin"]["play7"].as_str(), Some("data:skins/y/play7.luaskin"));
    assert!(
        doc["skin"]["history"]
            .as_table()
            .unwrap()
            .contains_key("select::data:skins/x/select.luaskin")
    );
    let grant = &doc["skin"]["external_access"]["/new/bmz/data/skins/z/play.luaskin"];
    assert_eq!(grant["entry"].as_str(), Some("/new/bmz/data/skins/z/play.luaskin"));
    assert_eq!(grant["roots"][0].as_str(), Some("/new/bmz/data/skins/z"));
    assert_eq!(report.changed, 7);
}

#[test]
fn conflicting_skin_history_and_grants_are_kept_intact() {
    let text = r#"
[skin]
select = "/old/bmz/data/skins/a"
play7 = "/old/bmz/data/skins/other"
[skin.history."select::/old/bmz/data/skins/a".options]
mode = "old"
[skin.history."select::data:skins/a".options]
mode = "new"
[skin.external_access."/old/bmz/data/skins/a"]
entry = "/old/bmz/data/skins/a"
roots = ["/old/bmz/data/skins"]
[skin.external_access."/new/bmz/data/skins/a"]
entry = "/new/bmz/data/skins/a"
roots = ["/other"]
"#;
    let original: toml::Table = toml::from_str(text).unwrap();
    let rebaser = rebaser(SkinRefs::DataRelative);
    let mut report = RebaseReport::default();
    let result = rebase_profile_text(text, &rebaser, &mut report).unwrap().unwrap();
    let updated: toml::Table = toml::from_str(&result).unwrap();
    assert_eq!(report.changed, 2);
    assert_eq!(report.skipped, 2);
    assert_eq!(updated["skin"]["select"].as_str(), Some("data:skins/a"));
    assert_eq!(updated["skin"]["select_options"]["mode"].as_str(), Some("new"));
    assert_eq!(updated["skin"]["play7"].as_str(), Some("data:skins/other"));
    for key in ["history", "external_access"] {
        assert_eq!(updated["skin"][key], original["skin"][key]);
    }
    let mut again = RebaseReport::default();
    assert!(rebase_profile_text(&result, &rebaser, &mut again).unwrap().is_none());
    assert_eq!(again.skipped, 2);
}

fn library_db(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.execute_batch(
        "CREATE TABLE roots (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE);
         CREATE TABLE chart_files (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE);
         CREATE TABLE charts (id INTEGER PRIMARY KEY, folder_path TEXT NOT NULL);
         INSERT INTO roots (id, path) VALUES
             (1, '/old/bmz/data/songs/http'), (2, '/new/bmz/data/songs/http'), (3, '/media/bms');
         INSERT INTO chart_files (id, path) VALUES (1, '/old/bmz/data/songs/http/a/a.bms');
         INSERT INTO charts (id, folder_path) VALUES (1, '/old/bmz/data/songs/http/a');",
    )
    .unwrap();
}

fn paths(path: &Path, table: &str, column: &str) -> Vec<String> {
    let conn = Connection::open(path).unwrap();
    let mut stmt = conn.prepare(&format!("SELECT {column} FROM {table} ORDER BY rowid")).unwrap();
    stmt.query_map([], |row| row.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn a_library_preview_counts_without_writing_and_apply_writes() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("library.db");
    library_db(&db);
    let rebaser = rebaser(SkinRefs::DataRelative);

    let mut preview = RebaseReport::default();
    rebase_library_db(&db, &rebaser, &mut preview, false).unwrap();
    assert_eq!(preview.changed, 2);
    assert_eq!(preview.skipped, 1);
    assert_eq!(paths(&db, "chart_files", "path"), ["/old/bmz/data/songs/http/a/a.bms"]);

    let mut applied = RebaseReport::default();
    rebase_library_db(&db, &rebaser, &mut applied, true).unwrap();
    assert_eq!(applied, preview);
    assert_eq!(
        paths(&db, "roots", "path"),
        ["/old/bmz/data/songs/http", "/new/bmz/data/songs/http", "/media/bms"]
    );
    assert_eq!(paths(&db, "chart_files", "path"), ["/new/bmz/data/songs/http/a/a.bms"]);
    assert_eq!(paths(&db, "charts", "folder_path"), ["/new/bmz/data/songs/http/a"]);
}

#[test]
fn preview_reads_a_read_only_database_without_attempting_updates() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("library #1 %20 日本語.db");
    library_db(&db);
    let original = std::fs::metadata(&db).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&db, readonly).unwrap();
    let before = std::fs::read(&db).unwrap();
    let mut preview = RebaseReport::default();
    let result = rebase_library_db(&db, &rebaser(SkinRefs::DataRelative), &mut preview, false);
    let apply = rebase_library_db(
        &db,
        &rebaser(SkinRefs::DataRelative),
        &mut RebaseReport::default(),
        true,
    );
    std::fs::set_permissions(&db, original).unwrap();
    result.unwrap();
    assert!(apply.is_err(), "applying must reject a read-only database");
    assert_eq!(preview.changed, 2);
    assert_eq!(std::fs::read(db).unwrap(), before);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn preview_needs_no_write_access_to_the_database_directory() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("collection.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE favorite_charts (chart_sha256 TEXT PRIMARY KEY, folder_hint TEXT);
         INSERT INTO favorite_charts VALUES ('a', '/old/bmz/data/a');",
    )
    .unwrap();
    drop(conn);
    let original = dir.path().metadata().unwrap().permissions();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
    let mut preview = RebaseReport::default();
    let result = rebase_collection_db(&db, &rebaser(SkinRefs::DataRelative), &mut preview, false);
    std::fs::set_permissions(dir.path(), original).unwrap();
    result.unwrap();
    assert_eq!(preview.changed, 1);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn preview_includes_uncheckpointed_rows_and_leaves_db_and_wal_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.db");
    library_db(&source);
    let writer = Connection::open(&source).unwrap();
    writer
        .execute_batch(
            "PRAGMA wal_autocheckpoint = 0;
         INSERT INTO chart_files VALUES (2, '/old/bmz/data/songs/http/b.bms');",
        )
        .unwrap();
    // Copy a quiescent database without closing its last writer first.
    let db = dir.path().join("library.db");
    let wal = dir.path().join("library.db-wal");
    std::fs::copy(&source, &db).unwrap();
    std::fs::copy(dir.path().join("source.db-wal"), &wal).unwrap();
    drop(writer);
    let before = std::fs::read(&db).unwrap();
    let pending = std::fs::read(&wal).unwrap();
    let mut preview = RebaseReport::default();
    rebase_library_db(&db, &rebaser(SkinRefs::DataRelative), &mut preview, false).unwrap();
    assert_eq!(preview.changed, 3);
    assert_eq!(std::fs::read(db).unwrap(), before);
    assert_eq!(std::fs::read(wal).unwrap(), pending);
    assert!(!dir.path().join("library.db-shm").exists());
}

#[test]
fn conflicting_chart_paths_preserve_only_their_linked_folders_and_scope() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("library.db");
    library_db(&db);
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE chart_file_links (chart_id INTEGER, chart_file_id INTEGER UNIQUE);
         INSERT INTO chart_files (id, path) VALUES
            (2, '/new/bmz/data/songs/http/a/a.bms'),
            (3, '/old/bmz/data/songs/http/a/b.bms'),
            (4, '/old/bmz/data/songs/http/pack.zip!/song/map.bms'),
            (5, '/new/bmz/data/songs/http/pack.zip!/song/map.bms');
         INSERT INTO charts (id, folder_path) VALUES
            (12, '/new/bmz/data/songs/http/a'),
            (13, '/old/bmz/data/songs/http/a'),
            (14, '/old/bmz/data/songs/http/pack.zip!/song'),
            (15, '/new/bmz/data/songs/http/pack.zip!/song');
         INSERT INTO chart_file_links VALUES (1, 1), (12, 2), (13, 3), (14, 4), (15, 5);
         CREATE TABLE library_song_scope (id INTEGER PRIMARY KEY, roots_json TEXT);",
    )
    .unwrap();
    let roots = serde_json::json!([
        {"path":"/old/bmz/data/songs/http", "canonical_path":"/old/bmz/data/real", "enabled":false},
        {"path":"/new/bmz/data/songs/http", "enabled":true}
    ]);
    conn.execute("INSERT INTO library_song_scope VALUES (1, ?1)", [roots.to_string()]).unwrap();
    drop(conn);

    let rebaser = rebaser(SkinRefs::DataRelative);
    let mut preview = RebaseReport::default();
    rebase_library_db(&db, &rebaser, &mut preview, false).unwrap();
    assert_eq!(paths(&db, "charts", "folder_path")[2], "/old/bmz/data/songs/http/a");
    let mut applied = RebaseReport::default();
    rebase_library_db(&db, &rebaser, &mut applied, true).unwrap();
    assert_eq!(applied, preview);
    assert_eq!(
        paths(&db, "chart_files", "path"),
        [
            "/old/bmz/data/songs/http/a/a.bms",
            "/new/bmz/data/songs/http/a/a.bms",
            "/new/bmz/data/songs/http/a/b.bms",
            "/old/bmz/data/songs/http/pack.zip!/song/map.bms",
            "/new/bmz/data/songs/http/pack.zip!/song/map.bms",
        ]
    );
    assert_eq!(
        paths(&db, "charts", "folder_path"),
        [
            "/old/bmz/data/songs/http/a",
            "/new/bmz/data/songs/http/a",
            "/new/bmz/data/songs/http/a",
            "/old/bmz/data/songs/http/pack.zip!/song",
            "/new/bmz/data/songs/http/pack.zip!/song",
        ]
    );
    assert_eq!(paths(&db, "library_song_scope", "roots_json"), [roots.to_string()]);
    assert_eq!(applied.changed, 2);
    assert_eq!(applied.skipped, 7); // root, two scope paths, two files and their folders
}

#[test]
fn preview_and_apply_keep_partial_scan_metadata_and_external_paths() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("library.db");
    let original = serde_json::json!([
        {"path":"/old/bmz/data/song","canonical_path":"/old/bmz/data/real","partial_scan":true,
         "enabled":true,"recursive":false,"extra":7},
        {"path":"/other","canonical_path":"/external","partial_scan":false}
    ]);
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE library_song_scope (id INTEGER PRIMARY KEY, roots_json TEXT)")
        .unwrap();
    conn.execute("INSERT INTO library_song_scope VALUES (1, ?1)", [original.to_string()]).unwrap();
    drop(conn);
    let read = || {
        serde_json::from_str::<serde_json::Value>(
            &paths(&db, "library_song_scope", "roots_json")[0],
        )
        .unwrap()
    };
    let rebaser = rebaser(SkinRefs::DataRelative);
    let mut preview = RebaseReport::default();
    rebase_library_db(&db, &rebaser, &mut preview, false).unwrap();
    assert_eq!(preview.changed, 2);
    assert_eq!(read(), original);
    let mut applied = RebaseReport::default();
    rebase_library_db(&db, &rebaser, &mut applied, true).unwrap();
    assert_eq!(applied, preview);
    let mut expected = original;
    expected[0]["path"] = "/new/bmz/data/song".into();
    expected[0]["canonical_path"] = "/new/bmz/data/real".into();
    assert_eq!(read(), expected);
}

#[test]
fn missing_favorite_hints_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("collection.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE favorite_charts (chart_sha256 TEXT PRIMARY KEY, folder_hint TEXT, chart_path_hint TEXT);
         INSERT INTO favorite_charts VALUES ('a', NULL, '/old/bmz/data/songs/a.bms');",
    )
    .unwrap();
    drop(conn);
    let mut report = RebaseReport::default();
    rebase_collection_db(&db, &rebaser(SkinRefs::DataRelative), &mut report, true).unwrap();
    assert_eq!(report.changed, 1);
    assert_eq!(paths(&db, "favorite_charts", "chart_path_hint"), ["/new/bmz/data/songs/a.bms"]);
}

/// 付け替える列が今のスキーマにあること。列名が変わったら付け替えも直す。
#[test]
fn every_rebased_column_exists_in_the_current_schema() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("library.db");
    crate::storage::migration::migrate_library_db(&library).unwrap();
    let conn = Connection::open(&library).unwrap();
    for (table, column) in [
        ("roots", "id"),
        ("roots", "path"),
        ("library_song_scope", "roots_json"),
        ("chart_files", "id"),
        ("chart_files", "path"),
        ("charts", "id"),
        ("charts", "folder_path"),
        ("song_archive_scans", "path"),
        ("song_archive_fingerprints", "path"),
    ] {
        assert!(table_has_column(&conn, table, column).unwrap(), "library.db {table}.{column}");
    }
    let collection = dir.path().join("collection.db");
    crate::storage::migration::migrate_collection_db(&collection).unwrap();
    let conn = Connection::open(&collection).unwrap();
    for (table, column) in [
        ("favorite_charts", "chart_sha256"),
        ("favorite_charts", "folder_hint"),
        ("favorite_charts", "chart_path_hint"),
        ("favorite_songs", "representative_sha256"),
        ("favorite_songs", "origin_folder_hint"),
        ("favorite_songs", "origin_chart_path_hint"),
    ] {
        assert!(table_has_column(&conn, table, column).unwrap(), "collection.db {table}.{column}");
    }
}
