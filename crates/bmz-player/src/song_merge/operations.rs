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

pub(crate) fn copy_additions(plan: &MergePlan) -> Result<()> {
    plan.ready()?;
    for dir in &plan.source_files.dirs {
        let path = plan.destination.join(dir);
        if !path.try_exists()? {
            fs::create_dir(&path)?;
        }
        ensure!(plain(&path)?.is_dir(), "directory changed: {}", path.display());
    }
    let mut entries: Vec<_> = plan.additions.iter().collect();
    entries.sort_by_key(|(_, to)| is_chart(to));
    for (from, to) in entries {
        let dst = plan.destination.join(to);
        let parent = dst.parent().context("missing parent")?;
        directory(parent)?;
        let source = plan.source.join(from);
        plain(&source)?;
        let mut src = fs::File::open(&source)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        let mut hash = Sha256::new();
        let mut buf = [0u8; 65536];
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            tmp.write_all(&buf[..n])?;
            hash.update(&buf[..n]);
        }
        ensure!(
            <[u8; 32]>::from(hash.finalize()) == plan.source_files.files[from].sha256,
            "source changed: {}",
            source.display()
        );
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&dst).with_context(|| format!("publishing {}", dst.display()))?;
    }
    Ok(())
}

fn register_folder(db: &mut LibraryDatabase, dir: &Path) -> Result<()> {
    let roots = [PathEntry {
        path: normalize_library_path(&dir.to_string_lossy()),
        enabled: true,
        recursive: true,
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
    ensure!(
        report.summary.failed == 0 && report.summary.deferred == 0,
        "chart registration failed: {}",
        dir.display()
    );
    Ok(())
}

pub(crate) fn apply(paths: &AppPaths, roots: &[PathEntry], preview: &MergePlan) -> Result<PathBuf> {
    preview.ready()?;
    candidates::eligible(&preview.source, roots)?;
    candidates::eligible(&preview.destination, roots)?;
    let _lock = lock(&paths.library_db)?;
    migrate_library_db(&paths.library_db)?;
    let mut db = LibraryDatabase::open(&paths.library_db)?;
    ensure!(
        plan_existing(&preview.source, &preview.destination, &db, roots)? == *preview,
        "preview is stale"
    );
    copy_additions(preview)?;
    register_folder(&mut db, &preview.destination)?;
    let folder = normalize_library_path(&preview.destination.to_string_lossy());
    let registered = db
        .list_charts_in_folders(&[&folder])?
        .into_iter()
        .map(|c| c.sha256)
        .collect::<BTreeSet<_>>();
    ensure!(
        preview.chart_hashes().is_subset(&registered),
        "destination registration is incomplete"
    );
    let final_plan = plan(&preview.source, &preview.destination, &db, None)?;
    final_plan.ready()?;
    ensure!(
        final_plan.additions.is_empty() && final_plan.source_files == preview.source_files,
        "files changed during merge"
    );
    // Absent/changed destination files must not authorize retirement of the source.
    for (p, f) in &preview.destination_files.files {
        ensure!(
            final_plan.destination_files.files.get(p) == Some(f),
            "destination changed: {}",
            p.display()
        );
    }
    let parent = preview.source.parent().context("missing source parent")?;
    let backups = parent.join(BACKUPS);
    if !backups.try_exists()? {
        fs::create_dir(&backups)?;
    }
    directory(&backups)?;
    let slot = tempfile::Builder::new().prefix("merge-").tempdir_in(backups)?;
    let backup = slot.path().join(preview.source.file_name().context("missing folder name")?);
    fs::rename(&preview.source, &backup)?;
    let _ = slot.keep();
    // Only the retired folder disappeared. Preserve first_seen via normal scan pruning.
    (|| -> Result<()> {
        let source = &preview.source;
        let mut index = db.chart_paths_not_discovered(&HashSet::new(), Some(source))?;
        db.prune_missing_chart_files(
            &mut index,
            &crate::storage::library_db::PruneRequest {
                root: source,
                recursive: true,
                omission_proves_absence: false,
                protected_roots: roots,
            },
        )?;
        Ok(())
    })()
    .with_context(|| {
        format!("saved backup at {}; rescan {}", backup.display(), parent.display())
    })?;
    Ok(backup)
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
