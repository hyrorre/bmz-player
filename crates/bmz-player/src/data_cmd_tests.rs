use super::*;
use crate::paths::normalize_library_path;

/// 移した後の保存先。設定とDBは、まだ元の場所（`old`）を指している。
struct MovedData {
    _temp: tempfile::TempDir,
    old: PathBuf,
    new: PathBuf,
    app_paths: AppPaths,
}

fn moved_data() -> MovedData {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let old = root.join("old/bmz-player/data");
    let new = root.join("new/bmz-player/data");
    let old_text = old.to_string_lossy().replace('\\', "/");
    std::fs::create_dir_all(new.join("songs/http")).unwrap();
    std::fs::create_dir_all(new.join("profiles/default")).unwrap();
    std::fs::write(
        new.join("config.toml"),
        format!(
            "[songs]\nroots = [{{ path = \"{old_text}/songs/http\" }}, {{ path = \"/media/bms\" }}]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        new.join("profiles/default/profile.toml"),
        format!("[skin]\nselect = \"{old_text}/skins/x/select.luaskin\"\n"),
    )
    .unwrap();
    let conn = Connection::open(new.join("library.db")).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.execute_batch(
        "CREATE TABLE roots (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE);
         CREATE TABLE chart_files (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE);",
    )
    .unwrap();
    conn.execute("INSERT INTO roots (id, path) VALUES (1, ?1)", [format!("{old_text}/songs/http")])
        .unwrap();
    conn.execute(
        "INSERT INTO chart_files (id, path) VALUES (1, ?1)",
        [format!("{old_text}/songs/http/a/a.bms")],
    )
    .unwrap();
    drop(conn);
    let app_paths = AppPaths::from_dirs(
        root.join("new/bmz-player/resources"),
        new.clone(),
        new.join("cache"),
        new.join("logs"),
    );
    MovedData { _temp: temp, old, new, app_paths }
}

fn library_paths(db: &Path) -> Vec<String> {
    let conn = Connection::open(db).unwrap();
    let mut stmt = conn.prepare("SELECT path FROM chart_files").unwrap();
    stmt.query_map([], |row| row.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn a_preview_changes_nothing() {
    let data = moved_data();
    let config = std::fs::read(data.new.join("config.toml")).unwrap();
    let original_paths = library_paths(&data.new.join("library.db"));
    let outcome =
        rebase_paths(&data.app_paths, &data.new, &data.old.to_string_lossy(), None, false).unwrap();
    assert!(!outcome.applied);
    assert!(outcome.to_is_data_dir);
    let counts: Vec<(&str, usize)> =
        outcome.reports.iter().map(|(label, report)| (label.as_str(), report.changed)).collect();
    assert_eq!(
        counts,
        [("config.toml", 1), ("library.db", 2), ("profiles/default/profile.toml", 1)]
    );
    assert_eq!(std::fs::read(data.new.join("config.toml")).unwrap(), config);
    assert_eq!(library_paths(&data.new.join("library.db")), original_paths);
    assert!(!data.new.join("backups").exists());
}

#[test]
fn applying_rewrites_the_paths_and_keeps_the_original_files() {
    let data = moved_data();
    let original_config = std::fs::read_to_string(data.new.join("config.toml")).unwrap();
    let original_paths = library_paths(&data.new.join("library.db"));
    // 相対の FROM は作業ディレクトリを基準にする。
    let outcome = rebase_paths(
        &data.app_paths,
        data.new.parent().unwrap(),
        "../../old/bmz-player/data",
        None,
        true,
    )
    .unwrap();
    assert!(outcome.applied);
    assert_eq!(outcome.changed(), 4);

    let new_text = normalize_library_path(&data.new.to_string_lossy());
    let config: toml::Table =
        toml::from_str(&std::fs::read_to_string(data.new.join("config.toml")).unwrap()).unwrap();
    assert_eq!(
        config["songs"]["roots"][0]["path"].as_str().unwrap(),
        format!("{new_text}/songs/http")
    );
    assert_eq!(config["songs"]["roots"][1]["path"].as_str(), Some("/media/bms"));
    let profile: toml::Table = toml::from_str(
        &std::fs::read_to_string(data.new.join("profiles/default/profile.toml")).unwrap(),
    )
    .unwrap();
    assert_eq!(profile["skin"]["select"].as_str(), Some("data:skins/x/select.luaskin"));
    assert_eq!(
        library_paths(&data.new.join("library.db")),
        [format!("{new_text}/songs/http/a/a.bms")]
    );

    let backup = outcome.backup.unwrap();
    assert!(backup.starts_with(data.new.join("backups")));
    assert_eq!(std::fs::read_to_string(backup.join("config.toml")).unwrap(), original_config);
    assert_eq!(library_paths(&backup.join("library.db")), original_paths);
    assert!(backup.join("profiles/default/profile.toml").is_file());

    // もう一度実行しても、書き換えるものはない。
    let again =
        rebase_paths(&data.app_paths, &data.new, &data.old.to_string_lossy(), None, true).unwrap();
    assert_eq!(again.changed(), 0);
    assert!(again.backup.is_none());
}

#[test]
fn a_failed_second_write_reports_progress_and_the_complete_backup() {
    let data = moved_data();
    let config = std::fs::read(&data.app_paths.config_toml).unwrap();
    let profile = Path::new("profiles").join("default").join("profile.toml");
    let original_profile = std::fs::read(data.new.join(&profile)).unwrap();
    let db = &data.app_paths.library_db;
    let paths = library_paths(db);
    Connection::open(db)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_rebase BEFORE UPDATE OF path ON chart_files
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();

    let error = rebase_paths(&data.app_paths, &data.new, &data.old.to_string_lossy(), None, true)
        .unwrap_err();
    let backup =
        std::fs::read_dir(data.new.join("backups")).unwrap().next().unwrap().unwrap().path();
    let message = format!("{error:#}");
    for expected in [
        "Completed: config.toml",
        "Failed (check file): library.db",
        &format!("Not started: {}", profile.display()),
        "injected failure",
        &format!("Restore all files from {} to {}", backup.display(), data.new.display()),
    ] {
        assert!(message.contains(expected), "{message}");
    }
    assert_ne!(std::fs::read(&data.app_paths.config_toml).unwrap(), config);
    assert_eq!(library_paths(db), paths);
    assert_eq!(std::fs::read(data.new.join(&profile)).unwrap(), original_profile);
    assert_eq!(std::fs::read(backup.join("config.toml")).unwrap(), config);
    assert_eq!(library_paths(&backup.join("library.db")), paths);
    assert_eq!(std::fs::read(backup.join(profile)).unwrap(), original_profile);
}

#[test]
fn applying_never_reuses_an_existing_temporary_file() {
    let data = moved_data();
    let temp = data.new.join("config.toml.rebase-tmp");
    std::fs::write(&temp, b"keep").unwrap();
    let outcome =
        rebase_paths(&data.app_paths, &data.new, &data.old.to_string_lossy(), None, true).unwrap();
    assert!(outcome.applied);
    assert_eq!(std::fs::read(temp).unwrap(), b"keep");
}

#[test]
fn applying_leaves_hard_links_at_the_old_temp_path_intact() {
    let data = moved_data();
    let outside = data._temp.path().join("outside");
    let temp = data.new.join("config.toml.rebase-tmp");
    std::fs::write(&outside, b"keep").unwrap();
    std::fs::hard_link(&outside, &temp).unwrap();
    rebase_paths(&data.app_paths, &data.new, &data.old.to_string_lossy(), None, true).unwrap();
    assert_eq!(std::fs::read(&outside).unwrap(), b"keep");
    std::fs::write(&outside, b"still linked").unwrap();
    assert_eq!(std::fs::read(temp).unwrap(), b"still linked");
}

#[cfg(unix)]
#[test]
fn linked_data_root_uses_the_same_real_folder_for_files_and_backup() {
    let data = moved_data();
    let alias = data._temp.path().join("alias");
    std::os::unix::fs::symlink(data.new.join("profiles"), &alias).unwrap();
    let mut paths = data.app_paths;
    paths.data_dir = alias.join("..");
    let paths = canonical_data_paths(paths).unwrap();
    assert_eq!(paths.data_dir, data.new);
    let temp = data.new.join("config.toml.rebase-tmp");
    let outside = data._temp.path().join("outside");
    std::fs::write(&outside, b"keep").unwrap();
    std::os::unix::fs::symlink(&outside, &temp).unwrap();

    let outcome = rebase_paths(&paths, &data.new, &data.old.to_string_lossy(), None, true).unwrap();
    assert!(outcome.backup.unwrap().starts_with(data.new.join("backups")));
    assert_eq!(std::fs::read_link(temp).unwrap(), outside);
    assert_eq!(std::fs::read(&outside).unwrap(), b"keep");
}

#[cfg(unix)]
#[test]
fn linked_profile_and_backup_parents_are_rejected_before_rewriting() {
    for name in ["profiles", "backups"] {
        let data = moved_data();
        let outside = data._temp.path().join("outside");
        let parent = data.new.join(name);
        if name == "profiles" {
            std::fs::rename(&parent, &outside).unwrap();
        } else {
            std::fs::create_dir(&outside).unwrap();
        }
        std::os::unix::fs::symlink(&outside, &parent).unwrap();
        let config = std::fs::read(&data.app_paths.config_toml).unwrap();
        let profile = outside.join("default/profile.toml");
        let before = std::fs::read(&profile).ok();
        let error =
            rebase_paths(&data.app_paths, &data.new, &data.old.to_string_lossy(), None, true)
                .unwrap_err();
        assert!(error.to_string().contains(name), "{error:#}");
        assert_eq!(std::fs::read(&data.app_paths.config_toml).unwrap(), config);
        assert_eq!(std::fs::read(profile).ok(), before);
        if name == "backups" {
            assert_eq!(std::fs::read_dir(outside).unwrap().count(), 0);
        }
    }
}

#[cfg(unix)]
#[test]
fn backup_keeps_literal_backslashes_in_unix_profile_names() {
    let data = moved_data();
    let profile = data.new.join(r"profiles/..\..\other");
    std::fs::rename(data.new.join("profiles/default"), &profile).unwrap();
    let outcome =
        rebase_paths(&data.app_paths, &data.new, &data.old.to_string_lossy(), None, true).unwrap();
    assert!(outcome.backup.unwrap().join(r"profiles/..\..\other/profile.toml").is_file());
    assert!(!data.new.join("backups/other").exists());
}

#[test]
fn a_different_destination_keeps_skins_absolute() {
    let data = moved_data();
    let elsewhere = data.new.parent().unwrap().join("elsewhere");
    let outcome = rebase_paths(
        &data.app_paths,
        &data.new,
        &data.old.to_string_lossy(),
        Some(&elsewhere.to_string_lossy()),
        true,
    )
    .unwrap();
    assert!(!outcome.to_is_data_dir);
    let profile: toml::Table = toml::from_str(
        &std::fs::read_to_string(data.new.join("profiles/default/profile.toml")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        profile["skin"]["select"].as_str().unwrap(),
        format!("{}/skins/x/select.luaskin", normalize_library_path(&elsewhere.to_string_lossy()))
    );
}

#[test]
fn the_same_folder_is_refused() {
    let data = moved_data();
    let error = rebase_paths(&data.app_paths, &data.new, &data.new.to_string_lossy(), None, false)
        .unwrap_err();
    assert!(error.to_string().contains("same folder"), "{error:#}");
}

#[test]
fn a_running_bmz_keeps_the_data_folder_from_being_rewritten() {
    let data = moved_data();
    let _running = crate::paths::hold_data_dir_shared_lock(&data.app_paths).unwrap();
    let error = crate::paths::lock_data_dir_exclusively(&data.new).unwrap_err();
    assert!(error.to_string().contains("BMZ Player is using"), "{error:#}");
}
