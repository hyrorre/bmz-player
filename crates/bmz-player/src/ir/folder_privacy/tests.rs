use std::fs;

use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::config::save::save_app_config;
use crate::storage::common::hash_to_hex;

fn root(path: &Path, disable_ir: bool) -> PathEntry {
    PathEntry {
        path: path.to_string_lossy().into_owned(),
        enabled: false,
        recursive: false,
        disable_ir,
    }
}

#[test]
fn folder_scope_covers_descendants_and_archives_without_opening_them() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("BMS 制作");
    let excluded = music.join("Test");
    let policy = FolderPrivacy::new(&[
        root(&music, false),
        root(&excluded, true),
        root(&excluded.join("nested"), false),
    ]);
    assert!(policy.blocks_path(&excluded.join("chart.bms")));
    assert!(policy.blocks_path(&excluded.join("nested/chart.bmson")));
    assert!(!policy.blocks_path(&music.join("Test2/chart.bms")));
    assert!(!policy.blocks_path(&excluded.join("../other/chart.bms")));
    for extension in ["zip", "rar", "7z"] {
        assert!(policy.blocks_path(&excluded.join(format!("files.{extension}!/song/chart.bms"))));
    }
}

#[cfg(windows)]
#[test]
fn windows_case_extended_unc_and_slashes_use_the_same_scope() {
    let policy = FolderPrivacy::new(&[root(Path::new(r"C:\Songs\Private\"), true)]);
    assert!(policy.blocks_path(Path::new(r"\\?\c:\songs\PRIVATE\file.bms")));
    assert!(policy.blocks_path(Path::new("c:/songs/private/file.bms")));
    assert!(!policy.blocks_path(Path::new(r"C:\songs\private2\file.bms")));
    // A disconnected share can still be matched lexically.
    let unc =
        FolderPrivacy::new(&[root(Path::new(r"\\?\UNC\localhost\bmz-test-missing\Private"), true)]);
    assert!(unc.blocks_path(Path::new(r"\\localhost\bmz-test-missing\private\file.bms")));
}

#[test]
fn symlink_alias_and_missing_chart_in_alias_are_protected() {
    let dir = tempfile::tempdir().unwrap();
    let private = dir.path().join("private");
    let alias = dir.path().join("public");
    fs::create_dir(&private).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_dir(&private, &alias).is_err() {
        return; // Some Windows test accounts cannot create file-system symlinks.
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&private, &alias).unwrap();
    assert!(FolderPrivacy::new(&[root(&private, true)]).blocks_path(&alias.join("missing.bms")));
    assert!(FolderPrivacy::new(&[root(&alias, true)]).blocks_path(&private.join("moved.bms")));
}

#[cfg(unix)]
#[test]
fn unix_missing_path_resolves_symlink_before_parent_components() {
    let dir = tempfile::tempdir().unwrap();
    let private = dir.path().join("private");
    let nested = private.join("nested");
    let alias = dir.path().join("alias");
    fs::create_dir_all(&nested).unwrap();
    std::os::unix::fs::symlink(&nested, &alias).unwrap();
    let policy = FolderPrivacy::new(&[root(&private, true)]);
    assert!(policy.blocks_path(&alias.join("removed/../../moved.bms")));
    assert!(!policy.blocks_path(&alias.join("removed/../../../public.bms")));
}

#[test]
fn course_privacy_check_does_not_create_a_missing_score_db() {
    let temp = tempfile::tempdir().unwrap();
    assert!(check_course(temp.path(), None, Some(1)).is_err());
    assert!(!temp.path().join("score.db").exists());
}

#[test]
fn policy_switch_is_shared_across_profiles_and_duplicates_use_the_actual_source() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let private = data.paths.data_dir.join("Private");
    let public = data.paths.data_dir.join("Public");
    fs::create_dir_all(&private).unwrap();
    fs::create_dir_all(&public).unwrap();
    let original = private.join("chart.bms");
    let copy = public.join("chart.bms");
    let chart = b"#TITLE Same chart\n#BPM 120\n#00011:01\n";
    fs::write(&original, chart).unwrap();
    fs::write(&copy, chart).unwrap();
    for path in [&original, &copy] {
        crate::storage::import::import_chart_file(&mut boot.library_db, path, None, None, 1)
            .unwrap();
    }
    let identity = bmz_chart::hash::compute_chart_identity(chart);
    let sha256 = hash_to_hex(&identity.file_sha256);
    let md5 = hash_to_hex(&identity.file_md5);
    let other_profile = data.paths.profiles_dir.join("other");
    let assert_blocked = |profile: &Path, source: Option<&Path>| {
        check_chart(profile, source, Some(&sha256), Some(&md5))
            .unwrap_err()
            .is::<FolderIrDisabled>()
    };

    assert!(FolderPrivacy::load(&other_profile).unwrap().is_empty());
    boot.app_config.songs.roots = vec![root(&private, true), root(&public, false)];
    save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
    assert!(assert_blocked(&boot.profile_paths.root_dir, Some(&original)));
    assert!(assert_blocked(&other_profile, None));
    check_chart(&other_profile, Some(&copy), Some(&sha256), None).unwrap();
    fs::remove_file(&copy).unwrap();
    assert!(assert_blocked(&other_profile, Some(&copy)));
    boot.app_config.songs.roots[0].disable_ir = false;
    save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
    assert!(FolderPrivacy::load(&other_profile).unwrap().is_empty());
    check_chart(&boot.profile_paths.root_dir, Some(&original), Some(&sha256), None).unwrap();
}

#[cfg(windows)]
#[test]
fn drive_relative_setting_does_not_replace_absolute_drive_protection() {
    let mut roots = vec![root(Path::new("C:"), false), root(Path::new("C:/"), true)];
    assert!(!crate::config::app_config::normalize_song_root_paths(&mut roots));
    assert_eq!(roots.len(), 2);
    assert!(FolderPrivacy::new(&roots).blocks_path(Path::new("C:/outside/chart.bms")));
}

#[test]
fn legacy_roots_default_to_ir_enabled_and_duplicate_normalization_keeps_protection() {
    let mut roots: SongPathsConfig = toml::from_str(
        r#"
        [[roots]]
        path = "BMS"
        enabled = true
        recursive = false
        [[roots]]
        path = "BMS/"
        enabled = false
        recursive = true
        disable_ir = true
    "#,
    )
    .unwrap();
    assert!(!roots.roots[0].disable_ir);
    crate::config::app_config::normalize_song_root_paths(&mut roots.roots);
    assert_eq!(roots.roots.len(), 1);
    assert!(roots.roots[0].enabled && roots.roots[0].disable_ir);
    assert!(!roots.roots[0].recursive);

    let reloaded: SongPathsConfig = toml::from_str(&toml::to_string(&roots).unwrap()).unwrap();
    assert_eq!(roots, reloaded);
}
