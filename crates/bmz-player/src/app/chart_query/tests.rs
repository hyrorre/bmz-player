use std::fs;
use std::path::Path;

use super::{QueryError, Snapshot, Worker, selected_hash};
use crate::bootstrap::{BootstrappedApp, profile_tests::ProfileTestDir};
use crate::config::app_config::PathEntry;
use crate::config::save::save_app_config;
use crate::storage::common::hash_to_hex;
use crate::storage::import::import_chart_file;

#[cfg(unix)]
mod stalled_read;

const CHART: &[u8] = b"#TITLE Example\n#BPM 120\n#00111:01\n";

fn import(boot: &mut BootstrappedApp, dir: &Path) -> (Snapshot, i64) {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join("song.bms");
    fs::write(&path, CHART).unwrap();
    let imported = import_chart_file(&mut boot.library_db, &path, None, None, 1).unwrap();
    let snapshot = Snapshot {
        library_path: boot.app_paths.library_db.clone(),
        profile_root: boot.profile_paths.root_dir.clone(),
        blocked_roots: Vec::new(),
        sha256: bmz_chart::hash::compute_chart_identity(CHART).file_sha256,
        play_source: None,
    };
    (snapshot, imported.chart.end_time.0 / 1_000)
}

#[test]
fn selected_uses_only_the_installed_chart_in_a_stable_view() {
    let mut row = crate::app::tests::select_chart_row(7);
    row.entry_sha256 = Some([8; 32]);
    assert_eq!(selected_hash(true, Some(&row)), Ok([7; 32]));
    assert_eq!(selected_hash(false, Some(&row)), Err(QueryError::Busy));
    assert_eq!(selected_hash(true, None), Err(QueryError::Missing));
    row.chart = None;
    assert_eq!(selected_hash(true, Some(&row)), Err(QueryError::Missing));
}

#[test]
fn lookup_requires_an_available_source_with_the_requested_hash() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let dir = data.paths.data_dir.join("songs");
    let (mut query, length_ms) = import(&mut boot, &dir);
    let info = query.resolve().unwrap();
    assert_eq!(info.sha256, hash_to_hex(&query.sha256));
    assert_eq!(info.title, "Example");
    assert_eq!(info.length_ms, length_ms);
    assert!(!info.has_bms_random);

    query.sha256[0] ^= 1;
    assert!(query.resolve().is_none());
    query.sha256[0] ^= 1;
    fs::remove_file(dir.join("song.bms")).unwrap();
    assert!(query.resolve().is_none());
}

#[test]
fn verification_pins_bytes_skips_replaced_files_and_checks_private_duplicates() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let first = data.paths.data_dir.join("first");
    let second = data.paths.data_dir.join("second");
    let (mut snapshot, _) = import(&mut boot, &first);
    let first_id = snapshot.verify(None).unwrap().chart_id;
    import(&mut boot, &second);
    let second_id = snapshot.verify(None).unwrap().chart_id;
    assert_ne!(first_id, second_id);
    assert_eq!(snapshot.verify(Some(first_id)).unwrap().chart_id, first_id);
    fs::write(second.join("song.bms"), b"#TITLE Replaced").unwrap();
    let verified = snapshot.verify(Some(second_id)).unwrap();
    assert_eq!(verified.chart_id, first_id);
    snapshot.blocked_roots.push(PathEntry {
        path: second.to_string_lossy().into_owned(),
        enabled: false,
        recursive: true,
        disable_ir: true,
    });
    assert!(snapshot.verify(None).is_none());
    snapshot.blocked_roots.clear();
    fs::write(first.join("song.bms"), b"#TITLE Changed").unwrap();
    assert!(snapshot.verify(None).is_none());
    assert_eq!(verified.bytes.as_slice(), CHART);
}

#[test]
fn lookup_does_not_create_a_missing_library() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let (mut query, _) = import(&mut boot, &data.paths.data_dir.join("songs"));
    query.library_path = data.paths.data_dir.join("absent.db");
    assert!(query.resolve().is_none());
    assert!(!query.library_path.exists());
}

#[tokio::test]
async fn worker_accepts_the_next_lookup_immediately_after_a_reply() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let (mut missing, _) = import(&mut boot, &data.paths.data_dir.join("songs"));
    let (available, _) = import(&mut boot, &data.paths.data_dir.join("copy"));
    missing.sha256[0] ^= 1;
    let mut worker = Worker::default();
    let mut lookup = |snapshot| {
        let (reply, rx) = tokio::sync::oneshot::channel();
        worker.submit(snapshot, reply);
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(5), rx)
                .await
                .expect("worker did not reply")
                .expect("worker dropped the reply")
        }
    };
    assert!(matches!(lookup(missing).await, Err(QueryError::Missing)));
    assert_eq!(lookup(available).await.unwrap().title, "Example");
}

#[test]
fn lookup_falls_back_to_another_readable_copy() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let first = data.paths.data_dir.join("first");
    let second = data.paths.data_dir.join("second");
    let (query, _) = import(&mut boot, &first);
    import(&mut boot, &second);
    // With matching import versions the newer chart ID is tried first.
    fs::remove_file(second.join("song.bms")).unwrap();
    let mut tried = Vec::new();
    let info = query.resolve_with(|source| {
        tried.push(source.path.clone());
        source.readable()
    });
    assert_eq!(tried.len(), 2);
    assert!(tried[0].ends_with("second/song.bms"));
    assert!(tried[1].ends_with("first/song.bms"));
    assert_eq!(info.unwrap().title, "Example");
    fs::remove_file(first.join("song.bms")).unwrap();
    assert!(query.resolve().is_none());
}

#[test]
fn lookup_respects_disabled_scan_roots() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let dir = data.paths.data_dir.join("songs");
    let (query, _) = import(&mut boot, &dir);
    let disabled = PathEntry {
        path: dir.to_string_lossy().into_owned(),
        enabled: false,
        recursive: true,
        disable_ir: false,
    };
    boot.library_db.set_configured_song_roots(&[disabled]).unwrap();
    assert!(query.resolve().is_none());
}

#[test]
fn lookup_hides_private_duplicates_and_fails_closed_on_invalid_settings() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let private = data.paths.data_dir.join("private");
    let (mut query, _) = import(&mut boot, &data.paths.data_dir.join("public"));
    import(&mut boot, &private);
    assert!(query.resolve().is_some());

    query.blocked_roots.push(PathEntry {
        path: private.to_string_lossy().into_owned(),
        enabled: true,
        recursive: true,
        disable_ir: true,
    });
    let assert_no_probe = |query: &Snapshot| {
        assert!(query.resolve_with(|_| panic!("unexpected chart or archive access")).is_none());
    };
    assert_no_probe(&query);
    boot.app_config.songs.roots.clone_from(&query.blocked_roots);
    save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
    assert_no_probe(&query);
    query.blocked_roots.clear();
    assert_no_probe(&query);
    boot.app_config.songs.roots.clear();
    save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
    assert!(query.resolve().is_some());
    fs::write(&data.paths.config_toml, "[").unwrap();
    assert_no_probe(&query);
}

#[test]
fn playback_rechecks_the_loaded_source_after_a_rescan_changes_its_hash() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let original = data.paths.data_dir.join("original");
    let path = original.join("song.bms");
    let (mut play, _) = import(&mut boot, &original);
    let (lookup, _) = import(&mut boot, &data.paths.data_dir.join("copy"));
    play.play_source = Some(path.clone().into());
    assert!(play.resolve().is_some());

    // A title edit and reimport before READY leave only the other copy under
    // the loaded hash. A plain lookup should still succeed for that copy.
    fs::write(&path, b"#TITLE Changed\n#BPM 120\n#00111:01\n").unwrap();
    import_chart_file(&mut boot.library_db, &path, None, None, 2).unwrap();
    play.blocked_roots.push(PathEntry {
        path: original.to_string_lossy().into_owned(),
        enabled: true,
        recursive: true,
        disable_ir: true,
    });
    assert!(play.resolve_with(|_| panic!("excluded by active settings")).is_none());

    // An external process can also save the exclusion while the worker checks
    // the readability of the remaining copy.
    boot.app_config.songs.roots = std::mem::take(&mut play.blocked_roots);
    let result = play.resolve_with(|source| {
        assert!(source.path.ends_with("copy/song.bms"));
        save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
        source.readable()
    });
    assert!(result.is_none());
    assert!(lookup.resolve().is_some());
    assert!(play.resolve_with(|_| panic!("excluded by saved settings")).is_none());
}

#[test]
fn playback_still_checks_other_copies_when_the_loaded_source_is_public() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let public = data.paths.data_dir.join("public");
    let private = data.paths.data_dir.join("private");
    let (mut play, _) = import(&mut boot, &public);
    import(&mut boot, &private);
    play.play_source = Some(public.join("song.bms").into());
    play.blocked_roots.push(PathEntry {
        path: private.to_string_lossy().into_owned(),
        enabled: false,
        recursive: true,
        disable_ir: true,
    });
    boot.library_db.set_configured_song_roots(&play.blocked_roots).unwrap();
    assert!(play.resolve_with(|_| panic!("private copy in disabled root")).is_none());
    play.blocked_roots.clear();
    assert!(play.resolve().is_some());
}

#[test]
fn playback_rechecks_copies_registered_while_verifying_the_source() {
    for saved_only in [false, true] {
        let data = ProfileTestDir::new();
        let mut boot = data.boot();
        let public = data.paths.data_dir.join("public");
        let private = data.paths.data_dir.join("private");
        let (mut play, _) = import(&mut boot, &public);
        play.play_source = Some(public.join("song.bms").into());
        let excluded = PathEntry {
            path: private.to_string_lossy().into_owned(),
            enabled: false,
            recursive: true,
            disable_ir: true,
        };
        if saved_only {
            boot.app_config.songs.roots.push(excluded);
            save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
        } else {
            play.blocked_roots.push(excluded);
        }
        assert!(play.resolve().is_some());
        let result = play.resolve_with(|source| {
            import(&mut boot, &private);
            source.readable()
        });
        assert!(result.is_none());
        assert!(play.resolve().is_none());
    }
}

#[test]
fn lookup_allows_a_new_public_copy_without_reopening_the_source() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let (query, _) = import(&mut boot, &data.paths.data_dir.join("first"));
    let mut probes = 0;
    let result = query.resolve_with(|source| {
        probes += 1;
        import(&mut boot, &data.paths.data_dir.join("second"));
        source.readable()
    });
    assert_eq!(result.unwrap().title, "Example");
    assert_eq!(probes, 1);
}

#[test]
fn lookup_rejects_a_source_replaced_during_the_check() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let (query, _) = import(&mut boot, &data.paths.data_dir.join("songs"));
    let result = query.resolve_with(|source| {
        assert!(source.readable());
        fs::write(&source.path, b"#TITLE Replaced\n#BPM 120\n#00111:01\n").unwrap();
        import_chart_file(&mut boot.library_db, &source.path, None, None, 2).unwrap();
        true
    });
    assert!(result.is_none());
    assert!(query.resolve().is_none());
}

#[test]
fn lookup_honors_exclusions_saved_during_the_readability_check() {
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let dir = data.paths.data_dir.join("songs");
    let (query, _) = import(&mut boot, &dir);
    let mut checked = false;
    let result = query.resolve_with(|source| {
        checked = true;
        boot.app_config.songs.roots.push(PathEntry {
            path: dir.to_string_lossy().into_owned(),
            enabled: true,
            recursive: true,
            disable_ir: true,
        });
        save_app_config(&data.paths.config_toml, &boot.app_config).unwrap();
        source.readable()
    });
    assert!(checked);
    assert!(result.is_none());
}
