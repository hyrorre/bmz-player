use super::*;
use std::fs;

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn only_the_caches_bmz_makes_again_are_removed() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path();
    write(&cache.join("song-archive-assets/source/generation/banner.png"), &[0; 100]);
    write(&cache.join("song-archive-assets/source/generation/sub/preview.ogg"), &[0; 20]);
    write(&cache.join("system-bgm-loudness-v1.json"), &[0; 3]);
    // A cache folder shared with other apps keeps everything else.
    write(&cache.join("other-app/data.bin"), b"keep");
    write(&cache.join("notes.txt"), b"keep");
    write(&cache.join("updates/not-a-version/file"), b"keep");

    let result = clean_cache(cache, "1.0.0");
    assert_eq!(result, CacheCleanup { removed_bytes: 123, failures: Vec::new() });
    assert!(!cache.join("song-archive-assets").exists());
    assert!(!cache.join("system-bgm-loudness-v1.json").exists());
    assert_eq!(fs::read(cache.join("other-app/data.bin")).unwrap(), b"keep");
    assert_eq!(fs::read(cache.join("notes.txt")).unwrap(), b"keep");
    assert_eq!(fs::read(cache.join("updates/not-a-version/file")).unwrap(), b"keep");
    let left: Vec<_> = fs::read_dir(cache).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 3, "{left:?}");

    // Nothing left to remove.
    assert_eq!(clean_cache(cache, "1.0.0"), CacheCleanup::default());
}

#[test]
fn a_cleanup_that_stopped_half_way_is_finished() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path();
    let pending = cache.join(format!("{DELETING_PREFIX}1-0")).join(PENDING_ASSETS);
    write(&pending.join("source/a.png"), &[0; 7]);
    let result = clean_cache(cache, "1.0.0");
    assert_eq!(result.removed_bytes, 7);
    assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
}

#[test]
fn similar_names_and_regular_files_in_a_shared_cache_survive_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path();
    let suffixes = [
        "",
        "notes",
        "1",
        "1-",
        "0-0",
        "+1-0",
        "01-0",
        "1-00",
        "1-+2",
        "1-2-backup",
        "4294967296-0",
        "1-18446744073709551616",
    ];
    for suffix in suffixes {
        write(&cache.join(format!("{DELETING_PREFIX}{suffix}/notes.txt")), b"keep");
    }
    let file = cache.join(format!("{DELETING_PREFIX}42-0"));
    write(&file, b"keep");
    let unmarked = cache.join(format!("{DELETING_PREFIX}42-1/source/banner.png"));
    write(&unmarked, b"keep");
    let marked = cache.join(format!("{DELETING_PREFIX}42-2"));
    write(&marked.join(PENDING_ASSETS).join("source/banner.png"), b"old");
    write(&marked.join("notes.txt"), b"keep");

    let result = clean_cache(cache, "1.0.0");
    assert_eq!(result, CacheCleanup { removed_bytes: 3, failures: Vec::new() });
    assert_eq!(fs::read(unmarked).unwrap(), b"keep");
    assert!(!marked.join(PENDING_ASSETS).exists());
    assert_eq!(fs::read(marked.join("notes.txt")).unwrap(), b"keep");
    assert_eq!(fs::read(file).unwrap(), b"keep");
    for suffix in suffixes {
        assert_eq!(
            fs::read(cache.join(format!("{DELETING_PREFIX}{suffix}/notes.txt"))).unwrap(),
            b"keep"
        );
    }
}

#[test]
fn a_missing_cache_folder_is_nothing_to_do() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(clean_cache(&temp.path().join("missing"), "1.0.0"), CacheCleanup::default());
}

#[cfg(unix)]
#[test]
fn links_are_never_followed() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    let elsewhere = temp.path().join("elsewhere");
    write(&elsewhere.join("song.bms"), b"keep");
    fs::create_dir_all(&cache).unwrap();
    // A link in place of the asset folder is not BMZ's to empty.
    std::os::unix::fs::symlink(&elsewhere, cache.join("song-archive-assets")).unwrap();
    let similar_link = cache.join(format!("{DELETING_PREFIX}1-0"));
    std::os::unix::fs::symlink(&elsewhere, &similar_link).unwrap();
    let loudness = cache.join("system-bgm-loudness-v1.json");
    std::os::unix::fs::symlink(elsewhere.join("song.bms"), &loudness).unwrap();
    assert_eq!(clean_cache(&cache, "1.0.0"), CacheCleanup::default());
    assert!(loudness.is_symlink());
    assert!(similar_link.is_symlink());
    assert_eq!(fs::read(elsewhere.join("song.bms")).unwrap(), b"keep");
    // A link inside it goes; what it points to stays.
    fs::remove_file(cache.join("song-archive-assets")).unwrap();
    write(&cache.join("song-archive-assets/source/a.png"), &[0; 5]);
    std::os::unix::fs::symlink(&elsewhere, cache.join("song-archive-assets/source/link")).unwrap();
    assert_eq!(clean_cache(&cache, "1.0.0").removed_bytes, 5);
    assert!(!cache.join("song-archive-assets").exists());
    assert_eq!(fs::read(elsewhere.join("song.bms")).unwrap(), b"keep");
}

#[cfg(windows)]
#[test]
fn junctions_are_kept_and_excluded_from_cleanup_and_size_totals() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    let outside = temp.path().join("outside");
    write(&outside.join("song.bms"), b"keep");
    write(&outside.join(PENDING_ASSETS).join("banner.png"), b"keep");
    let junction = |path: &Path| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let status = std::process::Command::new("cmd")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(path)
            .arg(&outside)
            .status()
            .unwrap();
        assert!(status.success(), "failed to create {}", path.display());
    };
    let pending = cache.join(deleting_dir_name(1, 2)).join(PENDING_ASSETS);
    let links = [
        cache.join(crate::song_archive::ASSET_CACHE_DIR),
        cache.join(deleting_dir_name(1, 0)),
        cache.join(deleting_dir_name(1, 1)).join(PENDING_ASSETS),
        pending.join("nested"),
        cache.join("updates"),
        cache.join("system-bgm-loudness-v1.json"),
    ];
    for path in &links {
        junction(path);
    }
    write(&pending.join("banner.png"), b"old");
    assert_eq!(tree_size(&cache), 3);
    let result = clean_cache(&cache, "1.0.0");
    assert_eq!(result.removed_bytes, 3);
    assert!(result.failures.iter().any(|message| message.contains("nested")));
    assert!(!pending.join("banner.png").exists());
    for path in links {
        assert!(is_link_or_reparse_point(&fs::symlink_metadata(&path).unwrap()));
    }
    assert_eq!(fs::read(outside.join("song.bms")).unwrap(), b"keep");
    assert_eq!(fs::read(outside.join(PENDING_ASSETS).join("banner.png")).unwrap(), b"keep");
}
