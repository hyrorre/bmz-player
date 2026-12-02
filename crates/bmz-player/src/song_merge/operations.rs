use super::*;
use crate::config::app_config::{PathEntry, ScanConfig};
use crate::paths::{AppPaths, normalize_library_path};
use crate::storage::migration::migrate_library_db;
use crate::storage::scan::scan_song_roots;
use std::io::{Read, Write};

pub(crate) fn lock(db_path: &Path) -> Result<fs::File> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(db_path.with_extension("merge.lock"))?;
    file.lock().context("locking song folder operations")?;
    Ok(file)
}

fn copy_file(source: &Path, destination: &Path, expected: &FileInfo) -> Result<()> {
    let parent = destination.parent().context("missing destination directory")?;
    let mut missing = Vec::new();
    let mut dir = parent;
    while !dir.try_exists()? {
        missing.push(dir);
        dir = dir.parent().context("missing ancestor")?;
    }
    directory(dir)?;
    for dir in missing.into_iter().rev() {
        fs::create_dir(dir)?;
        plain(dir)?;
    }
    plain(source)?;
    let mut input = fs::File::open(source)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut sha = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
        tmp.write_all(&buf[..n])?;
    }
    ensure!(
        <[u8; 32]>::from(sha.finalize()) == expected.sha256,
        "source changed: {}",
        source.display()
    );
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(destination)?;
    Ok(())
}

pub(crate) fn save_residual(plan: &MergePlan, parent: &Path) -> Result<PathBuf> {
    let mut digest = Sha256::new();
    for path in plan.left_in_source.keys() {
        let name = path.to_str().context("invalid package path")?.as_bytes();
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name);
        digest.update(plan.source_files.files[path].sha256);
    }
    let dest = parent.join(format!("bmz-unassigned-{:x}", digest.finalize()));
    if dest.try_exists()? {
        let existing = Inventory::read_tree(&directory(&dest)?, false)?;
        ensure!(
            existing.files.len() == plan.left_in_source.len()
                && plan
                    .left_in_source
                    .keys()
                    .all(|p| existing.files.get(p) == plan.source_files.files.get(p)),
            "retained package changed: {}",
            dest.display()
        );
        return Ok(dest);
    }
    let temp =
        tempfile::Builder::new().prefix(".bmz-residual-").suffix(".work").tempdir_in(parent)?;
    for path in plan.left_in_source.keys() {
        copy_file(
            &plan.source.join(path),
            &temp.path().join(path),
            &plan.source_files.files[path],
        )?;
    }
    fs::rename(temp.path(), &dest)?;
    Ok(dest)
}

pub(crate) fn publish_routes(plan: &MergePlan, db: &mut LibraryDatabase) -> Result<()> {
    plan.ready()?;
    for route in &plan.routes {
        ensure!(
            Inventory::read_song(&route.destination, true)? == route.before,
            "destination changed: {}",
            route.destination.display()
        );
        ensure!(
            !route.before.has_nested_charts() || route.additions.is_empty(),
            "nested destination only accepts existing copies"
        );
        let mut additions = route.additions.iter().collect::<Vec<_>>();
        additions.sort_by_key(|(_, to)| is_chart(to));
        for (from, to) in additions {
            copy_file(
                &plan.source.join(from),
                &route.destination.join(to),
                &plan.source_files.files[from],
            )?;
        }
        if route.additions.is_empty() {
            // An unrelated chart in a mixed folder can fail its import. Verify the
            // selected charts individually below before retiring any source file.
            scan_folder_with_depth(db, &route.destination, !route.before.has_nested_charts())?;
        } else {
            register_folder(db, &route.destination)?;
        }
        for from in route.charts.keys() {
            let to = route
                .retained
                .get(from)
                .or_else(|| route.additions.get(from))
                .context("missing destination chart path")?;
            let dest = route.destination.join(to);
            let chart_id = db.chart_id_by_chart_file_path(&dest)?.with_context(|| {
                format!("destination chart is unregistered: {}", dest.display())
            })?;
            ensure!(
                db.chart_sha256_by_chart_id(chart_id)?
                    == Some(plan.source_files.files[from].sha256),
                "destination registration differs: {}",
                dest.display()
            );
        }
    }
    // Recheck every selected target before retiring even one source file.
    for route in &plan.routes {
        let current = Inventory::read_song(&route.destination, true)?;
        ensure!(
            route.before.files.iter().all(|(p, info)| current.files.get(p) == Some(info))
                && route
                    .additions
                    .iter()
                    .chain(&route.retained)
                    .all(|(from, to)| current.files.get(to) == plan.source_files.files.get(from)),
            "destination changed during merge: {}",
            route.destination.display()
        );
        ensure!(
            current.files.len() == route.before.files.len() + route.additions.len(),
            "unexpected destination files"
        );
    }
    Ok(())
}

pub(crate) fn scan_folder(
    db: &mut LibraryDatabase,
    dir: &Path,
) -> Result<crate::storage::scan::ScanSummary> {
    scan_folder_with_depth(db, dir, true)
}

fn scan_folder_with_depth(
    db: &mut LibraryDatabase,
    dir: &Path,
    recursive: bool,
) -> Result<crate::storage::scan::ScanSummary> {
    let roots = [PathEntry {
        path: normalize_library_path(&dir.to_string_lossy()),
        enabled: true,
        recursive,
    }];
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64;
    let scan = ScanConfig {
        use_everything: false,
        follow_symlinks: false,
        rescan_missing_files: true,
        auto_rescan_on_startup: false,
    };
    let report = scan_song_roots(db, &roots, &scan, now, true)?;
    ensure!(
        report.summary.roots_unreadable == 0 && report.summary.discovery_skipped == 0,
        "scan incomplete: {}",
        dir.display()
    );
    Ok(report.summary)
}

fn register_folder(db: &mut LibraryDatabase, dir: &Path) -> Result<()> {
    let summary = scan_folder(db, dir)?;
    ensure!(
        summary.failed == 0 && summary.deferred == 0,
        "chart registration failed: {}",
        dir.display()
    );
    Ok(())
}

pub(crate) fn apply(paths: &AppPaths, roots: &[PathEntry], preview: &MergePlan) -> Result<PathBuf> {
    preview.ready()?;
    let _lock = lock(&paths.library_db)?;
    migrate_library_db(&paths.library_db)?;
    let mut db = LibraryDatabase::open(&paths.library_db)?;
    ensure!(
        plan_existing(&preview.source, &preview.destination, &db, roots, &preview.prefer_roots)?
            == *preview,
        "preview is stale"
    );
    publish_routes(preview, &mut db)?;
    ensure!(
        Inventory::read(&preview.source)? == preview.source_files,
        "source changed during merge"
    );
    let parent = preview.source.parent().context("missing source parent")?;
    let backups = parent.join(BACKUPS);
    if !backups.try_exists()? {
        fs::create_dir(&backups)?;
    }
    directory(&backups)?;
    let slot = tempfile::Builder::new().prefix("merge-").tempdir_in(backups)?;
    let name = preview.source.file_name().context("missing folder name")?;
    let backup = slot.path().join(name);
    if preview.left_in_source.is_empty() {
        fs::rename(&preview.source, &backup)?;
        let _ = slot.keep();
    } else {
        fs::create_dir(&backup)?;
        // The marker is outside the payload; never overwrite a residual file on restore.
        let marker = slot.path().join(partial_marker(name));
        fs::write(marker, b"partial song merge\n")?;
        let _ = slot.keep();
        (|| -> Result<()> {
            for path in preview
                .source_files
                .files
                .keys()
                .filter(|p| !preview.left_in_source.contains_key(*p))
            {
                let dest = backup.join(path);
                fs::create_dir_all(dest.parent().context("missing backup parent")?)?;
                fs::rename(preview.source.join(path), dest)?;
            }
            Ok(())
        })()
        .with_context(|| format!("partial backup at {}", backup.display()))?;
    }
    let mut index = db.chart_paths_not_discovered(&HashSet::new(), Some(&preview.source))?;
    db.prune_missing_chart_files(
        &mut index,
        &crate::storage::library_db::PruneRequest {
            root: &preview.source,
            recursive: true,
            omission_proves_absence: false,
            protected_roots: roots,
        },
    )
    .with_context(|| {
        format!("saved backup at {}; rescan {}", backup.display(), parent.display())
    })?;
    Ok(backup)
}

fn partial_marker(name: &std::ffi::OsStr) -> std::ffi::OsString {
    let mut s = name.to_owned();
    s.push(".partial-merge");
    s
}

pub(crate) fn restore(
    paths: &AppPaths,
    roots: &[PathEntry],
    backup: &Path,
    apply: bool,
) -> Result<PathBuf> {
    let backup = directory(backup)?;
    let slot = backup.parent().context("missing backup slot")?;
    let backups = slot.parent().context("missing backup directory")?;
    ensure!(
        backups.file_name().is_some_and(|n| n == BACKUPS)
            && slot.file_name().is_some_and(|n| n.to_string_lossy().starts_with("merge-")),
        "not a song merge backup"
    );
    let dest = backups
        .parent()
        .context("missing original parent")?
        .join(backup.file_name().context("missing name")?);
    candidates::eligible(&dest, roots)?;
    let marker = slot.join(partial_marker(backup.file_name().context("missing backup name")?));
    if marker.try_exists()? {
        plain(&marker)?;
        directory(&dest)?;
        let _lock = if apply { Some(lock(&paths.library_db)?) } else { None };
        let files = Inventory::read_tree(&backup, false)?;
        for (p, info) in &files.files {
            let to = dest.join(p);
            if to.try_exists()? {
                directory(to.parent().context("missing restore parent")?)?;
                plain(&to)?;
                ensure!(fingerprint(&to)? == *info, "restore conflict: {}", to.display());
            }
        }
        if apply {
            for (p, info) in &files.files {
                let to = dest.join(p);
                if !to.try_exists()? {
                    copy_file(&backup.join(p), &to, info)?;
                }
            }
            migrate_library_db(&paths.library_db)?;
            scan_folder(&mut LibraryDatabase::open(&paths.library_db)?, &dest)?;
        }
        return Ok(dest);
    }
    ensure!(
        fs::symlink_metadata(&dest).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "original path is occupied: {}",
        dest.display()
    );
    if apply {
        let _lock = lock(&paths.library_db)?;
        migrate_library_db(&paths.library_db)?;
        let mut db = LibraryDatabase::open(&paths.library_db)?;
        ensure!(!dest.try_exists()?, "original path is occupied");
        fs::rename(&backup, &dest)?;
        register_folder(&mut db, &dest)
            .with_context(|| format!("restored {}; rescan required", dest.display()))?;
        let _ = fs::remove_dir(slot);
    }
    Ok(dest)
}
