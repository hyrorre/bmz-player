use super::{BuildManifest, Entry, MANIFEST, exists, package_dir_name};
use crate::{
    manifest::reject_link,
    transaction::{atomic_json, durable_rename},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const STAGE: &str = "stage";
const BACKUP: &str = "backup";
const PREPARED: &str = "prepared.json";
const RESULT: &str = "result.json";
const LEASE: &str = "lease.lock";
const ACTIVE: &str = "active.json";
/// Work directories without a lease are left alone this long, in case another process is
/// still creating one.
const UNLEASED_GRACE: Duration = Duration::from_secs(24 * 60 * 60);

/// Written when the update is downloaded and checked, read when it is applied.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Prepared {
    schema: u32,
    from: String,
    to: String,
    /// Package files that differed from the installed manifest. Their old copies stay in
    /// `backup/` after the update; unchanged ones are removed.
    modified: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Swap {
    name: String,
    existed: bool,
    install: bool,
}

/// `<root>/updater/active.json` while an update changes the package directory.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema: u32,
    /// `job-*` below `<root>/updater`.
    directory: String,
    /// The package directory name below `stage/`.
    top: String,
    /// Entries that the old package did not ship, moved into the new tree first.
    carry: Vec<String>,
    /// Top-level entries, in the order they are replaced.
    swaps: Vec<Swap>,
    complete: bool,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct UpdateResult {
    from: String,
    to: String,
    /// Old package files that the user had changed, below `backup/`.
    kept: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub from: String,
    pub to: String,
    /// Old package files that the user had changed. They stay in `backup` of `job`.
    pub kept: Vec<String>,
    /// The work directory, when it was kept for those files.
    pub job: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovered {
    /// The interrupted update was undone; the previous version is back in place.
    RolledBack,
    /// The update had finished; only its cleanup was interrupted.
    Completed,
}

/// A new `updater/job-*` directory, held by a lease until it is applied or dropped.
#[derive(Debug)]
pub struct WorkDir {
    pub path: PathBuf,
    pub lease: File,
}

fn active_path(root: &Path) -> PathBuf {
    root.join(crate::WORK_DIR).join(ACTIVE)
}

pub fn pending_update(root: &Path) -> Result<bool> {
    let path = active_path(root);
    reject_link(&path)?;
    Ok(path.try_exists()?)
}

pub fn new_work_dir(root: &Path) -> Result<WorkDir> {
    let base = root.join(crate::WORK_DIR);
    reject_link(&base)?;
    fs::create_dir_all(&base)?;
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_nanos();
    let path = base.join(format!("job-{stamp}-{}", std::process::id()));
    fs::create_dir(&path)?;
    let lease = File::options().read(true).write(true).create_new(true).open(path.join(LEASE))?;
    lease.try_lock().context("lock the update work directory")?;
    Ok(WorkDir { path, lease })
}

/// Extracts and checks the downloaded archive in `work`, and checks that it can replace the
/// installed package: the same target, a newer version, no clash with files the user added,
/// write access, and free space. Hashes the installed files to know which ones the user
/// changed. Nothing in the package directory changes.
pub fn prepare(
    root: &Path,
    archive: &Path,
    work: &Path,
    version: &str,
    mut checkpoint: impl FnMut() -> Result<()>,
) -> Result<()> {
    let old = BuildManifest::read(root)?;
    ensure!(
        crate::manifest::version(version)? > crate::manifest::version(&old.version)?,
        "update must be newer than {}",
        old.version
    );
    let needed = old.total_size() + old.total_size() / 4 + 256 * 1024 * 1024;
    ensure!(super::available_space(work)? >= needed, "insufficient disk space for the update");
    let extracted = super::extract(archive, &work.join(STAGE), version, &mut checkpoint)?;
    ensure!(extracted.manifest.target == old.target, "update target mismatch");
    plan(root, &old, &extracted.manifest)?;
    let modified = modified_files(root, &old, &mut checkpoint)?;
    atomic_json(
        &work.join(PREPARED),
        &Prepared { schema: 1, from: old.version, to: version.to_owned(), modified },
    )
}

#[derive(Debug)]
struct Plan {
    carry: Vec<String>,
    swaps: Vec<Swap>,
}

fn plan(root: &Path, old: &BuildManifest, new: &BuildManifest) -> Result<Plan> {
    let old_top = old.top_level();
    let new_top = new.top_level();
    let old_dirs = old.directories();
    let new_dirs = new.directories();
    for name in new_top.difference(&old_top) {
        ensure!(
            !exists(&root.join(name)),
            "the new version adds {name}, which already exists in the package directory"
        );
    }
    let mut carry = Vec::new();
    for name in &old_top {
        let path = root.join(name);
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if old_dirs.contains(name.as_str()) {
            ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "{name} in the package directory is not a directory; update manually"
            );
            ensure!(super::writable(&path), "no write permission for {}", path.display());
            unknown_entries(root, name, old, &old_dirs, &mut carry)?;
        }
    }
    for path in &carry {
        let clash = new.files.runtime.contains_key(path)
            || new_dirs.contains(path.as_str())
            || super::ancestors(path).any(|ancestor| new.files.runtime.contains_key(ancestor));
        ensure!(
            !clash,
            "{path} in the package directory was not part of the installed version and \
             clashes with the new version; move it out of the package directory"
        );
        let live = root.join(path);
        let parent = live.parent().context("missing parent")?;
        ensure!(super::writable(parent), "no write permission for {}", parent.display());
        if fs::symlink_metadata(&live).is_ok_and(|meta| meta.is_dir()) {
            ensure!(super::writable(&live), "no write permission for {}", live.display());
        }
    }
    ensure!(super::writable(root), "no write permission for {}", root.display());
    let names: BTreeSet<&String> = old_top.iter().chain(&new_top).collect();
    let mut swaps: Vec<Swap> = names
        .into_iter()
        .map(|name| Swap {
            name: name.clone(),
            existed: exists(&root.join(name)),
            // A directory dropped by the new version still receives the user's entries.
            install: new_top.contains(name)
                || carry.iter().any(|path| path.starts_with(&format!("{name}/"))),
        })
        .collect();
    swaps.sort_by_key(|swap| {
        let name = swap.name.as_str();
        swap_order(name, new_dirs.contains(name) || old_dirs.contains(name))
    });
    Ok(Plan { carry, swaps })
}

/// Data first, then libraries before the executable that loads them, then the launcher,
/// and the manifest that names the installed version last.
fn swap_order(name: &str, directory: bool) -> (u8, String) {
    let rank = match name {
        "lib" => 1,
        "bin" => 2,
        super::LAUNCHER => 4,
        MANIFEST => 5,
        _ if directory => 0,
        _ => 3,
    };
    (rank, name.to_owned())
}

/// Collects the topmost entries below `relative` that the installed manifest does not name.
fn unknown_entries(
    root: &Path,
    relative: &str,
    old: &BuildManifest,
    old_dirs: &BTreeSet<&str>,
    carry: &mut Vec<String>,
) -> Result<()> {
    let mut children = fs::read_dir(root.join(relative))?
        .map(|child| Ok(child?.file_name()))
        .collect::<Result<Vec<_>>>()?;
    children.sort();
    for name in children {
        let name = name.into_string().map_err(|name| {
            anyhow::anyhow!(
                "unsupported file name in the package directory: {}",
                root.join(relative).join(name).display()
            )
        })?;
        let child = format!("{relative}/{name}");
        if old.files.runtime.contains_key(&child) {
            continue;
        }
        let is_dir = fs::symlink_metadata(root.join(&child))
            .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink());
        if old_dirs.contains(child.as_str()) && is_dir {
            unknown_entries(root, &child, old, old_dirs, carry)?;
        } else {
            carry.push(child);
        }
    }
    Ok(())
}

fn modified_files(
    root: &Path,
    old: &BuildManifest,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<Vec<String>> {
    let mut modified = Vec::new();
    for (path, entry) in &old.files.runtime {
        checkpoint()?;
        let live = root.join(path);
        let Ok(meta) = fs::symlink_metadata(&live) else { continue };
        let same = match entry {
            Entry::Symlink(link) => {
                meta.file_type().is_symlink()
                    && fs::read_link(&live)?.as_os_str() == link.symlink.as_str()
            }
            Entry::File(file) => {
                use std::os::unix::fs::PermissionsExt;
                meta.is_file()
                    && meta.len() == file.size
                    && (meta.permissions().mode() & 0o111 != 0) == file.executable
                    && crate::manifest::hash_file(&live)? == file.sha256
            }
        };
        if !same {
            modified.push(path.clone());
        }
    }
    Ok(modified)
}

/// The staged tree still has every entry of its manifest. Contents were hashed during
/// extraction; this catches files removed or replaced since then.
fn verify_stage(stage: &Path, manifest: &BuildManifest) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for (path, entry) in &manifest.files.runtime {
        let staged = stage.join(path);
        let meta = fs::symlink_metadata(&staged)
            .with_context(|| format!("prepared update file missing: {path}"))?;
        let intact = match entry {
            Entry::Symlink(link) => {
                meta.file_type().is_symlink()
                    && fs::read_link(&staged)?.as_os_str() == link.symlink.as_str()
            }
            Entry::File(file) => {
                meta.is_file()
                    && meta.len() == file.size
                    && (meta.permissions().mode() & 0o111 != 0) == file.executable
            }
        };
        ensure!(intact, "prepared update file changed: {path}");
    }
    Ok(())
}

/// Replaces the installed package with the one prepared in `work`. The caller holds the
/// instance lock exclusively. `check` runs the new version before the update is committed;
/// any failure until then restores the previous version.
pub fn apply(
    root: &Path,
    work: &Path,
    check: impl FnOnce(&Path, &str) -> Result<()>,
    checkpoint: impl FnMut(usize) -> Result<()>,
) -> Result<Applied> {
    ensure!(!pending_update(root)?, "an interrupted update must be recovered first");
    let prepared = read_json::<Prepared>(&work.join(PREPARED))?;
    ensure!(prepared.schema == 1, "unsupported prepared update");
    let old = BuildManifest::read(root)?;
    ensure!(old.version == prepared.from, "the installed version changed since the download");
    let top = package_dir_name(&prepared.to);
    let stage = work.join(STAGE).join(&top);
    let new = BuildManifest::read(&stage)?;
    ensure!(new.version == prepared.to, "prepared update version mismatch");
    verify_stage(&stage, &new)?;
    let plan = plan(root, &old, &new)?;
    let directory = work
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.starts_with("job-"))
        .context("invalid work directory")?
        .to_owned();
    ensure!(
        work.parent() == Some(root.join(crate::WORK_DIR).as_path()),
        "work directory must be inside the package directory"
    );
    fs::create_dir(work.join(BACKUP))?;
    let mut journal = Journal {
        schema: 1,
        directory,
        top,
        carry: plan.carry,
        swaps: plan.swaps,
        complete: false,
    };
    atomic_json(&active_path(root), &journal)?;
    let result = run(root, work, &journal, &prepared.to, check, checkpoint).and_then(|()| {
        journal.complete = true;
        atomic_json(&active_path(root), &journal)
    });
    if let Err(error) = result {
        recover(root).context(
            "the update failed and the previous version could not be fully restored; \
             start BMZ Player again to retry",
        )?;
        return Err(error.context("the update failed; the previous version was restored"));
    }
    finish(root, work)
}

fn run(
    root: &Path,
    work: &Path,
    journal: &Journal,
    version: &str,
    check: impl FnOnce(&Path, &str) -> Result<()>,
    mut checkpoint: impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let stage = work.join(STAGE).join(&journal.top);
    let backup = work.join(BACKUP);
    let mut step = 0;
    let mut next = || {
        step += 1;
        step - 1
    };
    for path in &journal.carry {
        checkpoint(next())?;
        let target = stage.join(path);
        fs::create_dir_all(target.parent().context("missing parent")?)?;
        durable_rename(&root.join(path), &target)?;
    }
    for swap in &journal.swaps {
        checkpoint(next())?;
        if swap.existed {
            durable_rename(&root.join(&swap.name), &backup.join(&swap.name))?;
        }
        checkpoint(next())?;
        if swap.install {
            durable_rename(&stage.join(&swap.name), &root.join(&swap.name))?;
        }
    }
    checkpoint(next())?;
    check(root, version)
}

/// Removes the backups of files the user had not changed and the empty staging tree.
/// Idempotent, so an interrupted cleanup can run again.
fn finish(root: &Path, work: &Path) -> Result<Applied> {
    let backup = work.join(BACKUP);
    let prepared = read_json::<Prepared>(&work.join(PREPARED)).ok();
    let old = BuildManifest::read(&backup).ok();
    let mut kept = Vec::new();
    if let (Some(prepared), Some(old)) = (&prepared, &old) {
        let modified: BTreeSet<&String> = prepared.modified.iter().collect();
        for (path, entry) in &old.files.runtime {
            let saved = backup.join(path);
            let Ok(meta) = fs::symlink_metadata(&saved) else { continue };
            let unchanged = !modified.contains(path)
                && match entry {
                    Entry::Symlink(_) => meta.file_type().is_symlink(),
                    Entry::File(file) => meta.is_file() && meta.len() == file.size,
                };
            if unchanged {
                fs::remove_file(&saved)?;
            } else {
                kept.push(path.clone());
            }
        }
        if kept.is_empty() {
            remove_if_exists(&backup.join(MANIFEST))?;
        }
        remove_empty_dirs(&backup)?;
    }
    let (from, to) = match &prepared {
        Some(prepared) => (prepared.from.clone(), prepared.to.clone()),
        None => (
            old.as_ref().map(|old| old.version.clone()).unwrap_or_default(),
            BuildManifest::read(root)?.version,
        ),
    };
    if fs::symlink_metadata(work.join(STAGE)).is_ok() {
        fs::remove_dir_all(work.join(STAGE))?;
    }
    let keep_job = exists(&backup);
    // A rerun without `prepared.json` did no pruning, so it keeps the first result.
    if keep_job && (prepared.is_some() || !exists(&work.join(RESULT))) {
        atomic_json(
            &work.join(RESULT),
            &UpdateResult { from: from.clone(), to: to.clone(), kept: kept.clone() },
        )?;
    }
    fs::remove_file(active_path(root))?;
    // Leftovers are harmless: a job with a result is kept, one without is pruned later.
    if keep_job {
        remove_if_exists(&work.join(PREPARED))?;
        remove_if_exists(&work.join(LEASE))?;
    } else {
        fs::remove_dir_all(work)?;
    }
    Ok(Applied { from, to, kept, job: keep_job.then(|| work.to_path_buf()) })
}

/// Finishes an interrupted update: undoes it, or completes its cleanup if it had been
/// committed. The caller holds the instance lock exclusively.
pub fn recover(root: &Path) -> Result<Option<Recovered>> {
    if !pending_update(root)? {
        return Ok(None);
    }
    let journal = read_json::<Journal>(&active_path(root))?;
    ensure!(journal.schema == 1, "unsupported update journal");
    ensure!(
        journal.directory.starts_with("job-")
            && !journal.directory.contains('/')
            && journal.directory != "job-",
        "invalid update journal directory"
    );
    ensure!(
        !journal.top.contains('/') && journal.top.starts_with("bmz-player-v"),
        "invalid update journal package"
    );
    for path in &journal.carry {
        super::package_path(path)?;
    }
    for swap in &journal.swaps {
        ensure!(
            swap.name == MANIFEST
                || (super::package_path(&swap.name).is_ok() && !swap.name.contains('/')),
            "invalid update journal entry"
        );
    }
    let work = root.join(crate::WORK_DIR).join(&journal.directory);
    reject_link(&work)?;
    if journal.complete {
        finish(root, &work)?;
        return Ok(Some(Recovered::Completed));
    }
    let stage = work.join(STAGE).join(&journal.top);
    let backup = work.join(BACKUP);
    for swap in journal.swaps.iter().rev() {
        let live = root.join(&swap.name);
        let staged = stage.join(&swap.name);
        let saved = backup.join(&swap.name);
        // The staged entry is gone only once it was installed; the old one is in the backup
        // by then, unless the old package did not have it.
        if swap.install && !exists(&staged) && exists(&live) && (!swap.existed || exists(&saved)) {
            fs::create_dir_all(&stage)?;
            durable_rename(&live, &staged)?;
        }
        if swap.existed && exists(&saved) {
            ensure!(!exists(&live), "cannot restore {}: it exists", live.display());
            durable_rename(&saved, &live)?;
        }
    }
    for path in journal.carry.iter().rev() {
        let live = root.join(path);
        let staged = stage.join(path);
        if exists(&staged) && !exists(&live) {
            fs::create_dir_all(live.parent().context("missing parent")?)?;
            durable_rename(&staged, &live)?;
        }
    }
    fs::remove_file(active_path(root))?;
    // Nothing refers to the work directory any more; a later start prunes what remains.
    let _ = fs::remove_dir_all(&work);
    Ok(Some(Recovered::RolledBack))
}

/// Removes work directories of updates that were downloaded but never applied, unless a
/// process still holds their lease. Directories of finished updates keep the user's changed
/// files and stay.
pub fn prune_stale_jobs(root: &Path) -> Result<()> {
    let base = root.join(crate::WORK_DIR);
    if !base.try_exists()? || pending_update(root)? {
        return Ok(());
    }
    reject_link(&base)?;
    for item in fs::read_dir(&base)? {
        let item = item?;
        let name = item.file_name();
        if !name.to_str().is_some_and(|name| name.starts_with("job-"))
            || !item.file_type()?.is_dir()
        {
            continue;
        }
        let job = item.path();
        if exists(&job.join(RESULT)) {
            continue;
        }
        let stale = match File::open(job.join(LEASE)) {
            Ok(lease) => lease.try_lock().is_ok(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => item
                .metadata()?
                .modified()
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > UNLEASED_GRACE),
            Err(error) => return Err(error.into()),
        };
        if stale {
            fs::remove_dir_all(&job)?;
        }
    }
    Ok(())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    reject_link(path)?;
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    ensure!(file.metadata()?.len() <= 64 * 1024 * 1024, "{} too large", path.display());
    let mut bytes = Vec::new();
    file.take(64 * 1024 * 1024).read_to_end(&mut bytes)?;
    serde_json::from_slice(&bytes).with_context(|| format!("invalid {}", path.display()))
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// Removes empty directories below and including `path`.
fn remove_empty_dirs(path: &Path) -> Result<bool> {
    let Ok(meta) = fs::symlink_metadata(path) else { return Ok(true) };
    if !meta.is_dir() {
        return Ok(false);
    }
    let mut empty = true;
    for child in fs::read_dir(path)? {
        empty &= remove_empty_dirs(&child?.path())?;
    }
    if empty {
        fs::remove_dir(path)?;
    }
    Ok(empty)
}
