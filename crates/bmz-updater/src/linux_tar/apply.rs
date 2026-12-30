use super::{BuildManifest, MANIFEST, exists, package_dir_name};
use crate::{
    manifest::reject_link,
    progress::{ApplyProgress, ApplyStage},
    transaction::atomic_json,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, TryLockError},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const STAGE: &str = "stage";
const RESTORED: &str = "restored";
const EXCHANGE: &str = "exchange.json";
const BACKUP: &str = "backup";
const PREPARED: &str = "prepared.json";
const RESULT: &str = "result.json";
/// A copy of the journal of an update whose cleanup failed, kept with its backups.
const KEPT_JOURNAL: &str = "journal.json";
pub(super) const LEASE: &str = "lease.lock";
const ACTIVE: &str = "active.json";
/// Work directories without a lease are left alone this long, in case another process is
/// still creating one.
const UNLEASED_GRACE: Duration = Duration::from_secs(24 * 60 * 60);

/// Written when the update is downloaded and checked, read when it is applied.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Prepared {
    pub schema: u32,
    pub from: String,
    pub to: String,
    /// SHA-256 of the staged `build-manifest.json` as extracted from the signed archive.
    pub manifest_sha256: String,
    /// A restored path must not become a replaceable part of the old package.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    vacant: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Swap {
    name: String,
    existed: bool,
    install: bool,
    /// Exchange top-level files atomically so the launcher never goes missing.
    replace: bool,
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
    from: String,
    to: String,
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
    /// Old package files that differed from the old build manifest, below `backup/`.
    kept: Vec<String>,
    /// What the cleanup after the update could not do. The update itself is complete.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cleanup_errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub from: String,
    pub to: String,
    /// Old package files that the user had changed. They stay in `backup` of `job`.
    pub kept: Vec<String>,
    /// The work directory, when it was kept for those files or after a failed cleanup.
    pub job: Option<PathBuf>,
    /// Why the cleanup after the committed update was incomplete.
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovered {
    /// The interrupted update was undone; the previous version is back in place.
    RolledBack,
    /// The update had been committed; only its cleanup was interrupted. A cleanup that fails
    /// again leaves a warning and never stops BMZ from starting.
    Completed { warning: Option<String> },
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

/// Whether the pending update had been committed: `None` without a journal.
pub(super) fn pending_complete(root: &Path) -> Result<Option<bool>> {
    if !pending_update(root)? {
        return Ok(None);
    }
    Ok(Some(read_json::<Journal>(&active_path(root))?.complete))
}

pub fn new_work_dir(root: &Path) -> Result<WorkDir> {
    new_work_dir_with(root, |_| {})
}

pub(super) fn new_work_dir_with(root: &Path, before_lock: impl FnOnce(&Path)) -> Result<WorkDir> {
    let base = root.join(crate::WORK_DIR);
    reject_link(&base)?;
    fs::create_dir_all(&base)?;
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_nanos();
    let path = base.join(format!("job-{stamp}-{}", std::process::id()));
    fs::create_dir(&path)?;
    // A concurrent startup can already see this directory. Until the lease
    // itself is locked, keep the pruner out with a lock on the directory.
    let creating = File::open(&path)?;
    creating.lock_shared().context("lock the new update directory")?;
    let lease = File::options().read(true).write(true).create_new(true).open(path.join(LEASE))?;
    before_lock(&path);
    lease.try_lock().context("lock the update work directory")?;
    Ok(WorkDir { path, lease })
}

/// Extracts and checks the downloaded archive in `work`, and checks that it can replace the
/// installed package: the same target, a newer version, no clash with files the user added,
/// write access, and free space. Nothing in the package directory changes.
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
    let plan = plan(root, &old, &extracted.manifest, || Ok(()))?;
    // Even a clean package can gain files during the new version's startup check.
    check_restore_support(work, rename_no_replace)?;
    atomic_json(
        &work.join(PREPARED),
        &Prepared {
            schema: 2,
            from: old.version,
            to: version.to_owned(),
            manifest_sha256: extracted.manifest_sha256,
            vacant: plan.vacant().collect(),
        },
    )
}

/// Persist newly vacant names both before starting the helper and before
/// READY. The next check can then distinguish a restored file from an
/// ordinary modification to a file that shipped with the previous version.
pub(super) fn preflight(root: &Path, work: &Path) -> Result<Prepared> {
    let (mut prepared, plan) = check_prepared(root, work, None)?;
    let before = prepared.vacant.len();
    prepared.vacant.extend(plan.vacant());
    if prepared.vacant.len() != before {
        atomic_json(&work.join(PREPARED), &prepared)?;
    }
    Ok(prepared)
}

/// The prepared update in `work`, checked again against the installed package: the staged
/// manifest is the one extracted from the signed archive, and the plan still holds. With
/// `full`, every staged entry is hashed again and compared with that manifest, and `full`
/// gets the bytes hashed so far and the total.
fn check_prepared(
    root: &Path,
    work: &Path,
    full: Option<&mut dyn FnMut(u64, u64)>,
) -> Result<(Prepared, Plan)> {
    ensure!(
        work.parent() == Some(root.join(crate::WORK_DIR).as_path())
            && work
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("job-") && name != "job-"),
        "work directory must be inside the package directory"
    );
    reject_link(&root.join(crate::WORK_DIR))?;
    reject_link(work)?;
    reject_link(&work.join(STAGE))?;
    let prepared = read_json::<Prepared>(&work.join(PREPARED))?;
    ensure!(prepared.schema == 2, "unsupported prepared update");
    let old = BuildManifest::read(root)?;
    ensure!(old.version == prepared.from, "the installed version changed since the download");
    let stage = work.join(STAGE).join(package_dir_name(&prepared.to));
    reject_link(&stage)?;
    ensure!(
        crate::manifest::hash_file(&stage.join(MANIFEST))? == prepared.manifest_sha256,
        "the prepared update's build manifest changed since the download"
    );
    let new = BuildManifest::read(&stage)?;
    ensure!(new.version == prepared.to, "prepared update version mismatch");
    ensure!(new.target == old.target, "update target mismatch");
    ensure!(
        new.min_updater_protocol <= super::PROTOCOL,
        "this update needs a newer updater (protocol {}); update from the release page",
        new.min_updater_protocol
    );
    let plan = plan(root, &old, &new, || {
        let Some(report) = full else { return Ok(()) };
        let total = new.total_size();
        let mut done = 0;
        report(done, total);
        super::verify_tree(&stage, &new, "the prepared update", &mut |bytes| {
            done += bytes;
            report(done, total);
        })
    })?;
    for swap in &plan.swaps {
        ensure!(
            !swap.existed || !prepared.vacant.contains(&swap.name),
            "{} appeared while waiting to apply the update; move it outside the package and retry",
            root.join(&swap.name).display()
        );
    }
    Ok((prepared, plan))
}

#[derive(Debug)]
struct Plan {
    carry: Vec<String>,
    swaps: Vec<Swap>,
    // Only needed while applying. Recovery uses the locations in the journal.
    installed: BTreeMap<String, InstalledEntry>,
}

#[derive(Debug)]
struct InstalledEntry {
    metadata: fs::Metadata,
    // Keep the inode allocated even if a synchronizer deletes the original.
    pin: Option<File>,
    // Only the original package entries should remain after carrying user files.
    remaining: Option<BTreeSet<String>>,
}

impl InstalledEntry {
    fn open(path: &Path) -> io::Result<Self> {
        // O_PATH needs no read permission and never opens a device or follows a final link.
        let file =
            File::options().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW).open(path)?;
        Ok(Self { metadata: file.metadata()?, pin: Some(file), remaining: None })
    }

    fn matches(&self, now: &fs::Metadata) -> bool {
        self.metadata.file_type() == now.file_type()
            && self.metadata.dev() == now.dev()
            && self.metadata.ino() == now.ino()
    }
}

impl Plan {
    fn vacant(&self) -> impl Iterator<Item = String> {
        self.swaps.iter().filter(|swap| !swap.existed).map(|swap| swap.name.clone())
    }
}

fn check_installed_entry(
    root: &Path,
    name: &str,
    installed: &BTreeMap<String, InstalledEntry>,
) -> Result<()> {
    let path = root.join(name);
    let before = installed.get(name).context("entry missing from the update plan")?;
    let now = fs::symlink_metadata(&path)
        .with_context(|| format!("cannot inspect {} again", path.display()))?;
    ensure!(
        before.matches(&now),
        "{} was replaced during the update; check the folder and retry",
        path.display()
    );
    Ok(())
}

/// Inspect the tree actually displaced, including changes made between the last carry and
/// the rename. A new save must not silently end up only in the old package's backup.
fn check_displaced_tree(
    backup: &Path,
    name: &str,
    installed: &BTreeMap<String, InstalledEntry>,
) -> Result<()> {
    check_installed_entry(backup, name, installed)?;
    let Some(remaining) = &installed[name].remaining else { return Ok(()) };
    for item in fs::read_dir(backup.join(name))? {
        let item = item?;
        ensure!(
            item.file_name().to_str().is_some_and(|file| remaining.contains(file)),
            "{} appeared during the update; check the folder and retry",
            item.path().display()
        );
    }
    for child in remaining {
        let path = format!("{name}/{child}");
        if installed.contains_key(&path) {
            check_displaced_tree(backup, &path, installed)?;
        }
    }
    Ok(())
}

fn plan(
    root: &Path,
    old: &BuildManifest,
    new: &BuildManifest,
    verify: impl FnOnce() -> Result<()>,
) -> Result<Plan> {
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
    // Remember which names were vacant before hashing. Recheck the identity
    // of existing directories before walking them, not just their names.
    let mut present = BTreeMap::new();
    for name in &old_top {
        let path = root.join(name);
        match InstalledEntry::open(&path) {
            Ok(entry) => {
                present.insert(name.clone(), entry);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("cannot inspect {}", path.display()));
            }
        }
    }
    verify()?;
    let mut carry = Vec::new();
    for name in &old_top {
        let Some(entry) = present.get(name) else { continue };
        let path = root.join(name);
        check_installed_entry(root, name, &present)?;
        if old_dirs.contains(name.as_str()) {
            ensure!(
                entry.metadata.is_dir(),
                "{name} in the package directory is not a directory; update manually"
            );
            ensure!(super::writable(&path), "no write permission for {}", path.display());
            unknown_entries(root, name, old, &old_dirs, &mut carry, &mut present)?;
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
        .map(|name| {
            let live = present.get(name);
            let new_file = new_top.contains(name) && !new_dirs.contains(name.as_str());
            Swap {
                name: name.clone(),
                existed: live.is_some(),
                // A directory dropped by the new version still receives the user's entries.
                install: new_top.contains(name)
                    || carry.iter().any(|path| path.starts_with(&format!("{name}/"))),
                replace: new_file && live.is_some_and(|entry| !entry.metadata.is_dir()),
            }
        })
        .collect();
    swaps.sort_by_key(|swap| {
        let name = swap.name.as_str();
        swap_order(name, new_dirs.contains(name) || old_dirs.contains(name))
    });
    Ok(Plan { carry, swaps, installed: present })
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
    installed: &mut BTreeMap<String, InstalledEntry>,
) -> Result<()> {
    let mut children = fs::read_dir(root.join(relative))?
        .map(|child| Ok(child?.file_name()))
        .collect::<Result<Vec<_>>>()?;
    children.sort();
    let mut remaining = BTreeSet::new();
    let before = carry.len();
    for name in children {
        let name = name.into_string().map_err(|name| {
            anyhow::anyhow!(
                "unsupported file name in the package directory: {}",
                root.join(relative).join(name).display()
            )
        })?;
        let child = format!("{relative}/{name}");
        if old.files.runtime.contains_key(&child) {
            remaining.insert(name);
            continue;
        }
        if old_dirs.contains(child.as_str())
            && let entry = InstalledEntry::open(&root.join(&child))?
            && entry.metadata.is_dir()
        {
            remaining.insert(name);
            installed.insert(child.clone(), entry);
            unknown_entries(root, &child, old, old_dirs, carry, installed)?;
        } else {
            fs::symlink_metadata(root.join(&child))?;
            carry.push(child);
        }
    }
    let entry = installed.get_mut(relative).context("missing package directory")?;
    entry.remaining = Some(remaining);
    // Only top-level entries and ancestors of user files need long-lived descriptors.
    if carry.len() == before && relative.contains('/') {
        entry.pin = None;
    }
    Ok(())
}

/// Replaces the installed package with the one prepared in `work`. The caller holds the update
/// and instance locks exclusively, so no BMZ process of the package runs. The staged tree is
/// hashed again first, and the entries the user added are collected only then.
///
/// `check` runs the new version before the update is committed; any failure until then
/// restores the previous version. `checkpoint` runs before each step that changes the package
/// directory. A failure of the cleanup after the commit is reported in [`Applied::warning`].
pub fn apply(
    root: &Path,
    work: &Path,
    check: impl FnOnce(&Path, &str) -> Result<()>,
    checkpoint: impl FnMut(usize) -> Result<()>,
) -> Result<Applied> {
    apply_reporting(root, work, check, checkpoint, &mut |_| {})
}

/// [`apply`], telling `report` how far it got: verifying, replacing, checking and cleaning.
pub fn apply_reporting(
    root: &Path,
    work: &Path,
    check: impl FnOnce(&Path, &str) -> Result<()>,
    mut checkpoint: impl FnMut(usize) -> Result<()>,
    report: &mut dyn FnMut(ApplyProgress),
) -> Result<Applied> {
    ensure!(!pending_update(root)?, "an interrupted update must be recovered first");
    let (prepared, plan) = check_prepared(
        root,
        work,
        Some(&mut |done, total| {
            report(ApplyProgress { stage: ApplyStage::Verifying, done, total });
        }),
    )?;
    // Recheck before creating the backup or publishing a journal that might need rollback.
    check_restore_support(work, rename_no_replace)?;
    let directory = work
        .file_name()
        .and_then(|name| name.to_str())
        .context("invalid work directory")?
        .to_owned();
    fs::create_dir(work.join(BACKUP))?;
    let mut journal = Journal {
        schema: 1,
        directory,
        top: package_dir_name(&prepared.to),
        from: prepared.from,
        to: prepared.to,
        carry: plan.carry,
        swaps: plan.swaps,
        complete: false,
    };
    atomic_json(&active_path(root), &journal)?;
    // Numbers the steps for `checkpoint`.
    let mut step = 0;
    let mut counted = |_: usize| {
        step += 1;
        checkpoint(step - 1)
    };
    let result =
        run(root, work, &journal, &plan.installed, check, &mut counted, report).and_then(|()| {
            journal.complete = true;
            atomic_json(&active_path(root), &journal)
        });
    if let Err(error) = result {
        let mut details = String::new();
        recover_with_details(root, &mut details, fs::remove_file).context(
            "the update failed and the previous version could not be fully restored; \
             start BMZ Player again to retry",
        )?;
        let message = format!("the update failed and the previous version was restored{details}");
        return Err(error.context(message));
    }
    Ok(finalize(root, work, &journal, &mut counted, report))
}

fn run(
    root: &Path,
    work: &Path,
    journal: &Journal,
    installed: &BTreeMap<String, InstalledEntry>,
    check: impl FnOnce(&Path, &str) -> Result<()>,
    checkpoint: &mut dyn FnMut(usize) -> Result<()>,
    report: &mut dyn FnMut(ApplyProgress),
) -> Result<()> {
    let stage = work.join(STAGE).join(&journal.top);
    let backup = work.join(BACKUP);
    let total = (journal.carry.len() + journal.swaps.len()) as u64;
    let mut replacing =
        (0..).map(|done| ApplyProgress { stage: ApplyStage::Replacing, done, total });
    for path in &journal.carry {
        report(replacing.next().unwrap());
        checkpoint(0)?;
        // A sync may have replaced a parent since the user files were listed.
        // Check parents in order, before looking inside the next directory.
        for (end, _) in path.match_indices('/') {
            check_installed_entry(root, &path[..end], installed)?;
        }
        if let Some(parent) = replaced_parent(&stage, Path::new(path))? {
            bail!("the staging directory changed at {}", parent.display());
        }
        let target = stage.join(path);
        fs::create_dir_all(target.parent().context("missing parent")?)?;
        move_to_vacant_path(&root.join(path), &target)?;
    }
    for swap in &journal.swaps {
        let live = root.join(&swap.name);
        let saved = backup.join(&swap.name);
        let staged = stage.join(&swap.name);
        report(replacing.next().unwrap());
        checkpoint(0)?;
        if swap.existed {
            check_installed_entry(root, &swap.name, installed)?;
        }
        if swap.replace {
            exchange(work, &swap.name, &staged, &live, true)?;
            checkpoint(0)?;
            finish_exchange(work, &staged, &saved)?;
            continue;
        }
        if swap.existed {
            move_to_vacant_path(&live, &saved)?;
        }
        checkpoint(0)?;
        if swap.existed {
            check_displaced_tree(&backup, &swap.name, installed)?;
        }
        if swap.install {
            // A synchronizer may have filled a missing path or recreated a
            // directory in the gap after it moved into the backup.
            move_to_vacant_path(&staged, &live)?;
        }
    }
    report(replacing.next().unwrap());
    checkpoint(0)?;
    report(ApplyProgress::at(ApplyStage::Checking, false));
    check(root, &journal.to)?;
    checkpoint(0)?;
    // An editor or terminal can still be using an old directory while
    // later entries are replaced or the new launcher runs --version.
    // Recheck those trees while a rollback can still restore new saves.
    for swap in &journal.swaps {
        if swap.existed && installed[&swap.name].remaining.is_some() {
            check_displaced_tree(&backup, &swap.name, installed)?;
        }
    }
    Ok(())
}

// The source of an exchange is inside the private work directory. Keep its
// identity until the displaced entry has reached its destination. A writer
// can replace the live path at any point, even between the exchange and a
// second recovery, so checking the live file cannot tell us what happened.
#[derive(Serialize, Deserialize)]
struct Exchange {
    name: String,
    installing: bool,
    inode: u64,
}

fn exchange(work: &Path, name: &str, source: &Path, live: &Path, installing: bool) -> Result<()> {
    let parents = MoveParents::open(source, live)?;
    let marker =
        Exchange { name: name.to_owned(), installing, inode: fs::symlink_metadata(source)?.ino() };
    atomic_json(&work.join(EXCHANGE), &marker)?;
    rename_with_flags(source, live, libc::RENAME_EXCHANGE).with_context(|| {
        format!(
            "cannot exchange {} with {}; move the blocking entry at {} outside the package and retry",
            live.display(), source.display(), live.display()
        )
    })?;
    parents.sync()
}

fn finish_exchange(work: &Path, source: &Path, target: &Path) -> Result<()> {
    move_to_vacant_path(source, target)?;
    clear_exchange(work)
}

fn clear_exchange(work: &Path) -> Result<()> {
    fs::remove_file(work.join(EXCHANGE))?;
    File::open(work)?.sync_all()?;
    Ok(())
}

fn resume_exchange(work: &Path, stage: &Path, backup: &Path, journal: &Journal) -> Result<()> {
    let path = work.join(EXCHANGE);
    reject_link(&path)?;
    if !path.try_exists()? {
        return Ok(());
    }
    let marker = read_json::<Exchange>(&path)?;
    ensure!(
        journal.swaps.iter().any(|s| s.replace && s.name == marker.name),
        "unrecognized exchange entry"
    );
    let (source, target) = if marker.installing { (stage, backup) } else { (backup, stage) };
    let source = source.join(&marker.name);
    let target = target.join(&marker.name);
    match fs::symlink_metadata(&source) {
        Ok(meta) if meta.ino() != marker.inode => finish_exchange(work, &source, &target),
        Ok(_) => clear_exchange(work), // interrupted before the exchange
        Err(error) if error.kind() == io::ErrorKind::NotFound && exists(&target) => {
            clear_exchange(work) // interrupted after the move
        }
        Err(error) => Err(error.into()),
    }
}

/// Removes the backups of files that still match the old build manifest, and the staging
/// tree. Everything else stays in the backup. Runs after the commit: failures become a
/// warning and leave the journal next to the backups. Idempotent.
fn finalize(
    root: &Path,
    work: &Path,
    journal: &Journal,
    checkpoint: &mut dyn FnMut(usize) -> Result<()>,
    report: &mut dyn FnMut(ApplyProgress),
) -> Applied {
    fn note(problems: &mut Vec<String>, what: &str, result: Result<()>) {
        if let Err(error) = result {
            problems.push(format!("{what}: {error:#}"));
        }
    }
    let mut problems = Vec::new();
    let backup = work.join(BACKUP);
    let stage = work.join(STAGE);
    // A failed step after the commit is not undone; the steps only count for tests.
    let _ = checkpoint(0);
    if exists(&stage) {
        let removed = fs::remove_dir_all(&stage).map_err(Into::into);
        note(&mut problems, "remove the staged files", removed);
    }
    let _ = checkpoint(0);
    let mut manifest_error = None;
    match BuildManifest::read(&backup) {
        Ok(old) => {
            let total = old.files.runtime.len() as u64;
            for (done, (path, entry)) in (0..).zip(&old.files.runtime) {
                report(ApplyProgress { stage: ApplyStage::Cleaning, done, total });
                let saved = backup.join(path);
                // Only remove an old package file through actual directories.
                match replaced_parent(&backup, Path::new(path)) {
                    Ok(None) => {}
                    Ok(Some(_)) => continue,
                    Err(error) => {
                        problems.push(format!("check parent of {path}: {error:#}"));
                        continue;
                    }
                }
                if !exists(&saved) {
                    continue;
                }
                match super::same_entry(&saved, entry) {
                    Ok(true) => {
                        let removed = fs::remove_file(&saved).map_err(Into::into);
                        note(&mut problems, &format!("remove the backup of {path}"), removed);
                    }
                    Ok(false) => {}
                    Err(error) => {
                        note(&mut problems, &format!("check the backup of {path}"), Err(error));
                    }
                }
            }
        }
        // The last file removed is the manifest. A crash just after that
        // can leave only empty directories. Never delete an unreadable file.
        Err(error) => manifest_error = Some(error),
    }
    let mut kept = Vec::new();
    if exists(&backup) {
        match super::scan_tree(&backup, &|path| path == MANIFEST, false, &mut |_| {}) {
            Ok(tree) => kept = tree.entries.into_keys().collect(),
            Err(error) => note(&mut problems, "list the backup", Err(error)),
        }
        if kept.is_empty() && problems.is_empty() && manifest_error.is_none() {
            let removed = remove_if_exists(&backup.join(MANIFEST));
            note(&mut problems, "remove the old build manifest", removed);
            let _ = checkpoint(0);
        }
        let removed = remove_empty_dirs(&backup);
        if !matches!(removed, Ok(true))
            && let Some(error) = manifest_error
        {
            note(&mut problems, "read the old build manifest", Err(error));
        }
        note(&mut problems, "remove empty backup directories", removed.map(|_| ()));
    }
    let _ = checkpoint(0);
    let keep_job = exists(&backup) || !problems.is_empty();
    // Whether the job says by itself that it is not an unused download, for the pruning.
    let mut recorded = false;
    if keep_job {
        let result = UpdateResult {
            from: journal.from.clone(),
            to: journal.to.clone(),
            kept: kept.clone(),
            cleanup_errors: problems.clone(),
        };
        let written = atomic_json(&work.join(RESULT), &result);
        recorded |= written.is_ok();
        note(&mut problems, "write result.json", written);
        if !problems.is_empty() {
            let written = atomic_json(&work.join(KEPT_JOURNAL), journal);
            recorded |= written.is_ok();
            note(&mut problems, "keep the journal", written);
        }
    }
    let _ = checkpoint(0);
    // Both the normal helper and --recover finish here. Publish the warning
    // while active.json still makes an interrupted cleanup retryable.
    let mut reported = 0;
    if exists(&backup) && !recorded {
        // Until something in the job records it, the journal in updater/ keeps every job from
        // being pruned, and the next start finishes this cleanup again.
        problems.push("the update journal stays until the result can be recorded".into());
    } else {
        if !problems.is_empty() {
            report_cleanup(root, work, journal, &problems);
            reported = problems.len();
        } else {
            // Retire a previous attempt's warning while active.json can still
            // bring us back here. Any new error below publishes a fresh one.
            super::locks::clear_cleanup_notice(root, &journal.from, &journal.to);
        }
        let removed = remove_if_exists(&active_path(root));
        note(&mut problems, "remove the update journal", removed);
    }
    if keep_job {
        let _ = remove_if_exists(&work.join(PREPARED));
        let _ = remove_if_exists(&work.join(LEASE));
    } else if let Err(error) = fs::remove_dir_all(work) {
        problems.push(format!("remove the work directory: {error}"));
    }
    if problems.len() != reported {
        report_cleanup(root, work, journal, &problems);
    }
    Applied {
        from: journal.from.clone(),
        to: journal.to.clone(),
        kept,
        job: exists(work).then(|| work.to_path_buf()),
        warning: (!problems.is_empty()).then(|| problems.join("; ")),
    }
}

fn report_cleanup(root: &Path, work: &Path, journal: &Journal, problems: &[String]) {
    let mut notice = super::Notice {
        kind: super::NoticeKind::Cleanup,
        from: journal.from.clone(),
        to: journal.to.clone(),
        message: problems.join("; "),
    };
    super::helper::write_log(
        work,
        &format!("Cleanup after the update failed: {}\n", notice.message),
    );
    if !notice.fits() {
        notice.message = format!(
            "{} cleanup errors. See {}/{}/result.json or update.log in the same folder.",
            problems.len(),
            crate::WORK_DIR,
            journal.directory
        );
    }
    super::locks::write_notice(root, &notice);
}

fn read_journal(root: &Path) -> Result<Journal> {
    let journal = read_json::<Journal>(&active_path(root))?;
    ensure!(journal.schema == 1, "unsupported update journal");
    ensure!(
        journal.directory.starts_with("job-")
            && !journal.directory.contains('/')
            && journal.directory != "job-",
        "invalid update journal directory"
    );
    ensure!(
        !journal.top.contains('/') && journal.top == package_dir_name(&journal.to),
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
    Ok(journal)
}

/// Exercise the same operation used for rollback on the package file system.
/// Never emulate it with an existence check followed by an overwriting rename.
pub(super) fn check_restore_support(
    work: &Path,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<()> {
    let original = work.join("restore-probe");
    let moved = work.join("restore-probe-moved");
    fs::create_dir(&original)?;
    if let Err(error) = rename(&original, &moved) {
        let _ = fs::remove_dir(&original);
        return Err(error).context(
            "restoring user files requires renameat2 with RENAME_NOREPLACE; update manually",
        );
    }
    fs::create_dir(&original)?;
    let result = rename_with_flags(&original, &moved, libc::RENAME_EXCHANGE);
    fs::remove_dir(original)?;
    fs::remove_dir(moved)?;
    result
        .context("replacing the launcher requires renameat2 with RENAME_EXCHANGE; update manually")
}

/// A sync tool can recreate a user's file or directory even under the updater locks.
/// Never replace that copy, including when it appears during the recovery itself.
fn restore_carried_entry(staged: &Path, live: &Path) -> Result<()> {
    match fs::symlink_metadata(staged) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Not staged yet, already restored, or renamed/removed by the user
            // while the new package was live. The remaining tree is checked
            // for additions (including renamed entries) before cleanup.
            if let Err(error) = fs::symlink_metadata(live)
                && error.kind() != io::ErrorKind::NotFound
            {
                return Err(error.into());
            }
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    }
    move_user_entry(staged, live)?.sync()
}

fn move_user_entry(staged: &Path, live: &Path) -> io::Result<MoveParents> {
    let parent = live.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut missing = Vec::new();
    for dir in parent.ancestors() {
        match fs::symlink_metadata(dir) {
            Ok(meta) if meta.is_dir() => break,
            Ok(_) => return Err(io::ErrorKind::NotADirectory.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => missing.push(dir),
            Err(error) => return Err(error),
        }
    }
    let mut created = Vec::new();
    let result = (|| {
        for dir in missing.into_iter().rev() {
            match fs::create_dir(dir) {
                Ok(()) => created.push((dir, InstalledEntry::open(dir)?)),
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        && fs::symlink_metadata(dir)?.is_dir() => {}
                Err(error) => return Err(error),
            }
        }
        let parents = MoveParents::open(staged, live)?;
        rename_no_replace(staged, live)?;
        Ok(parents)
    })();
    if result.is_err() {
        // An empty package directory left in the old release looks like a
        // user addition and blocks the next update. Never prune existing,
        // replaced, or newly populated folders.
        for (dir, original) in created.into_iter().rev() {
            if !fs::symlink_metadata(dir).is_ok_and(|now| original.matches(&now))
                || fs::remove_dir(dir).is_err()
            {
                break;
            }
        }
    }
    result
}

// Write and search permissions allow rename even when the directory cannot
// be opened for fsync. Keep both handles before moving so recovery can still
// choose another destination on open failure. A later sync failure is fatal.
struct MoveParents {
    source: File,
    target: File,
}

impl MoveParents {
    fn open(source: &Path, target: &Path) -> io::Result<Self> {
        let parent = |path: &Path| File::open(path.parent().ok_or(io::ErrorKind::InvalidInput)?);
        Ok(Self { source: parent(source)?, target: parent(target)? })
    }

    fn sync(self) -> Result<()> {
        self.source.sync_all()?;
        self.target.sync_all()?;
        Ok(())
    }
}

fn move_to_vacant_path(source: &Path, target: &Path) -> Result<()> {
    let parents = MoveParents::open(source, target)?;
    rename_no_replace(source, target)
        .with_context(|| format!("cannot move {} to {}", source.display(), target.display()))?;
    parents.sync()
}

fn rename_no_replace(staged: &Path, live: &Path) -> io::Result<()> {
    rename_with_flags(staged, live, libc::RENAME_NOREPLACE)
}

fn rename_with_flags(staged: &Path, live: &Path, flags: libc::c_uint) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;

    let from = std::ffi::CString::new(staged.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(live.as_os_str().as_bytes())?;
    // SAFETY: both paths remain NUL-terminated and alive for the syscall.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flags,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The new manifest moves back with the package. Trust it for cleanup only if it
/// still matches the manifest extracted from the signed archive.
fn rollback_manifest(work: &Path, stage: &Path, journal: &Journal) -> Result<BuildManifest> {
    let prepared = read_json::<Prepared>(&work.join(PREPARED))?;
    ensure!(
        prepared.schema == 2 && prepared.from == journal.from && prepared.to == journal.to,
        "prepared update does not match the journal"
    );
    let manifest = BuildManifest::read(stage)?;
    ensure!(
        manifest.version == journal.to
            && crate::manifest::hash_file(&stage.join(MANIFEST))? == prepared.manifest_sha256,
        "the new build manifest changed during the update"
    );
    Ok(manifest)
}

/// A new directory can correspond to a file or symlink in the old release.
/// Never restore through it. The entry itself can still be a symlink.
fn replaced_parent(root: &Path, relative: &Path) -> Result<Option<PathBuf>> {
    let mut parent = root.to_owned();
    for component in relative.parent().context("missing parent")?.components() {
        parent.push(component);
        match fs::symlink_metadata(&parent) {
            Ok(meta) if !meta.is_dir() => return Ok(Some(parent)),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(None)
}

fn available_destination(root: &Path, relative: &Path) -> Result<bool> {
    Ok(replaced_parent(root, relative)?.is_none() && !exists(&root.join(relative)))
}

fn recovery_directory(root: &Path, journal: &Journal) -> PathBuf {
    // Even an older player running after rollback may prune job-* directories.
    root.join(crate::WORK_DIR).join(format!("recovered-{}", journal.directory))
}

fn rollback_details(root: &Path, work: &Path, recovered: &Path, journal: &Journal) -> String {
    let mut message = format!(" (files saved in {})", recovered.display());
    let missing: Vec<_> =
        journal.carry.iter().filter(|path| !exists(&root.join(path))).map(String::as_str).collect();
    let count = missing.len();
    // The player discards notices over 64 KiB. Keep even JSON-escaped
    // names short, and retain a full list outside the disposable job.
    match missing.as_slice() {
        [] => {}
        [name] => message.push_str(&format!(" (user entry renamed or removed: {name})")),
        names if names.iter().map(|s| s.len() + 2).sum::<usize>() <= 2048 => {
            message.push_str(&format!(
                " ({count} user entries renamed or removed: {})",
                names.join(", ")
            ));
        }
        names => {
            let report = work.join("missing-entries.json");
            let saved = atomic_json(&report, &names)
                .and_then(|()| save_entry(&report, recovered, "missing-entries", ".json"));
            message.push_str(&format!(
                " ({count} user entries renamed or removed, including {}",
                names[0]
            ));
            match saved {
                Ok(file) => message.push_str(&format!(", see {file})")),
                Err(error) => {
                    message.push_str(&format!(", could not save the full list: {error})"))
                }
            }
        }
    }
    message
}

/// The journal only knows the user's entries at planning time. After undoing
/// the recorded moves, recover additions and edits from the new tree.
fn recover_changes(root: &Path, work: &Path, recovered: &Path, journal: &Journal) -> Result<()> {
    let staging = work.join(RESTORED);
    let stage = staging.join(&journal.top);
    reject_link(&stage)?;
    let manifest = rollback_manifest(work, &stage, journal).ok();
    let mut dirs = manifest.as_ref().map(BuildManifest::directories).unwrap_or_default();
    dirs.extend(journal.carry.iter().flat_map(|path| super::ancestors(path)));
    let mut pending = vec![PathBuf::new()];
    while let Some(parent) = pending.pop() {
        let Ok(children) = fs::read_dir(stage.join(&parent)) else {
            // The old version is back. Keep inaccessible branches intact in remaining/.
            continue;
        };
        for item in children.flatten() {
            let relative = parent.join(item.file_name());
            if let Some(new) = &manifest {
                let path = relative.to_str();
                if path == Some(MANIFEST) {
                    continue;
                }
                let package_dir = path.is_some_and(|p| dirs.contains(p));
                if package_dir && item.file_type().is_ok_and(|kind| kind.is_dir()) {
                    pending.push(relative);
                    continue;
                }
                // Non-UTF-8 names cannot be shipped by the UTF-8 package manifest.
                if let Some(expected) = path.and_then(|p| new.files.runtime.get(p)) {
                    if super::same_entry(&item.path(), expected).unwrap_or(false) {
                        continue;
                    }
                } else if !package_dir
                    && !parent.as_os_str().is_empty()
                    && available_destination(root, &relative).unwrap_or(false)
                    && let Ok(parents) = move_user_entry(&item.path(), &root.join(&relative))
                {
                    // An extra file can fall back to recovery if the old directory
                    // is read-only or a collision appears during the rename. Once
                    // moved, propagate any sync error instead of trying to move it twice.
                    parents.sync()?;
                    continue;
                }
            }
            // Moving a read-only directory between parents can fail even when
            // both parents are writable. Leave it in the tree saved below.
            let target = recovered.join(&relative);
            if available_destination(recovered, &relative).unwrap_or(false)
                && let Ok(parents) = move_user_entry(&item.path(), &target)
            {
                parents.sync()?;
            }
        }
    }
    // A process can still be using a directory as its cwd or have a package
    // file open for writing. Even a second scan cannot rule out a later save.
    // Keep the inodes together, outside every job that an old player may prune.
    save_tree(&staging, recovered, "remaining")
}

fn save_tree(staging: &Path, recovered: &Path, base: &str) -> Result<()> {
    save_entry(staging, recovered, base, "").map(drop)
}

fn save_entry(staging: &Path, recovered: &Path, base: &str, extension: &str) -> Result<String> {
    for index in 0_u64.. {
        let name = if index == 0 {
            format!("{base}{extension}")
        } else {
            format!("{base}-{index}{extension}")
        };
        let target = recovered.join(&name);
        match move_user_entry(staging, &target) {
            Ok(parents) => {
                parents.sync()?;
                return Ok(name);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("cannot save {} in {}", staging.display(), target.display())
                });
            }
        }
    }
    unreachable!()
}

/// Finishes an interrupted update: undoes it, or completes its cleanup if it had been
/// committed. The caller holds the update and instance locks exclusively.
pub fn recover(root: &Path) -> Result<Option<Recovered>> {
    recover_with_details(root, &mut String::new(), fs::remove_file)
}

pub(super) fn recover_with_details(
    root: &Path,
    details: &mut String,
    clear_journal: impl FnOnce(PathBuf) -> io::Result<()>,
) -> Result<Option<Recovered>> {
    reject_link(&root.join(crate::WORK_DIR))?;
    if !pending_update(root)? {
        return Ok(None);
    }
    let journal = read_journal(root)?;
    let work = root.join(crate::WORK_DIR).join(&journal.directory);
    reject_link(&work)?;
    if journal.complete {
        let applied = finalize(root, &work, &journal, &mut |_| Ok(()), &mut |_| {});
        return Ok(Some(Recovered::Completed { warning: applied.warning }));
    }
    let recovered = recovery_directory(root, &journal);
    let staging = work.join(STAGE);
    let restored = work.join(RESTORED);
    for dir in [&recovered, &staging, &restored] {
        reject_link(dir)?;
    }
    if staging.try_exists()? {
        undo_install(root, &work, &recovered, &journal)?;
        // Seal the undo phase before restoring additions. Repeating swaps
        // after moving additions out (or moving the whole tree) would take
        // the user's new top-level directories back out of the live package.
        rename_no_replace(&staging, &restored)?;
        File::open(&work)?.sync_all()?;
    }
    if restored.try_exists()? {
        recover_changes(root, &work, &recovered, &journal)?;
    } else {
        ensure!(recovered.is_dir(), "missing update staging tree: {}", staging.display());
    }
    *details = rollback_details(root, &work, &recovered, &journal);
    let message = format!("The update was interrupted and has been undone{details}.");
    // Publish the rescue location before clearing the last retry marker.
    // A stop before publication retries recovery, a stop after it leaves the
    // notice for startup. The helper can replace it with its detailed error.
    super::locks::write_notice(
        root,
        &super::Notice {
            kind: super::NoticeKind::Failed,
            from: journal.from,
            to: journal.to,
            message,
        },
    );
    clear_journal(active_path(root))?;
    let _ = fs::remove_dir_all(&work);
    Ok(Some(Recovered::RolledBack))
}

fn undo_install(root: &Path, work: &Path, recovered: &Path, journal: &Journal) -> Result<()> {
    let stage = work.join(STAGE).join(&journal.top);
    let backup = work.join(BACKUP);
    let displaced = work.join("displaced");
    for dir in [&stage, &backup, &displaced] {
        reject_link(dir)?;
    }
    resume_exchange(work, &stage, &backup, journal)?;
    for swap in journal.swaps.iter().rev() {
        let live = root.join(&swap.name);
        let staged = stage.join(&swap.name);
        let saved = backup.join(&swap.name);
        if swap.replace {
            if exists(&saved) {
                if !exists(&live) {
                    restore_carried_entry(&saved, &live)?;
                } else if !exists(&staged) {
                    exchange(work, &swap.name, &saved, &live, false)?;
                    finish_exchange(work, &saved, &staged)?;
                } else {
                    // An older helper could have backed up a file without
                    // installing its replacement. Keep both versions.
                    save_tree(&saved, recovered, &swap.name)?;
                }
            }
            let copy = displaced.join(&swap.name);
            if exists(&copy) && !exists(&staged) {
                restore_carried_entry(&copy, &staged)?;
            }
            continue;
        }
        // A live entry can also be a user addition at the path of an old
        // top-level file that the new version no longer ships.
        if !exists(&staged) && exists(&live) && (exists(&saved) || (swap.install && !swap.existed))
        {
            let parents = move_user_entry(&live, &staged).with_context(|| {
                format!("cannot move {} to {}", live.display(), staged.display())
            })?;
            parents.sync()?;
        }
        if swap.existed && exists(&saved) {
            if exists(&live) {
                // The staged package has not been published here. Retain the
                // concurrent addition separately from both package versions.
                save_tree(&live, recovered, &swap.name)?;
            }
            move_to_vacant_path(&saved, &live)?;
        }
    }
    for path in journal.carry.iter().rev() {
        for base in [stage.as_path(), root] {
            if let Some(parent) = replaced_parent(base, Path::new(path))? {
                bail!(
                    "cannot restore {path}: restore the original parent directory at {} and retry",
                    parent.display()
                );
            }
        }
        let live = root.join(path);
        let staged = stage.join(path);
        restore_carried_entry(&staged, &live).with_context(|| {
            format!("cannot restore {} from {}", live.display(), staged.display())
        })?;
    }
    // A previous helper might have linked the then-live file before a
    // second editor replaced it. Do not overwrite the first editor's inode.
    if displaced.try_exists()? {
        save_tree(&displaced, recovered, "displaced")?;
    }
    Ok(())
}

/// Removes work directories of updates that were downloaded but never applied, unless a
/// process still holds their lease. Directories of finished updates keep the user's changed
/// files and stay; a staging tree that their cleanup left behind is removed again.
pub fn prune_stale_jobs(root: &Path) -> Result<()> {
    prune_stale_jobs_with(root, |path| fs::remove_dir_all(path))
}

pub(super) fn prune_stale_jobs_with(
    root: &Path,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
) -> Result<()> {
    let base = root.join(crate::WORK_DIR);
    if !base.try_exists()? || pending_update(root)? {
        return Ok(());
    }
    reject_link(&base)?;
    for item in fs::read_dir(&base)? {
        // Another startup can finish the cleanup after read_dir yielded this entry.
        if let Err(error) = item.and_then(|item| prune_job(item, &mut remove))
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error.into());
        }
    }
    Ok(())
}

fn claim_for_cleanup(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn prune_job(
    item: fs::DirEntry,
    remove: &mut impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    if !item.file_name().to_str().is_some_and(|name| name.starts_with("job-"))
        || !item.file_type()?.is_dir()
    {
        return Ok(());
    }
    let job = item.path();
    let directory = File::open(&job)?;
    if !claim_for_cleanup(&directory)? {
        return Ok(());
    }
    // Keep both locks through removal, even after lease.lock is unlinked.
    let lease = match File::open(job.join(LEASE)) {
        Ok(file) if claim_for_cleanup(&file)? => Some(file),
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if applied_job(&job) {
        if exists(&job.join(STAGE)) {
            let _ = fs::remove_dir_all(job.join(STAGE));
        }
    } else if lease.is_some()
        || directory
            .metadata()?
            .modified()
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > UNLEASED_GRACE)
    {
        remove(&job)?;
    }
    Ok(())
}

/// Whether a work directory belongs to an applied update and is never pruned: it has its
/// record, or anything in its backup even when no record could be written. A download that
/// was never applied, or an update that was undone, leaves the backup empty.
fn applied_job(job: &Path) -> bool {
    let backup = job.join(BACKUP);
    exists(&job.join(RESULT))
        || exists(&job.join(KEPT_JOURNAL))
        || (exists(&backup)
            && fs::read_dir(&backup).map_or(true, |mut items| items.next().is_some()))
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
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error.into()),
    };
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
