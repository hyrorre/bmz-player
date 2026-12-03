use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use everything_ipc::wm::{EverythingClient, FileInfo, RequestFlags};

use super::discovery::{
    ChartDiscovery, ChartFileEntry, DiscoveredArchive, discover_archive_charts_with,
    enclosing_song_folders, folder_has_loose_chart, is_chart_file_name, is_document_file_name,
    is_excluded_name, record_discovery_issue, usize_to_u32,
};
use super::{ScanConfig, ScanDiscoveryBackend, ScanDiscoveryOperation, ScanPause};

const QUERY_TIMEOUT: Duration = Duration::from_secs(10);
const ARCHIVE_BATCH_SIZE: usize = 4;

/// Everything found nothing below the root: the root is empty or not indexed. Native
/// discovery takes over quietly, without reporting Everything as unavailable.
#[derive(Debug)]
pub(super) struct NoIndexedFiles;

impl std::fmt::Display for NoIndexedFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Everything returned no matching files")
    }
}

impl std::error::Error for NoIndexedFiles {}

pub(crate) fn indexed_merge_backup_dirs() -> Result<Vec<PathBuf>> {
    // These optional hints need only a bounded query. The separate IPC call used
    // to check readiness is synchronous and could stall the native traversal.
    let client = EverythingClient::new().context("Everything is not running")?;
    let query = format!("folder: wfn:{}", crate::song_merge::BACKUPS);
    let results = client
        .query_wait(&query)
        .request_flags(RequestFlags::Path | RequestFlags::FileName)
        .timeout(Duration::from_millis(500))
        .call()
        .context("Everything backup directory query failed")?;
    if results.len() != results.total_len() {
        bail!("Everything returned a partial backup directory list");
    }
    results
        .iter()
        .map(|item| {
            let parent = item.get_str(RequestFlags::Path).context("missing directory path")?;
            let name = item.get_str(RequestFlags::FileName).context("missing directory name")?;
            Ok(PathBuf::from(parent.to_os_string()).join(name.to_os_string()))
        })
        .collect()
}

pub(super) fn discover_chart_files_everything(
    root: &Path,
    recursive: bool,
    scan: &ScanConfig,
    pause: &ScanPause,
    mut on_discovered: impl FnMut(u32),
) -> Result<ChartDiscovery> {
    if !scan.follow_symlinks {
        bail!("Everything discovery cannot preserve follow_symlinks=false");
    }
    // Everything can briefly retain stale results. Opening the root first also
    // preserves the native backend's unreadable-root behavior.
    std::fs::read_dir(root)
        .with_context(|| format!("song root is not readable: {}", root.display()))?;

    let absolute_root = std::path::absolute(root)
        .with_context(|| format!("failed to make song root absolute: {}", root.display()))?;
    let query = everything_query(&absolute_root)?;
    // The background service alone does not answer searches; the Everything app must
    // be running in this session. Instances named like 1.5 alpha's "1.5a" are not found.
    let client = EverythingClient::new()
        .context("Everything is not running (the Everything service alone cannot search)")?;
    if !client.is_db_loaded() {
        bail!("Everything database is not loaded");
    }
    if !client.is_file_info_indexed(FileInfo::FileSize) {
        bail!("Everything file-size indexing is disabled");
    }
    if !client.is_file_info_indexed(FileInfo::DateModified) {
        bail!("Everything date-modified indexing is disabled");
    }

    let request_flags = RequestFlags::FileName
        | RequestFlags::Path
        | RequestFlags::Size
        | RequestFlags::DateModified;
    let results = client
        .query_wait(&query)
        .request_flags(request_flags)
        .timeout(QUERY_TIMEOUT)
        .call()
        .with_context(|| format!("Everything query failed: {query}"))?;

    if results.len() != results.total_len() {
        bail!(
            "Everything returned a partial result set ({}/{})",
            results.len(),
            results.total_len()
        );
    }
    // An empty result can also mean that the configured root is not indexed.
    // Native discovery is cheap for a genuinely empty root and is the safe fallback.
    if results.is_empty() {
        return Err(NoIndexedFiles.into());
    }

    let mut entries = Vec::new();
    let mut archive_paths = Vec::new();
    let mut document_folders = HashSet::new();
    let mut verified = HashMap::new();
    for item in results.iter() {
        let parent = item
            .get_str(RequestFlags::Path)
            .context("Everything result is missing its parent path")?;
        let file_name = item
            .get_str(RequestFlags::FileName)
            .context("Everything result is missing its file name")?;
        let absolute_path = PathBuf::from(parent.to_os_string()).join(file_name.to_os_string());
        let Some(relative_path) = path_relative_to_root(&absolute_path, &absolute_root) else {
            continue;
        };
        if !recursive && relative_path.parent().is_some_and(|parent| !parent.as_os_str().is_empty())
        {
            continue;
        }
        if relative_path
            .components()
            .any(|component| matches!(component, Component::Normal(name) if is_excluded_name(name)))
        {
            continue;
        }

        let name = relative_path.file_name().unwrap_or_default();
        let output_path =
            if root.is_absolute() { absolute_path } else { root.join(&relative_path) };
        if is_document_file_name(name) {
            if let Some(parent) = output_path.parent() {
                document_folders.insert(parent.to_path_buf());
            }
            continue;
        }
        if crate::chart_source::is_archive_file(&output_path) {
            if inside_song_folder(root, &relative_path, true, &mut verified) {
                continue;
            }
            archive_paths.push((entries.len(), output_path));
            continue;
        }
        if !is_chart_file_name(name)
            || inside_song_folder(root, &relative_path, false, &mut verified)
        {
            continue;
        }

        let file_size = item
            .get_size(RequestFlags::Size)
            .context("Everything result is missing its file size")?;
        let modified = item
            .get_time(RequestFlags::DateModified)
            .context("Everything result is missing its modified time")?;
        let filetime = ((modified.dwHighDateTime as u64) << 32) | modified.dwLowDateTime as u64;
        entries.push(ChartFileEntry {
            path: output_path,
            file_size,
            modified_at: crate::storage::common::chart_filetime_seconds(filetime),
            has_document: false,
        });
    }

    let mut discovery = ChartDiscovery {
        entries: Vec::new(),
        archives: Vec::new(),
        complete: true,
        issues: Vec::new(),
        root_readable: true,
        backend: ScanDiscoveryBackend::Everything,
        fallback_reason: None,
    };
    add_archive_entries(root, entries, &archive_paths, pause, &mut discovery);
    let entries = &mut discovery.entries;
    for entry in entries.iter_mut() {
        entry.has_document |=
            entry.path.parent().is_some_and(|parent| document_folders.contains(parent));
    }
    for count in 1..=usize_to_u32(entries.len()) {
        on_discovered(count);
    }

    tracing::debug!(
        version = ?client.get_version(),
        query_results = results.len(),
        charts = entries.len(),
        root = %root.display(),
        "Everything song discovery query complete"
    );

    Ok(discovery)
}

fn add_archive_entries(
    root: &Path,
    loose_entries: Vec<ChartFileEntry>,
    archive_paths: &[(usize, PathBuf)],
    pause: &ScanPause,
    discovery: &mut ChartDiscovery,
) {
    if archive_paths.is_empty() {
        discovery.entries = loose_entries;
        return;
    }

    let mut loose = loose_entries.into_iter();
    let mut previous_position = 0;
    // Limit concurrent reads and merge in query order, including errors and loose charts.
    for batch in archive_paths.chunks(ARCHIVE_BATCH_SIZE) {
        // A pause cancels the reads and repeats them after the scan resumes.
        let results = pause.par_map(batch, |(_, path)| {
            let epoch = pause.epoch();
            match discover_archive_charts_with(path, &pause.archive_control()) {
                Err(_) if pause.interrupted_since(epoch) => None,
                result => Some(result),
            }
        });
        for ((position, path), result) in batch.iter().zip(results) {
            discovery.entries.extend(loose.by_ref().take(position - previous_position));
            previous_position = *position;
            match result {
                Ok((charts, generation)) => {
                    discovery.entries.extend(charts);
                    discovery.archives.push(DiscoveredArchive { path: path.clone(), generation });
                }
                Err(error) => {
                    discovery.complete &= crate::song_archive::is_unsupported(&error);
                    record_discovery_issue(
                        &mut discovery.issues,
                        root,
                        path,
                        ScanDiscoveryOperation::ReadArchive,
                        std::io::Error::other(format!("{error:#}")),
                    );
                }
            }
        }
    }
    discovery.entries.extend(loose);
}

fn folder_key(path: &Path) -> String {
    crate::paths::normalize_library_path(&path.to_string_lossy()).to_lowercase()
}

fn inside_song_folder(
    root: &Path,
    relative: &Path,
    archive: bool,
    verified: &mut HashMap<String, bool>,
) -> bool {
    enclosing_song_folders(relative, archive).any(|ancestor| {
        // The index can still contain deleted charts or miss newly added ones.
        *verified
            .entry(folder_key(ancestor))
            .or_insert_with(|| folder_has_loose_chart(&root.join(ancestor)))
    })
}

fn everything_query(root: &Path) -> Result<String> {
    let mut root = root.to_string_lossy().replace('/', "\\");
    if root.contains('"') {
        bail!("song root contains a quote and cannot be used in an Everything query");
    }
    if !root.ends_with('\\') {
        root.push('\\');
    }
    let extensions = bmz_song_resource::ARCHIVE_EXTENSIONS
        .iter()
        .map(|extension| extension.rsplit('.').next().unwrap())
        .collect::<Vec<_>>()
        .join(";");
    Ok(format!(r#"file: "{root}" ext:bms;bme;bml;bmc;pms;bmson;txt;{extensions}"#))
}

fn path_relative_to_root(path: &Path, root: &Path) -> Option<PathBuf> {
    if let Ok(relative) = path.strip_prefix(root) {
        return Some(relative.to_path_buf());
    }

    // Windows paths are case-insensitive. Everything normally returns the same
    // casing as the configured root; this covers drive/root casing differences.
    let path_text = path.to_string_lossy().replace('/', "\\");
    let root_text = root.to_string_lossy().replace('/', "\\");
    let root_without_separator = root_text.trim_end_matches('\\');
    if !path_text.get(..root_without_separator.len())?.eq_ignore_ascii_case(root_without_separator)
    {
        return None;
    }
    let suffix = path_text.get(root_without_separator.len()..)?;
    if !suffix.is_empty() && !suffix.starts_with('\\') {
        return None;
    }
    Some(PathBuf::from(suffix.trim_start_matches('\\')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_batches_preserve_chart_order_and_report_read_failures() {
        use std::io::Write;

        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let mut paths = Vec::new();
        for index in 0..ARCHIVE_BATCH_SIZE + 1 {
            let path = root.join(format!("{index}.zip"));
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            zip.start_file("chart.bms", zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(b"#TITLE Test\n").unwrap();
            zip.finish().unwrap();
            paths.push((usize::from(index > 0), path));
        }
        let missing = root.join("missing.zip");
        paths.push((1, missing.clone()));
        let loose_path = root.join("loose.bms");
        let loose = ChartFileEntry {
            path: loose_path.clone(),
            file_size: 0,
            modified_at: 0,
            has_document: false,
        };
        let expected: Vec<_> = paths[..paths.len() - 1]
            .iter()
            .flat_map(|(_, path)| super::super::discovery::discover_archive_charts(path).unwrap().0)
            .map(|entry| entry.path)
            .collect();
        let mut discovery = ChartDiscovery { complete: true, ..Default::default() };
        add_archive_entries(root, vec![loose], &paths, &ScanPause::default(), &mut discovery);
        let mut expected = expected;
        expected.insert(1, loose_path);
        assert_eq!(
            discovery.entries.iter().map(|entry| &entry.path).collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>()
        );
        assert_eq!(discovery.archives.len(), ARCHIVE_BATCH_SIZE + 1);
        assert_eq!(discovery.issues.len(), 1);
        assert!(!discovery.complete);
    }

    #[test]
    #[ignore = "requires BMZ_ARCHIVE_BENCH_DIR with song archives"]
    fn archive_batches_timing() {
        let root = PathBuf::from(std::env::var_os("BMZ_ARCHIVE_BENCH_DIR").unwrap());
        let mut paths: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|item| item.unwrap().path())
            .filter(|path| crate::chart_source::is_archive_file(path))
            .map(|path| (0, path))
            .collect();
        paths.sort_unstable();
        assert!(!paths.is_empty());

        let mut discovery = ChartDiscovery { complete: true, ..Default::default() };
        let started = std::time::Instant::now();
        add_archive_entries(&root, Vec::new(), &paths, &ScanPause::default(), &mut discovery);
        eprintln!(
            "archive listing: {:.3} ms, {} charts, {} archives, {} issues",
            started.elapsed().as_secs_f64() * 1000.0,
            discovery.entries.len(),
            discovery.archives.len(),
            discovery.issues.len()
        );
        assert!(!discovery.entries.is_empty());
    }

    #[test]
    fn song_folder_filter_keeps_direct_charts_and_ignores_stale_index_matches() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        std::fs::create_dir(path.join("Song")).unwrap();
        std::fs::create_dir(path.join("Stale")).unwrap();
        std::fs::write(path.join("Song/a.bms"), "").unwrap();
        let mut verified = HashMap::new();
        let mut excluded = |relative: &str, archive| {
            inside_song_folder(path, Path::new(relative), archive, &mut verified)
        };
        assert!(!excluded("SONG/a.bms", false));
        assert!(excluded("Song/nested/b.bms", false));
        assert!(excluded("Song/pack.zip", true));
        assert!(excluded("Song/nested/pack.zip", true));
        assert!(!excluded("Song-other/pack.zip", true));
        assert!(!excluded("Stale/nested/b.bms", false));
        assert!(!excluded("Stale/pack.zip", true));
    }

    #[test]
    fn query_quotes_root_and_adds_trailing_separator() {
        assert_eq!(
            everything_query(Path::new(r"G:\BMS")).unwrap(),
            r#"file: "G:\BMS\" ext:bms;bme;bml;bmc;pms;bmson;txt;zip;rar;7z;7zip;gz;tgz;lzh;lha"#
        );
    }

    #[test]
    fn relative_path_comparison_is_case_insensitive() {
        assert_eq!(
            path_relative_to_root(Path::new(r"g:\bms\Folder\song.bms"), Path::new(r"G:\BMS")),
            Some(PathBuf::from(r"Folder\song.bms"))
        );
        assert_eq!(
            path_relative_to_root(Path::new(r"G:\BMS-old\song.bms"), Path::new(r"G:\BMS")),
            None
        );
    }
}
