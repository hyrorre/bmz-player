use std::path::{Path, PathBuf};

/// Resolve only the container of an archive locator, never the virtual entry.
pub fn canonical_chart_path(path: &Path) -> anyhow::Result<PathBuf> {
    resolve_chart_path(path, true)
}

/// Song scans preserve a file symlink's name and asset directory. In
/// particular, a .pms alias for a .bms file is a distinct chart.
pub(crate) fn export_chart_path(path: &Path) -> anyhow::Result<PathBuf> {
    resolve_chart_path(path, false)
}

fn resolve_chart_path(path: &Path, follow_links: bool) -> anyhow::Result<PathBuf> {
    let locator = crate::chart_source::ChartLocator::parse(path)?;
    if !locator.is_archive() && crate::chart_source::is_archive_file(locator.container_path()) {
        anyhow::bail!(
            "An archive contains multiple charts. Add its folder with `bmz-player songs load`, then select a chart, or specify archive.zip!/folder/chart.bms: {}",
            path.display()
        );
    }
    let path = if follow_links {
        locator.canonicalize()?.to_path_buf()
    } else {
        std::path::absolute(locator.to_path_buf())?
    };
    anyhow::ensure!(
        crate::storage::scan::is_chart_file(&path),
        "unsupported chart extension: {}",
        path.display()
    );
    Ok(path)
}

/// Synchronous source validation for workers. Select keeps an asynchronously refreshed stamp.
pub(crate) fn archive_asset_stamp(folder: &str) -> Option<String> {
    let locator = crate::chart_source::ChartLocator::parse(Path::new(folder)).ok()?;
    locator
        .is_archive()
        .then(|| format!("{:?}", crate::song_archive::metadata_stamp(locator.container_path())))
}

pub(crate) fn asset_cache_key(folder: &str, file: &str) -> String {
    asset_cache_key_with_stamp(folder, file, archive_asset_stamp(folder).as_deref())
}

pub(crate) fn asset_cache_key_with_stamp(folder: &str, file: &str, stamp: Option<&str>) -> String {
    match stamp {
        Some(stamp) => format!(
            "archive-asset|{}",
            serde_json::to_string(&(folder, file, stamp)).expect("string tuple")
        ),
        None => serde_json::to_string(&(folder, file)).expect("string tuple"),
    }
}

/// Called exclusively by asset workers. A changed source never fills an older cache key.
pub(crate) fn resolve_cached_asset(
    key: &str,
    cache_root: &Path,
    preview: bool,
) -> anyhow::Result<Option<PathBuf>> {
    let (folder, file) = if let Some(encoded) = key.strip_prefix("archive-asset|") {
        let (folder, file, _): (String, String, String) = serde_json::from_str(encoded)?;
        anyhow::ensure!(
            asset_cache_key(&folder, &file) == key,
            "archive changed before asset load"
        );
        (folder, file)
    } else {
        serde_json::from_str(key)?
    };
    let locator = crate::chart_source::ChartLocator::parse(Path::new(&folder))?;
    if let crate::chart_source::ChartLocator::Archive { container, entry } = &locator {
        let path = resolve_archive_asset(container, entry, &file, cache_root, preview)?;
        anyhow::ensure!(
            asset_cache_key(&folder, &file) == key,
            "archive changed during asset load"
        );
        return Ok(path);
    }
    let folder = locator.container_path();
    Ok(if preview {
        resolve_preview_file(folder, &file)
    } else {
        resolve_chart_asset_path(&folder.to_string_lossy(), &file)
    })
}

/// Concurrent Select asset extractions; each may decode a solid archive prefix.
const ARCHIVE_ASSET_WORKERS: usize = 2;
static ARCHIVE_ASSET_SLOTS: (std::sync::Mutex<usize>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());

struct ArchiveAssetSlot;
impl ArchiveAssetSlot {
    fn acquire() -> Self {
        let (count, ready) = &ARCHIVE_ASSET_SLOTS;
        let mut count = ready
            .wait_while(count.lock().unwrap_or_else(|e| e.into_inner()), |count| {
                *count >= ARCHIVE_ASSET_WORKERS
            })
            .unwrap_or_else(|e| e.into_inner());
        *count += 1;
        Self
    }
}
impl Drop for ArchiveAssetSlot {
    fn drop(&mut self) {
        let (count, ready) = &ARCHIVE_ASSET_SLOTS;
        *count.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        ready.notify_one();
    }
}

/// Select images and previews need one entry; extracting the whole archive here would
/// let cursor movement fill the disk with every pack scrolled past.
fn resolve_archive_asset(
    container: &Path,
    folder: &str,
    file: &str,
    cache_root: &Path,
    preview: bool,
) -> anyhow::Result<Option<PathBuf>> {
    let _slot = ArchiveAssetSlot::acquire();
    let control = crate::song_archive::ArchiveControl::default();
    let index = crate::song_archive::inspect(container, &control)?;
    let Some(entry) = archive_asset_entry(&index, folder, file, preview)? else {
        return Ok(None);
    };
    crate::song_archive::materialize_entry(
        container,
        &index.generation,
        &entry,
        cache_root,
        &control,
    )
    .map(Some)
}

/// Mirror resolve_chart_asset_path/resolve_preview_file over the archive index.
pub(crate) fn archive_asset_entry(
    index: &crate::song_archive::ArchiveIndex,
    folder: &str,
    relative: &str,
    preview: bool,
) -> anyhow::Result<Option<String>> {
    let exists = |name: &str| {
        index.entries.iter().any(|candidate| !candidate.is_directory && candidate.name == name)
    };
    // A chart entry stands for its folder, like the parent of a chart file.
    let folder = if exists(folder) {
        folder.rsplit_once('/').map_or("", |(parent, _)| parent)
    } else {
        folder
    };
    let relative = relative.trim();
    if !relative.is_empty() {
        anyhow::ensure!(
            !relative.contains(':')
                && !relative.contains('\0')
                && !relative.starts_with(['/', '\\']),
            "unsafe archive asset: {relative}"
        );
        // A chart at the archive root has an empty folder; "/name" would read as absolute.
        let joined =
            if folder.is_empty() { relative.to_owned() } else { format!("{folder}/{relative}") };
        let name = crate::chart_source::normalize_entry(&joined)?;
        if exists(&name) {
            return Ok(Some(name));
        }
        // Rank all extensions in one pass. Large packs can have thousands of
        // Unicode names, so fold each entry at most once per asset lookup.
        let extensions = if preview { PREVIEW_AUDIO_EXTENSIONS } else { CHART_IMAGE_EXTENSIONS };
        let mut candidates = vec![(name.clone(), name.to_lowercase())];
        let (parent, file) = name.rsplit_once('/').unwrap_or(("", name.as_str()));
        if let Some(stem) = Path::new(file).file_stem().and_then(|stem| stem.to_str()) {
            for extension in extensions {
                let candidate = if parent.is_empty() {
                    format!("{stem}.{extension}")
                } else {
                    format!("{parent}/{stem}.{extension}")
                };
                let folded = candidate.to_lowercase();
                candidates.push((candidate, folded));
            }
        }
        let best = index
            .entries
            .iter()
            .filter(|e| !e.is_directory)
            .filter_map(|entry| {
                let actual = &entry.name;
                let folded = (!actual.is_ascii()).then(|| actual.to_lowercase());
                let rank = candidates.iter().position(|(_, wanted)| {
                    folded
                        .as_ref()
                        .map_or_else(|| actual.eq_ignore_ascii_case(wanted), |s| s == wanted)
                })?;
                Some((rank, actual != &candidates[rank].0, actual))
            })
            .min();
        if let Some((_, _, actual)) = best {
            return Ok(Some(actual.clone()));
        }
    }
    if !preview {
        return Ok(None);
    }
    let prefix = if folder.is_empty() { String::new() } else { format!("{folder}/") };
    Ok(index
        .entries
        .iter()
        .filter(|candidate| !candidate.is_directory)
        .filter_map(|candidate| candidate.name.strip_prefix(&prefix).map(|name| (candidate, name)))
        .filter(|(_, name)| {
            !name.contains('/') && is_preview_audio_file(Path::new(name), "preview")
        })
        .min_by_key(|(_, name)| preview_sort_key(Path::new(name)))
        .map(|(candidate, _)| candidate.name.clone()))
}

/// beatoraja's image order, then WebP as a BMZ extension.
pub(crate) const CHART_IMAGE_EXTENSIONS: &[&str] =
    &["jpg", "jpeg", "gif", "bmp", "png", "tga", "webp"];
pub(crate) const PREVIEW_AUDIO_EXTENSIONS: &[&str] = &["wav", "ogg", "mp3", "flac"];

#[cfg(test)]
pub(crate) mod archive_tests;

/// BMS ヘッダで指定された相対パスを曲フォルダ基準で解決する。
/// 書庫内の譜面では、読み込み済みの書庫一覧から仮想パスを返す。
pub fn resolve_chart_asset_path(folder_path: &str, relative: &str) -> Option<PathBuf> {
    let folder = Path::new(folder_path);
    resolve_header_asset(
        &bmz_song_resource::FileResolver::for_chart(folder),
        folder,
        relative,
        CHART_IMAGE_EXTENSIONS,
    )
}

pub fn normalize_preview_file(chart_path: &Path, preview_file: &str) -> String {
    normalize_preview_file_with_fallback(chart_path, preview_file, &Default::default())
}

/// Only keep the small set of preview declarations per song during a scan.
/// Keeping every folder's full WAV index until the root finishes is unbounded.
#[derive(Default)]
pub(crate) struct ScanPreviews {
    declared: std::sync::Mutex<std::collections::HashMap<String, Option<PathBuf>>>,
    fallback: std::sync::OnceLock<Option<PathBuf>>,
}

pub(crate) fn normalize_preview_file_with_fallback(
    chart_path: &Path,
    preview_file: &str,
    cache: &ScanPreviews,
) -> String {
    let Some(folder) = chart_path.parent() else {
        return preview_file.trim().to_string();
    };
    let preview_file = preview_file.trim();
    let declared = if preview_file.is_empty() {
        None
    } else {
        cache
            .declared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(preview_file.to_owned())
            .or_insert_with(|| resolve_declared_preview_file(folder, preview_file))
            .clone()
    };
    declared
        .as_ref()
        .or_else(|| {
            cache
                .fallback
                .get_or_init(|| find_preview_prefix_audio_file(folder, "preview"))
                .as_ref()
        })
        .and_then(|path| relative_to_folder(folder, path))
        .unwrap_or_else(|| preview_file.to_string())
}

pub fn resolve_preview_file(folder: &Path, preview_file: &str) -> Option<PathBuf> {
    resolve_declared_preview_file(folder, preview_file)
        .or_else(|| find_preview_prefix_audio_file(folder, "preview"))
}

pub(crate) fn resolve_declared_preview_file(folder: &Path, preview_file: &str) -> Option<PathBuf> {
    resolve_header_asset(
        &bmz_song_resource::FileResolver::for_chart(folder),
        folder,
        preview_file,
        PREVIEW_AUDIO_EXTENSIONS,
    )
}

pub(crate) fn resolve_header_asset(
    resolver: &bmz_song_resource::FileResolver,
    folder: &Path,
    relative: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    let relative = relative.trim();
    if relative.is_empty() {
        return None;
    }
    let base = if std::path::MAIN_SEPARATOR == '\\' {
        folder.join(relative)
    } else {
        folder.join(relative.replace('\\', "/"))
    };
    resolver.resolve(&base).or_else(|| {
        extensions.iter().find_map(|extension| resolver.resolve(&base.with_extension(extension)))
    })
}

pub(crate) fn find_preview_prefix_audio_file(folder: &Path, prefix: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        // Match the name before any stat: a song folder holds hundreds of key sounds,
        // and this runs for every chart without a usable #PREVIEW during a scan.
        if !is_preview_audio_file(&path, prefix) || !path.is_file() {
            continue;
        }
        candidates.push(path);
    }
    candidates.sort_by_cached_key(|path| (preview_sort_key(path), path.clone()));
    candidates.into_iter().next()
}

pub(crate) fn is_preview_audio_file(path: &Path, prefix: &str) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if !name.get(..prefix.len()).is_some_and(|s| s.eq_ignore_ascii_case(prefix)) {
        return false;
    }
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };
    PREVIEW_AUDIO_EXTENSIONS.iter().any(|candidate| extension.eq_ignore_ascii_case(candidate))
}

pub(crate) fn preview_sort_key(path: &Path) -> (String, usize, String) {
    let stem =
        path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default().to_ascii_lowercase();
    let name =
        path.file_name().and_then(|name| name.to_str()).unwrap_or_default().to_ascii_lowercase();
    let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default();
    let extension_rank = PREVIEW_AUDIO_EXTENSIONS
        .iter()
        .position(|candidate| extension.eq_ignore_ascii_case(candidate))
        .unwrap_or(PREVIEW_AUDIO_EXTENSIONS.len());
    (stem, extension_rank, name)
}

fn relative_to_folder(folder: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(folder).ok().map(|relative| relative.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(unix)]
    #[test]
    fn native_asset_keys_keep_pipes_in_folders_and_filenames() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("A|B");
        fs::create_dir(&folder).unwrap();
        for (file, preview) in [("stage|1.png", false), ("listen|1.wav", true)] {
            let path = folder.join(file);
            fs::write(&path, []).unwrap();
            let key = asset_cache_key(folder.to_str().unwrap(), file);
            assert_ne!(
                key,
                asset_cache_key(dir.path().join("A").to_str().unwrap(), &format!("B|{file}"))
            );
            assert_eq!(resolve_cached_asset(&key, dir.path(), preview).unwrap(), Some(path));
        }
    }

    #[test]
    fn resource_case_archive_headers_cannot_resolve_host_files() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("pack.zip!/song");
        let host = temp.path().join("Host.png");
        fs::write(&host, []).unwrap();
        for request in
            [host.to_string_lossy().into_owned(), host.to_string_lossy().replace('/', "\\")]
        {
            assert!(resolve_chart_asset_path(folder.to_str().unwrap(), &request).is_none());
            assert!(resolve_declared_preview_file(&folder, &request).is_none());
        }
    }

    #[test]
    fn resolves_relative_path_under_folder() {
        let temp = tempfile::Builder::new().prefix("bmz-chart-asset-").tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let image = dir.join("stage.png");
        fs::write(&image, b"png").unwrap();

        let got = resolve_chart_asset_path(dir.to_str().unwrap(), "stage.png");
        assert_eq!(got.as_deref(), Some(image.as_path()));
    }

    #[test]
    fn empty_or_missing_paths_return_none() {
        let temp = tempfile::Builder::new().prefix("bmz-chart-asset-empty-").tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        assert!(resolve_chart_asset_path(dir.to_str().unwrap(), "").is_none());
        assert!(resolve_chart_asset_path(dir.to_str().unwrap(), "missing.png").is_none());
    }

    #[test]
    fn resolves_chart_meta_image_by_same_stem_extension() {
        let temp = temp_dir("meta-image-extension");
        let dir = temp.path().to_path_buf();
        let stage = dir.join("stage.png");
        fs::write(&stage, b"png").unwrap();

        let got = resolve_chart_asset_path(dir.to_str().unwrap(), "stage.bmp");

        assert_eq!(got.as_deref(), Some(stage.as_path()));
    }

    #[test]
    fn resolves_chart_meta_image_to_webp_after_beatoraja_extensions() {
        let temp = temp_dir("meta-image-webp");
        let dir = temp.path().to_path_buf();
        let stage = dir.join("stage.webp");
        fs::write(&stage, b"webp").unwrap();
        fs::write(dir.join("banner.webp"), b"webp").unwrap();
        let banner = dir.join("banner.png");
        fs::write(&banner, b"png").unwrap();

        let stage_got = resolve_chart_asset_path(dir.to_str().unwrap(), "stage.bmp");
        let banner_got = resolve_chart_asset_path(dir.to_str().unwrap(), "banner.jpg");

        assert_eq!(stage_got.as_deref(), Some(stage.as_path()));
        assert_eq!(banner_got.as_deref(), Some(banner.as_path()));
    }

    #[test]
    fn resolves_chart_meta_images_from_bga_compat_fixture() {
        let root = repo_root().join("data/songs/bga-compat");

        assert_eq!(
            fixture_relative(resolve_chart_asset_path(root.to_str().unwrap(), "stage.bmp")),
            Some("stage.png".to_string())
        );
        assert_eq!(
            fixture_relative(resolve_chart_asset_path(root.to_str().unwrap(), "banner.jpg")),
            Some("banner.gif".to_string())
        );
        assert_eq!(
            fixture_relative(resolve_chart_asset_path(root.to_str().unwrap(), "back.bmp")),
            Some("back.tga".to_string())
        );
    }

    #[test]
    fn normalizes_preview_to_existing_audio_extension() {
        let temp = temp_dir("preview-extension");
        let dir = temp.path().to_path_buf();
        fs::write(dir.join("_Preview.ogg"), b"ogg").unwrap();

        let got = normalize_preview_file(&dir.join("song.bms"), "_Preview.wav");

        assert_eq!(got, "_Preview.ogg");
    }

    #[test]
    fn finds_preview_prefix_audio_when_header_is_empty() {
        let temp = temp_dir("preview-prefix");
        let dir = temp.path().to_path_buf();
        fs::write(dir.join("preview.ogg"), b"ogg").unwrap();

        let got = normalize_preview_file(&dir.join("song.bms"), "");

        assert_eq!(got, "preview.ogg");
    }

    #[test]
    fn ignores_non_prefix_preview_when_header_is_empty() {
        let temp = temp_dir("preview-prefix-only");
        let dir = temp.path().to_path_buf();
        fs::write(dir.join("_Preview.ogg"), b"ogg").unwrap();

        let got = normalize_preview_file(&dir.join("song.bms"), "");

        assert_eq!(got, "");
    }

    #[test]
    fn scan_preview_caches_absence_and_still_resolves_a_declared_file() {
        let temp = temp_dir("scan-preview");
        let dir = temp.path();
        let fallback = Default::default();
        assert_eq!(normalize_preview_file_with_fallback(&dir.join("a.bms"), "", &fallback), "");

        fs::write(dir.join("preview.ogg"), b"ogg").unwrap();
        fs::write(dir.join("custom.ogg"), b"ogg").unwrap();
        assert_eq!(normalize_preview_file_with_fallback(&dir.join("b.bms"), "", &fallback), "");
        assert_eq!(
            normalize_preview_file_with_fallback(&dir.join("b.bms"), "custom.wav", &fallback),
            "custom.ogg"
        );
        assert_eq!(normalize_preview_file(&dir.join("b.bms"), ""), "preview.ogg");
        fs::remove_file(dir.join("custom.ogg")).unwrap();
        assert_eq!(
            normalize_preview_file_with_fallback(&dir.join("c.bms"), "custom.wav", &fallback),
            "custom.ogg"
        );
        assert_eq!(normalize_preview_file(&dir.join("c.bms"), "custom.wav"), "preview.ogg");
    }

    fn temp_dir(label: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(&format!("bmz-chart-asset-{label}-")).tempdir().unwrap()
    }

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn fixture_relative(path: Option<PathBuf>) -> Option<String> {
        path.and_then(|path| {
            path.strip_prefix(repo_root().join("data/songs/bga-compat"))
                .ok()
                .map(|relative| relative.to_string_lossy().replace('\\', "/"))
        })
    }
}
