use std::path::Path;

use anyhow::{Context, Result, bail};
use bmz_chart::import::BmsTextEncoding;
use sha2::{Digest, Sha256};

use crate::cli::SongsCommand;
use crate::config::app_config::{AppConfig, PathEntry};
use crate::config::load::load_app_config;
use crate::config::save::update_app_config;
use crate::paths::display_library_path as display_path;
use crate::paths::{AppPaths, normalize_library_path, resolve_app_paths};
use crate::storage::library_db::LibraryDatabase;
use crate::storage::migration::migrate_library_db;
use crate::storage::scan::{
    ScanPause, ScanProgress, ScanReport, scan_song_roots, scan_song_roots_with_pause,
};

pub fn run_songs_command(cmd: SongsCommand) -> Result<()> {
    let app_paths = resolve_app_paths()?;
    run_songs_command_with_paths(cmd, &app_paths)
}

pub fn run_songs_command_with_paths(cmd: SongsCommand, app_paths: &AppPaths) -> Result<()> {
    match cmd {
        SongsCommand::DownloadPlan { package, hash, parents, prefer_roots } => {
            use crate::storage::common::hex_to_hash;
            let identity = match hash.len() {
                32 => crate::song_download::ChartDownloadIdentity {
                    md5: Some(hex_to_hash(&hash)?),
                    sha256: None,
                },
                64 => crate::song_download::ChartDownloadIdentity {
                    md5: None,
                    sha256: Some(hex_to_hash(&hash)?),
                },
                _ => bail!("expected MD5 or SHA-256"),
            };
            let config = load_app_config(&app_paths.config_toml)?;
            let db = LibraryDatabase::open_read_only(&app_paths.library_db)?;
            let prefer_roots = if prefer_roots.is_empty() {
                config.downloads.merge_prefer_roots
            } else {
                prefer_roots
            };
            let plan = crate::song_download::plan_package(
                &db,
                &config.songs.roots,
                &identity,
                &parents,
                Path::new(&package),
                &prefer_roots,
            )?;
            println!("{}", serde_json::to_string_pretty(&plan)?);
            plan.ready()
        }
        SongsCommand::Duplicates { root } => {
            let config = load_app_config(&app_paths.config_toml)?;
            let db = LibraryDatabase::open_read_only(&app_paths.library_db)?;
            let pairs = crate::song_merge::candidates::list(
                &db,
                &config.songs.roots,
                root.as_deref().map(Path::new),
            )?;
            println!("{}", serde_json::to_string_pretty(&pairs)?);
            Ok(())
        }
        SongsCommand::Merge { source, destination, apply, both_directions, prefer_roots } => {
            let db = LibraryDatabase::open_read_only(&app_paths.library_db)?;
            let config = load_app_config(&app_paths.config_toml)?;
            let prefer_roots = if prefer_roots.is_empty() {
                config.downloads.merge_prefer_roots
            } else {
                prefer_roots
            };
            if both_directions {
                anyhow::ensure!(!apply, "both directions can only be previewed");
                let plans = crate::song_merge::plan_both_directions(
                    Path::new(&source),
                    Path::new(&destination),
                    &db,
                    &config.songs.roots,
                    &prefer_roots,
                );
                let ready = plans.iter().any(|r| r.as_ref().is_ok_and(|p| p.ready().is_ok()));
                let paths = [(&source, &destination), (&destination, &source)];
                let output = plans
                    .into_iter()
                    .zip(paths)
                    .map(|(result, (src, dst))| match result {
                        Ok(plan) => serde_json::to_value(plan),
                        Err(error) => Ok(serde_json::json!({
                            "source": display_path(Path::new(src)), "destination": display_path(Path::new(dst)), "error": format!("{error:#}"),
                        })),
                    })
                    .collect::<serde_json::Result<Vec<_>>>()?;
                println!("{}", serde_json::to_string_pretty(&output)?);
                anyhow::ensure!(ready, "both directions blocked");
                return Ok(());
            }
            let plan = crate::song_merge::plan_existing(
                Path::new(&source),
                Path::new(&destination),
                &db,
                &config.songs.roots,
                &prefer_roots,
            )?;
            println!("{}", serde_json::to_string_pretty(&plan)?);
            if apply {
                let backup =
                    crate::song_merge::operations::apply(app_paths, &config.songs.roots, &plan)?;
                println!("Backup: {}", display_path(&backup));
            }
            plan.ready()
        }
        SongsCommand::MergeBatch { source, destination, duplicates_only, apply, prefer_roots } => {
            use crate::song_merge::batch;
            use std::io::IsTerminal;
            let interactive = std::io::stderr().is_terminal();
            let progress = |phase: &'static str| {
                move |done: usize, total: usize| {
                    if interactive && (done.is_multiple_of(25) || done == total) {
                        crate::stdio::stderr_line(format_args!("{phase} {done}/{total}"));
                    }
                }
            };
            let config = load_app_config(&app_paths.config_toml)?;
            let roots = &config.songs.roots;
            let prefer_roots = if prefer_roots.is_empty() {
                &config.downloads.merge_prefer_roots
            } else {
                &prefer_roots
            };
            let stop = std::sync::atomic::AtomicBool::new(false);
            let mut result = batch::preview(
                app_paths,
                roots,
                Path::new(&source),
                Path::new(&destination),
                duplicates_only,
                prefer_roots,
                progress("Preview"),
                &stop,
            )?;
            if apply {
                batch::apply(app_paths, roots, &mut result, progress("Apply"), &stop)?;
            }
            let summary = result.summary();
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &serde_json::json!({"summary": summary, "batch": result})
                )?
            );
            anyhow::ensure!(
                summary.failed == 0,
                "{} source folders failed; see report",
                summary.failed
            );
            if let Some(error) = result.manifest_error {
                bail!("stopped because the merge record could not be saved: {error}");
            }
            Ok(())
        }
        SongsCommand::RestoreMergeBatch { record, apply } => {
            let config = load_app_config(&app_paths.config_toml)?;
            let report = crate::song_merge::batch::restore(
                app_paths,
                &config.songs.roots,
                Path::new(&record),
                None,
                apply,
                |_, _| {},
                &std::sync::atomic::AtomicBool::new(false),
            )?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            anyhow::ensure!(
                report.failed.is_empty(),
                "{} backups could not be restored; see report",
                report.failed.len()
            );
            Ok(())
        }
        SongsCommand::RestoreMerge { backup, apply } => {
            let config = load_app_config(&app_paths.config_toml)?;
            let dest = crate::song_merge::operations::restore(
                app_paths,
                &config.songs.roots,
                Path::new(&backup),
                apply,
            )?;
            println!("{}", display_path(&dest));
            Ok(())
        }
        SongsCommand::Add { path, recursive, enabled } => {
            add_song_root(app_paths, &path, recursive, enabled)
        }
        SongsCommand::List => list_song_roots(app_paths),
        SongsCommand::Load { target, use_everything } => {
            load_songs(app_paths, target.as_deref(), false, use_everything)
        }
        SongsCommand::Reload { target, use_everything } => {
            load_songs(app_paths, target.as_deref(), true, use_everything)
        }
        SongsCommand::Encoding { chart, label } => {
            chart_encoding(app_paths, &chart, label.as_deref())
        }
    }
}

fn chart_encoding(app_paths: &AppPaths, chart: &str, label: Option<&str>) -> Result<()> {
    let (sha256, bytes) = if chart.len() == 64 && chart.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        (crate::storage::common::hex_to_hash(chart)?, None)
    } else {
        let path = Path::new(chart);
        let locator = crate::chart_source::ChartLocator::parse(path)?;
        anyhow::ensure!(
            bmz_chart::import::chart_source_format(path)
                != bmz_chart::model::ChartSourceFormat::Bmson,
            "encoding overrides apply to BMS-family charts"
        );
        let bytes = locator.read_bytes()?;
        (Sha256::digest(&bytes).into(), Some(bytes))
    };
    app_paths.ensure_dirs()?;
    migrate_library_db(&app_paths.library_db)?;
    let mut db = LibraryDatabase::open(&app_paths.library_db)?;
    let encoding = if let Some(label) = label {
        let encoding = if label.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(BmsTextEncoding::from_label(label).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown BMS encoding {label}; use UTF-8, CP932, MS949, GB18030, Big5, or auto"
                )
            })?)
        };
        db.set_chart_encoding(&sha256, encoding)?;
        encoding
    } else {
        db.chart_encoding(&sha256)?.1
    };
    println!(
        "{} {}",
        crate::storage::common::hash_to_hex(&sha256),
        encoding.map_or("auto", BmsTextEncoding::name)
    );
    if label.is_none()
        && let Some(bytes) = bytes
    {
        print_encoding_previews(&bytes);
    }
    Ok(())
}

fn print_encoding_previews(bytes: &[u8]) {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    for encoding in BmsTextEncoding::ALL {
        let Some(text) = encoding.decode_strict(bytes) else { continue };
        let title = chart_header_for_preview(&text, "#TITLE");
        let artist = chart_header_for_preview(&text, "#ARTIST");
        println!("  {}  title={title:?}  artist={artist:?}", encoding.name());
    }
}

fn chart_header_for_preview<'a>(text: &'a str, key: &str) -> &'a str {
    text.lines()
        .filter_map(|line| line.trim().split_once(char::is_whitespace))
        .find_map(|(command, value)| command.eq_ignore_ascii_case(key).then_some(value.trim()))
        .unwrap_or_default()
}

/// 曲ルート一覧へ 1 件追加する。重複パスはエラー。
pub fn add_song_root_entry(
    roots: &mut Vec<PathEntry>,
    path: &str,
    recursive: bool,
    enabled: bool,
) -> Result<()> {
    let path = normalize_library_path(path);
    let key = crate::config::app_config::song_root_config_key(&path);
    if roots.iter().any(|root| crate::config::app_config::song_root_config_key(&root.path) == key) {
        bail!("already configured: {path}");
    }
    roots.push(PathEntry { path, recursive, enabled, disable_ir: false });
    Ok(())
}

/// 曲ルート一覧から index 番目を削除する。
pub fn remove_song_root_entry(roots: &mut Vec<PathEntry>, index: usize) {
    if index < roots.len() {
        roots.remove(index);
    }
}

/// 明示的な自動DLの保存先を、再帰スキャン可能な有効ルートにする。
/// 有効な再帰ルートの配下なら追加せず、保存先自身の既存設定は再利用する。
pub(crate) fn ensure_download_song_root(roots: &mut Vec<PathEntry>, path: &str) -> bool {
    use crate::config::app_config::{
        is_drive_relative_root, normalized_song_root_spelling, song_root_config_key,
    };
    let path = normalized_song_root_spelling(path);
    let key = song_root_config_key(&path);
    if roots.iter().any(|root| {
        let root_key = song_root_config_key(&root.path);
        root.enabled
            && root.recursive
            && (key == root_key
                || (!is_drive_relative_root(&root_key)
                    && key
                        .strip_prefix(&root_key)
                        .is_some_and(|rest| root_key.ends_with('/') || rest.starts_with('/'))))
    }) {
        return false;
    }
    if let Some(root) = roots
        .iter_mut()
        .find(|root| crate::config::app_config::song_root_config_key(&root.path) == key)
    {
        root.path = path;
        root.enabled = true;
        root.recursive = true;
    } else {
        roots.push(PathEntry { path, enabled: true, recursive: true, disable_ir: false });
    }
    true
}

/// `songs load` / `songs reload` のスキャン対象を解決する。
pub fn resolve_song_scan_target(
    target: Option<&str>,
    roots: &[PathEntry],
) -> Result<Vec<PathEntry>> {
    let Some(target) = target else {
        let enabled: Vec<_> = roots.iter().filter(|r| r.enabled).cloned().collect();
        if enabled.is_empty() {
            bail!("No enabled song roots configured. Use `songs add <PATH>` to add one.");
        }
        return Ok(enabled);
    };

    if looks_like_path(target)
        || (crate::chart_source::is_archive_file(Path::new(target)) && Path::new(target).is_file())
    {
        let path = Path::new(target);
        if !path.exists() {
            bail!("path does not exist: {target}");
        }
        if !(path.is_dir() || (path.is_file() && crate::chart_source::is_archive_file(path))) {
            bail!("path is not a directory or supported archive: {target}");
        }
        return Ok(vec![PathEntry {
            path: target.to_string(),
            enabled: true,
            recursive: true,
            disable_ir: false,
        }]);
    }

    let name = target;
    let matches: Vec<_> =
        roots.iter().filter(|root| root_folder_name(&root.path) == name).collect();
    match matches.len() {
        0 => bail!("no registered root folder named '{name}'"),
        1 => Ok(vec![PathEntry {
            path: matches[0].path.clone(),
            enabled: true,
            recursive: matches[0].recursive,
            disable_ir: matches[0].disable_ir,
        }]),
        _ => bail!("multiple root folders named '{name}'; specify PATH instead"),
    }
}

/// Authoritative scope, including disabled roots and the bundled sample.
pub(crate) fn configured_library_roots(config: &AppConfig, paths: &AppPaths) -> Vec<PathEntry> {
    let mut roots = config.songs.roots.clone();
    let sample = paths.resource_dir.join("songs/sample-playable");
    let sample = sample.canonicalize().unwrap_or(sample);
    let path = normalize_library_path(&sample.to_string_lossy());
    if !roots.iter().any(|root| normalize_library_path(&root.path) == path) {
        roots.push(PathEntry { path, enabled: true, recursive: true, disable_ir: false });
    }
    roots
}

pub fn scan_songs(
    db: &mut LibraryDatabase,
    roots: &[PathEntry],
    scan: &crate::config::app_config::ScanConfig,
    scanned_at: i64,
    force: bool,
) -> Result<ScanReport> {
    scan_song_roots(db, roots, scan, scanned_at, force)
}

/// `pause` can hold the scan between write transactions; see [`ScanPause`].
pub fn scan_songs_with_pause(
    db: &mut LibraryDatabase,
    roots: &[PathEntry],
    scan: &crate::config::app_config::ScanConfig,
    scanned_at: i64,
    force: bool,
    pause: &ScanPause,
    on_progress: impl FnMut(ScanProgress),
) -> Result<ScanReport> {
    scan_song_roots_with_pause(db, roots, scan, scanned_at, force, pause, on_progress)
}

fn looks_like_path(s: &str) -> bool {
    s.starts_with('/')
        || s.starts_with('\\')
        || s.starts_with('.')
        || s.contains('/')
        || s.contains('\\')
        || s.as_bytes().get(1).is_some_and(|b| *b == b':')
}

fn root_folder_name(path: &str) -> &str {
    Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path)
}

fn add_song_root(app_paths: &AppPaths, path: &str, recursive: bool, enabled: bool) -> Result<()> {
    app_paths.ensure_dirs()?;

    update_app_config(&app_paths.config_toml, |config| {
        add_song_root_entry(&mut config.songs.roots, path, recursive, enabled)
    })?;

    println!("Added {path}");
    if !enabled {
        println!("  (disabled — use songs load or enable it in config.toml)");
    }
    Ok(())
}

fn list_song_roots(app_paths: &AppPaths) -> Result<()> {
    let app_config = if app_paths.config_toml.exists() {
        load_app_config(&app_paths.config_toml)?
    } else {
        Default::default()
    };

    if app_config.songs.roots.is_empty() {
        println!("No song roots configured. Use `songs add <PATH>` to add one.");
        return Ok(());
    }

    for root in &app_config.songs.roots {
        let status = if root.enabled { "enabled" } else { "disabled" };
        let recurse = if root.recursive { "recursive" } else { "flat" };
        println!("{} [{status}, {recurse}]", root.path);
    }
    Ok(())
}

fn load_songs(
    app_paths: &AppPaths,
    target: Option<&str>,
    force: bool,
    use_everything: Option<bool>,
) -> Result<()> {
    app_paths.ensure_dirs()?;

    // Missing/unreadable configuration is not an explicit empty library.
    let app_config = load_app_config(&app_paths.config_toml)?;

    let library_roots = configured_library_roots(&app_config, app_paths);
    let roots = if target.is_none() {
        library_roots.clone()
    } else {
        resolve_song_scan_target(target, &app_config.songs.roots)?
    };

    migrate_library_db(&app_paths.library_db)?;
    let mut library_db = LibraryDatabase::open(&app_paths.library_db)?;
    library_db.set_configured_song_roots(&library_roots)?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let mut scan_config = app_config.scan.clone();
    if let Some(use_everything) = use_everything {
        scan_config.use_everything = use_everything;
    }

    let verb = if force { "Reloading" } else { "Scanning" };
    let discovery = if scan_config.use_everything { "everything" } else { "native" };
    println!("{verb} {} root(s) with {discovery} discovery...", roots.len());
    let mut report = crate::storage::scan::scan_before_cleanup(
        &mut library_db,
        &roots,
        &scan_config,
        now,
        force,
        &ScanPause::default(),
        |_| {},
    )
    .with_context(|| format!("failed to scan song roots (force={force})"))?;
    let scope_start = std::time::Instant::now();
    library_db.finish_song_scan(&mut report, target.is_none().then_some(&library_roots), None)?;
    if !report.removals.is_empty() {
        eprintln!(
            "Retained {} registrations. Rescan in Select to review removals.",
            report.removals.len()
        );
    }
    if target.is_some() {
        library_db.register_partial_song_roots(&roots)?;
    }
    let scope_ms = scope_start.elapsed().as_millis();

    let s = &report.summary;
    println!("Removed {} obsolete file registration(s)", s.removed_files);
    println!(
        "Done: {} imported, {} skipped, {} failed ({} warnings), {} filesystem path(s) skipped \
         across {} file(s) in {} root(s) ({} unreadable)",
        s.imported,
        s.skipped,
        s.failed,
        s.warnings,
        s.discovery_skipped,
        s.files_seen,
        s.roots_seen,
        s.roots_unreadable
    );

    let t = &report.timing;
    println!(
        "Timing: total={}ms discovery={}ms fingerprint={}ms skip={}ms parse={}ms write={}ms \
         archive={}ms folder_flags={}ms prune={}ms scope={scope_ms}ms \
         analysis_worker={}ms encode_worker={}ms commit={}ms batch_wait={}ms reused={}",
        t.total_ms,
        t.discovery_ms,
        t.fingerprint_ms,
        t.skip_check_ms,
        t.parse_ms,
        t.write_ms,
        t.archive_ms,
        t.folder_flags_ms,
        t.prune_ms,
        t.analysis_worker_ms,
        t.encode_worker_ms,
        t.commit_ms,
        t.batch_wait_ms,
        s.reused,
    );
    println!(
        "Discovery backends: everything={} native={} fallback={}",
        s.everything_discovery_roots, s.native_discovery_roots, s.everything_fallback_roots
    );
    if let Some(reason) = &s.everything_fallback_reason {
        println!("  Everything unavailable: {reason}");
    }

    for issue in &report.discovery_issues {
        println!(
            "  SKIP FS: {} — operation={} kind={:?} os_error={:?}: {}",
            issue.path.display(),
            issue.operation.as_str(),
            issue.error_kind,
            issue.raw_os_error,
            issue.message
        );
    }

    for failure in &report.failures {
        println!("  FAIL BMS: {} — {}", failure.path.display(), failure.message);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_archive_scan_targets_accept_every_suffix_and_reject_other_files() {
        let root = tempfile::tempdir().unwrap();
        for suffix in bmz_song_resource::ARCHIVE_EXTENSIONS {
            let path = root.path().join(format!("song.{suffix}"));
            std::fs::write(&path, b"fixture").unwrap();
            let targets = resolve_song_scan_target(path.to_str(), &[]).unwrap();
            assert_eq!(targets.len(), 1);
            assert_eq!(Path::new(&targets[0].path), path);
        }
        let other = root.path().join("plain.gz");
        std::fs::write(&other, b"fixture").unwrap();
        assert!(resolve_song_scan_target(other.to_str(), &[]).is_err());
    }

    #[test]
    fn concurrent_song_additions_survive_in_the_same_config() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        let barrier = std::sync::Barrier::new(6);
        std::thread::scope(|scope| {
            for index in 0..6 {
                let paths = &data.paths;
                let barrier = &barrier;
                scope.spawn(move || {
                    let root = paths.cache_dir.join(format!("songs{index}"));
                    std::fs::create_dir_all(&root).unwrap();
                    barrier.wait();
                    add_song_root(paths, root.to_str().unwrap(), true, true).unwrap();
                });
            }
        });
        let saved = load_app_config(&data.paths.config_toml).unwrap();
        assert_eq!(saved.songs.roots.len(), 6);
    }

    #[test]
    fn explicit_partial_scan_remains_usable_across_reopen_until_full_sync() {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        drop(data.boot());
        let partial = data.paths.cache_dir.join("partial-songs");
        std::fs::create_dir_all(&partial).unwrap();
        let path = partial.join("song.bms");
        std::fs::write(&path, "#TITLE Partial scan\n#BPM 120\n#00011:01\n").unwrap();
        let config_before = std::fs::read(&data.paths.config_toml).unwrap();

        load_songs(&data.paths, partial.to_str(), false, Some(false)).unwrap();
        let db = LibraryDatabase::open(&data.paths.library_db).unwrap();
        let id = db.chart_id_by_chart_file_path(&path).unwrap().unwrap();
        let chart = db.verified_chart_source(id).unwrap().chart;
        assert!(db.registered_chart_sources(&[&chart]).unwrap().contains_key(&id));
        assert_eq!(db.available_chart_id_by_sha256(chart.sha256).unwrap(), Some(id));
        drop(db);

        // Startup republishes the saved configuration on a new connection.
        let db = LibraryDatabase::open(&data.paths.library_db).unwrap();
        let app_config = load_app_config(&data.paths.config_toml).unwrap();
        let configured = configured_library_roots(&app_config, &data.paths);
        db.set_configured_song_roots(&configured).unwrap();
        assert_eq!(db.configured_song_roots().unwrap(), Some(configured));
        assert!(db.verified_chart_source(id).is_ok());
        drop(db);
        // Unchanged files must remain usable on a second partial scan too.
        load_songs(&data.paths, partial.to_str(), false, Some(false)).unwrap();
        assert_eq!(std::fs::read(&data.paths.config_toml).unwrap(), config_before);

        load_songs(&data.paths, None, false, Some(false)).unwrap();
        let db = LibraryDatabase::open(&data.paths.library_db).unwrap();
        assert_eq!(db.chart_id_by_chart_file_path(&path).unwrap(), None);
        assert!(db.available_chart_id_by_sha256(chart.sha256).unwrap().is_none());
        assert!(path.is_file(), "full sync only removes registrations");
    }

    fn sample_roots() -> Vec<PathEntry> {
        vec![
            PathEntry {
                path: "/music/beatmania".to_string(),
                enabled: true,
                recursive: true,
                disable_ir: false,
            },
            PathEntry {
                path: "/archive/beatmania".to_string(),
                enabled: true,
                recursive: true,
                disable_ir: false,
            },
            PathEntry {
                path: "/other/songs".to_string(),
                enabled: false,
                recursive: true,
                disable_ir: false,
            },
        ]
    }

    #[test]
    fn download_song_root_reuses_normalized_disabled_entry() {
        let mut roots = vec![PathEntry {
            path: r"\\?\C:\data\songs\ipfs\".to_string(),
            enabled: false,
            recursive: false,
            disable_ir: false,
        }];
        assert!(ensure_download_song_root(&mut roots, "C:/data/songs/ipfs"));
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].path, "C:/data/songs/ipfs");
        assert!(roots[0].enabled && roots[0].recursive);
        assert!(!ensure_download_song_root(&mut roots, "C:/data/songs/ipfs"));
    }

    #[test]
    fn download_song_root_only_reuses_enabled_recursive_ancestors() {
        for (parent, enabled, recursive, changes) in [
            ("/data/songs/", true, true, false),
            ("/data/songs", false, true, true),
            ("/data/songs", true, false, true),
            ("/data/song", true, true, true),
        ] {
            let mut roots =
                vec![PathEntry { path: parent.into(), enabled, recursive, disable_ir: false }];
            assert_eq!(ensure_download_song_root(&mut roots, "/data/songs/http"), changes);
            assert_eq!(roots.len(), if changes { 2 } else { 1 });
            assert_eq!(roots[0].enabled, enabled);
            assert_eq!(roots[0].recursive, recursive);
        }
    }

    #[test]
    fn resolve_target_none_returns_enabled_roots() {
        let roots = resolve_song_scan_target(None, &sample_roots()).unwrap();
        assert_eq!(roots.len(), 2);
        assert!(roots.iter().all(|r| r.enabled));
    }

    #[test]
    fn resolve_target_by_name_matches_single_root() {
        let roots = resolve_song_scan_target(Some("songs"), &sample_roots()).unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].path, "/other/songs");
    }

    #[test]
    fn resolve_target_by_duplicate_name_errors() {
        let err = resolve_song_scan_target(Some("beatmania"), &sample_roots()).unwrap_err();
        assert!(err.to_string().contains("multiple root folders named 'beatmania'"));
        assert!(err.to_string().contains("specify PATH instead"));
    }

    #[test]
    fn resolve_target_by_unknown_name_errors() {
        assert!(resolve_song_scan_target(Some("missing"), &sample_roots()).is_err());
    }

    #[test]
    fn looks_like_path_detects_common_forms() {
        assert!(looks_like_path("/abs/path"));
        assert!(looks_like_path("rel/sub"));
        assert!(looks_like_path(".\\relative"));
        assert!(looks_like_path("C:\\music"));
        assert!(!looks_like_path("beatmania"));
    }

    #[test]
    fn add_song_root_normalizes_and_rejects_separator_variant() {
        let mut roots = Vec::new();

        add_song_root_entry(&mut roots, r"\\?\G:\BMS", true, true).unwrap();

        assert_eq!(roots[0].path, "G:/BMS");
        let error = add_song_root_entry(&mut roots, "G:/BMS", false, false).unwrap_err();
        assert!(error.to_string().contains("already configured: G:/BMS"));
    }
}
