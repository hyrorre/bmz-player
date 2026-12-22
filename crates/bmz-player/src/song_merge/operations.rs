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
        display_path(source)
    );
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(destination)?;
    Ok(())
}

pub(crate) struct PreparedResidual {
    destination: PathBuf,
    staged: Option<tempfile::TempDir>,
}

impl PreparedResidual {
    pub(crate) fn publish(
        self,
        db: &mut LibraryDatabase,
        roots: &[PathEntry],
        register: impl FnOnce(&mut LibraryDatabase, &Path) -> Result<()>,
    ) -> Result<PathBuf> {
        let dest = self.destination;
        if let Some(temp) = &self.staged {
            fs::rename(temp.path(), &dest)?;
        }
        if let Err(error) = register(db, &dest) {
            if let Some(temp) = &self.staged {
                // Only roll back a folder created by this attempt. The .work path is excluded from scans.
                fs::rename(&dest, temp.path()).with_context(|| {
                    format!(
                        "could not roll back retained package {} after {error:#}",
                        display_path(&dest)
                    )
                })?;
                prune_missing_files(db, &dest, roots, &HashSet::new())
                    .with_context(|| format!("rescan required after {error:#}"))?;
            }
            return Err(error);
        }
        Ok(dest)
    }
}

pub(crate) fn prepare_residual(
    plan: &MergePlan,
    parent: &Path,
) -> Result<Option<PreparedResidual>> {
    if plan.left_in_source.is_empty() {
        return Ok(None);
    }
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
            display_path(&dest)
        );
        return Ok(Some(PreparedResidual { destination: dest, staged: None }));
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
    Ok(Some(PreparedResidual { destination: dest, staged: Some(temp) }))
}

pub(crate) fn publish_routes(plan: &MergePlan, db: &mut LibraryDatabase) -> Result<()> {
    plan.ready()?;
    for route in &plan.routes {
        ensure!(
            Inventory::read_song(&route.destination, true)? == route.before,
            "destination changed: {}",
            display_path(&route.destination)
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
                format!("destination chart is unregistered: {}", display_path(&dest))
            })?;
            ensure!(
                db.chart_sha256_by_chart_id(chart_id)?
                    == Some(plan.source_files.files[from].sha256),
                "destination registration differs: {}",
                display_path(&dest)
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
            display_path(&route.destination)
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
        disable_ir: false,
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
        display_path(dir)
    );
    report.into_completed_summary()
}

fn register_folder(db: &mut LibraryDatabase, dir: &Path) -> Result<()> {
    let summary = scan_folder(db, dir)?;
    ensure!(
        summary.failed == 0 && summary.deferred == 0,
        "chart registration failed: {}",
        display_path(dir)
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
    apply_verified(&mut db, roots, preview).map_err(|failure| failure.error)
}

/// A merge that stopped after it had already changed files.
pub(super) struct ApplyFailure {
    /// Destinations already received the planned files.
    pub published: bool,
    /// The kept backup slot, when the source was already partly or fully retired.
    pub backup: Option<PathBuf>,
    pub error: anyhow::Error,
}

/// The caller holds the merge lock and has revalidated the plan.
pub(super) fn apply_verified(
    db: &mut LibraryDatabase,
    roots: &[PathEntry],
    preview: &MergePlan,
) -> Result<PathBuf, ApplyFailure> {
    let mut published = false;
    let mut kept = None;
    retire_source(db, roots, preview, &mut published, &mut kept).map_err(|error| ApplyFailure {
        published,
        backup: kept,
        error,
    })
}

fn retire_source(
    db: &mut LibraryDatabase,
    roots: &[PathEntry],
    preview: &MergePlan,
    published: &mut bool,
    kept: &mut Option<PathBuf>,
) -> Result<PathBuf> {
    publish_routes(preview, db)?;
    *published = true;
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
        *kept = Some(backup.clone());
    } else {
        fs::create_dir(&backup)?;
        // Snapshot what stays behind before moving any source files. A failed copy
        // only discards this temporary slot and leaves the source intact.
        for dir in &preview.source_files.dirs {
            fs::create_dir_all(backup.join(dir))?;
        }
        for path in preview.left_in_source.keys() {
            copy_file(
                &preview.source.join(path),
                &backup.join(path),
                &preview.source_files.files[path],
            )?;
        }
        let marker = slot.path().join(partial_marker(name));
        fs::write(marker, serde_json::to_vec(&preview.left_in_source.keys().collect::<Vec<_>>())?)?;
        let _ = slot.keep();
        *kept = Some(backup.clone());
        (|| -> Result<()> {
            for path in preview
                .source_files
                .files
                .keys()
                .filter(|p| !preview.left_in_source.contains_key(*p))
            {
                let dest = backup.join(path);
                fs::rename(preview.source.join(path), dest)?;
            }
            Ok(())
        })()
        .with_context(|| format!("partial backup at {}", display_path(&backup)))?;
    }
    let moved_paths = preview
        .source_files
        .files
        .keys()
        .filter(|path| is_chart(path) && !preview.left_in_source.contains_key(*path))
        .map(|path| crate::storage::library_db::library_path_key(&preview.source.join(path)))
        .collect();
    prune_missing_files(db, &preview.source, roots, &moved_paths).with_context(|| {
        format!("saved backup at {}; rescan {}", display_path(&backup), display_path(parent))
    })?;
    Ok(backup)
}

fn prune_missing_files(
    db: &mut LibraryDatabase,
    dir: &Path,
    roots: &[PathEntry],
    moved_paths: &HashSet<String>,
) -> Result<()> {
    let mut index = db.chart_paths_not_discovered(&HashSet::new(), Some(dir))?;
    db.prune_missing_chart_files(
        &mut index,
        &crate::storage::library_db::PruneRequest {
            root: dir,
            recursive: true,
            omission_proves_absence: false,
            protected_roots: roots,
        },
        moved_paths,
    )?;
    Ok(())
}

pub(super) fn partial_marker(name: &std::ffi::OsStr) -> std::ffi::OsString {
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
    let _lock = apply.then(|| lock(&paths.library_db)).transpose()?;
    let (dest, slot) = restore_locked(paths, roots, backup, apply)?;
    if apply {
        batch::record_backup_outcome(paths, &[slot], batch::BackupOutcome::Restored).with_context(
            || format!("restored {}; could not update batch history", display_path(&dest)),
        )?;
    }
    Ok(dest)
}

/// The caller serializes mutations with the library's merge lock.
pub(super) fn restore_locked(
    paths: &AppPaths,
    roots: &[PathEntry],
    backup: &Path,
    apply: bool,
) -> Result<(PathBuf, PathBuf)> {
    let backup = directory(backup)?;
    let slot = backup.parent().context("missing backup slot")?;
    ensure!(!backups::is_deleting(slot)?, "backup deletion was started: {}", display_path(slot));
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
        let marker_bytes = fs::read(&marker)?;
        let retained: BTreeSet<PathBuf> = if marker_bytes == b"partial song merge\n" {
            BTreeSet::new() // Earlier backups contain only the retired files.
        } else {
            serde_json::from_slice(&marker_bytes).context("invalid partial merge marker")?
        };
        let files = Inventory::read_tree(&backup, false)?;
        for path in std::iter::once(dest.clone()).chain(files.dirs.iter().map(|p| dest.join(p))) {
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    directory(&path)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        for (p, info) in &files.files {
            let to = dest.join(p);
            match fs::symlink_metadata(&to) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
                Ok(_) => {}
            }
            ensure!(plain(&to)?.is_file(), "restore conflict: {}", display_path(&to));
            if !retained.contains(p) {
                ensure!(fingerprint(&to)? == *info, "restore conflict: {}", display_path(&to));
            }
        }
        if apply {
            fs::create_dir_all(&dest)?;
            for p in &files.dirs {
                fs::create_dir_all(dest.join(p))?;
            }
            for (p, info) in &files.files {
                let to = dest.join(p);
                if !to.try_exists()? {
                    copy_file(&backup.join(p), &to, info)?;
                }
            }
            migrate_library_db(&paths.library_db)?;
            scan_folder(&mut LibraryDatabase::open(&paths.library_db)?, &dest)?;
        }
        return Ok((dest, slot.to_owned()));
    }
    ensure!(
        fs::symlink_metadata(&dest).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "original path is occupied: {}",
        display_path(&dest)
    );
    if apply {
        migrate_library_db(&paths.library_db)?;
        let mut db = LibraryDatabase::open(&paths.library_db)?;
        ensure!(!dest.try_exists()?, "original path is occupied");
        fs::rename(&backup, &dest)?;
        register_folder(&mut db, &dest)
            .with_context(|| format!("restored {}; rescan required", display_path(&dest)))?;
        let _ = fs::remove_dir(slot);
    }
    Ok((dest, slot.to_owned()))
}
