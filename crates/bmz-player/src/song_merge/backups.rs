//! Finding and permanently deleting the backup folders that song merges leave in
//! `.bmz-merge-backups/merge-*` next to each source folder.

use super::*;
use crate::config::app_config::PathEntry;
use crate::paths::AppPaths;
use crate::storage::scan::is_excluded_name;
use serde::Serialize;
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

/// One `merge-*` folder: the backup of one merged source folder.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Slot {
    #[serde(serialize_with = "serialize_path")]
    pub path: PathBuf,
    #[serde(serialize_with = "serialize_path")]
    pub source: PathBuf,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Found {
    pub scope: Scope,
    pub slots: Vec<Slot>,
    /// Missing backups in the selected record. Only explicit dismissal changes their status.
    pub missing: BTreeSet<String>,
    /// Folders that could not be read while searching, so backups below them were not counted.
    pub unreadable: Vec<String>,
}

impl Found {
    pub fn bytes(&self) -> u64 {
        self.slots.iter().map(|slot| slot.bytes).sum()
    }

    /// Each `.bmz-merge-backups` folder with its slot count and size, in path order.
    pub fn locations(&self) -> Vec<(PathBuf, usize, u64)> {
        let mut locations: BTreeMap<PathBuf, (usize, u64)> = BTreeMap::new();
        for slot in &self.slots {
            if let Some(dir) = slot.path.parent() {
                let entry = locations.entry(dir.to_owned()).or_default();
                entry.0 += 1;
                entry.1 += slot.bytes;
            }
        }
        locations.into_iter().map(|(dir, (count, bytes))| (dir, count, bytes)).collect()
    }
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct DeleteReport {
    pub deleted: Vec<String>,
    pub bytes: u64,
    pub failed: Vec<DeleteFailure>,
    pub marker_errors: Vec<DeleteFailure>,
    /// A persistent deletion marker remains until the history update succeeds.
    pub record_error: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct DeleteFailure {
    pub slot: String,
    pub error: String,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) enum Scope {
    Batch(PathBuf),
    Library,
}

impl Scope {
    fn cleanup_roots<'a>(&self, registered: &'a [PathEntry]) -> Cow<'a, [PathEntry]> {
        match self {
            Self::Batch(_) => Cow::Borrowed(registered),
            // Disabling a root pauses song scanning. Its backups still belong to the library.
            Self::Library => Cow::Owned(
                registered
                    .iter()
                    .map(|root| PathEntry {
                        path: directory(Path::new(&root.path))
                            .ok()
                            .and_then(|dir| dir.into_os_string().into_string().ok())
                            .unwrap_or_else(|| root.path.clone()),
                        enabled: true,
                        recursive: root.recursive,
                    })
                    .collect(),
            ),
        }
    }
}

// This sibling survives a partial remove_dir_all, even if the entire slot is already gone.
const DELETING: &str = ".bmz-deleting";

fn marker(slot: &Path) -> PathBuf {
    let mut name = slot.as_os_str().to_owned();
    name.push(DELETING);
    PathBuf::from(name)
}

pub(super) fn is_deleting(slot: &Path) -> Result<bool> {
    let intent = marker(slot);
    match fs::symlink_metadata(&intent) {
        Ok(_) => {
            ensure!(plain(&intent)?.is_file(), "invalid deletion marker");
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn checked_slot(path: &Path) -> Result<PathBuf> {
    let parent = path.parent().context("missing backup directory")?;
    let name = path.file_name().context("missing backup slot")?;
    ensure!(
        parent.file_name().is_some_and(|n| n == BACKUPS)
            && name.to_string_lossy().starts_with("merge-"),
        "not a song merge backup"
    );
    let slot = directory(parent)?.join(name);
    match fs::symlink_metadata(&slot) {
        Ok(_) => {
            directory(&slot)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(slot)
}

/// A slot contains one original song directory and optionally its partial-merge marker.
fn original_source(slot: &Path, roots: &[PathEntry]) -> Result<PathBuf> {
    let mut song: Option<PathBuf> = None;
    if is_deleting(slot)? {
        let name: PathBuf = serde_json::from_slice(&fs::read(marker(slot))?)?;
        ensure!(name.file_name().is_some_and(|n| n == name.as_os_str()), "invalid source name");
        song = Some(name);
    }
    let mut partial = None;
    if slot.try_exists()? {
        for entry in fs::read_dir(slot)? {
            let entry = entry?;
            let name = PathBuf::from(entry.file_name());
            if plain(&entry.path())?.is_dir() {
                ensure!(song.as_ref().is_none_or(|s| s == &name), "unexpected backup contents");
                song = Some(name);
            } else {
                ensure!(partial.replace(name).is_none(), "unexpected backup contents");
            }
        }
    }
    let song = song.context("backup has no source folder")?;
    if let Some(partial) = partial {
        ensure!(
            partial.as_os_str() == operations::partial_marker(song.as_os_str()),
            "unexpected backup contents"
        );
    }
    let parent = slot.parent().and_then(Path::parent).context("missing source parent")?;
    let source = parent.join(song);
    candidates::eligible(&source, roots)?;
    ensure!(within_physical_root(&source, roots), "outside enabled song roots");
    Ok(source)
}

// Callers supply a canonical directory, or a direct child of one for a missing source.
fn within_physical_root(path: &Path, roots: &[PathEntry]) -> bool {
    roots.iter().any(|r| {
        candidates::within(path, std::slice::from_ref(r))
            && directory(Path::new(&r.path))
                .is_ok_and(|root| path == root || (r.recursive && path.starts_with(root)))
    })
}

type SlotPaths = BTreeSet<(PathBuf, Option<PathBuf>)>;

/// Only an accessible source parent can establish that an old backup is actually gone.
fn missing_backup(backup: &Path, roots: &[PathEntry]) -> Result<bool> {
    if backup.try_exists()? {
        return Ok(false);
    }
    let slot = backup.parent().context("missing recorded slot")?;
    let backups = slot.parent().context("missing backup directory")?;
    ensure!(
        backups.file_name().is_some_and(|n| n == BACKUPS)
            && slot.file_name().is_some_and(|n| n.to_string_lossy().starts_with("merge-")),
        "not a song merge backup"
    );
    let parent = directory(backups.parent().context("missing original parent")?)?;
    let source = parent.join(backup.file_name().context("missing source name")?);
    candidates::eligible(&source, roots)?;
    ensure!(within_physical_root(&source, roots), "outside enabled song roots");
    for dir in [backups, slot, backup] {
        match fs::symlink_metadata(dir) {
            Ok(_) => {
                directory(dir)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(e) => return Err(e.into()),
        }
        if dir == backups && is_deleting(slot)? {
            return Ok(false);
        }
    }
    Ok(false)
}

pub(crate) fn dismiss_missing(
    paths: &AppPaths,
    roots: &[PathEntry],
    record: &Path,
    selected: &BTreeSet<String>,
) -> Result<Vec<String>> {
    let _lock = operations::lock(&paths.library_db)?;
    let mut manifest = batch::load_manifest(record)?;
    let mut dismissed = vec![];
    for entry in &mut manifest.entries {
        if entry.pending() && selected.contains(&entry.backup) {
            let backup = Path::new(&entry.backup);
            ensure!(
                missing_backup(backup, roots)?,
                "backup changed since preview: {}",
                entry.backup
            );
            entry.dismissed = true;
            dismissed.push(display_path(backup.parent().context("missing recorded slot")?));
        }
    }
    if !dismissed.is_empty() {
        batch::write_manifest(record, &manifest)?;
    }
    Ok(dismissed)
}

fn recorded_slots(record: &Path, roots: &[PathEntry], found: &mut Found) -> Result<SlotPaths> {
    let mut paths = SlotPaths::new();
    let manifest = batch::load_manifest(record)?;
    for entry in manifest.entries {
        let backup = Path::new(&entry.backup);
        let slot = backup.parent().context("missing recorded slot")?;
        let source = slot
            .parent()
            .and_then(Path::parent)
            .zip(backup.file_name())
            .map(|(parent, name)| parent.join(name))
            .context("invalid recorded backup")?;
        ensure!(
            candidates::key(&source) == candidates::key(Path::new(&entry.source))
                && candidates::key(&source)
                    .starts_with(candidates::key(Path::new(&manifest.source_root))),
            "recorded backup does not belong to the source folder"
        );
        if entry.pending() {
            match missing_backup(backup, roots) {
                Ok(true) => {
                    found.missing.insert(entry.backup);
                    continue;
                }
                Ok(false) => {}
                Err(error) => {
                    found.unreadable.push(format!("{}: {error:#}", display_path(backup)));
                    continue;
                }
            }
        }
        if is_deleting(slot)? || (!entry.deleted && !entry.dismissed && slot.try_exists()?) {
            paths.insert((slot.to_owned(), Some(source)));
        }
    }
    Ok(paths)
}

fn library_slots(
    roots: &[PathEntry],
    unreadable: &mut Vec<String>,
    progress: &impl Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<SlotPaths> {
    let mut paths = SlotPaths::new();
    let mut stack: Vec<_> =
        roots.iter().filter(|root| root.recursive).map(|root| PathBuf::from(&root.path)).collect();
    let mut visited = BTreeSet::new();
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(batch::Cancelled.into());
        }
        if !visited.insert(dir.clone()) {
            continue;
        }
        if visited.len().is_multiple_of(64) {
            progress(visited.len(), 0);
        }
        let entries = directory(&dir).and_then(|dir| Ok(fs::read_dir(dir)?));
        let Ok(entries) = entries else {
            unreadable.push(display_path(&dir));
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                unreadable.push(display_path(&dir));
                continue;
            };
            let name = entry.file_name();
            let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if dir.file_name().is_some_and(|n| n == BACKUPS) {
                let name = name.to_string_lossy();
                if name.starts_with("merge-") {
                    if is_dir {
                        paths.insert((entry.path(), None));
                    } else if let Some(slot) = name.strip_suffix(DELETING) {
                        paths.insert((dir.join(slot), None));
                    }
                }
            } else if is_dir && (name == BACKUPS || !is_excluded_name(&name)) {
                stack.push(entry.path());
            }
        }
    }
    Ok(paths)
}

fn measure(
    path: &Path,
    expected: Option<&Path>,
    roots: &[PathEntry],
    cancel: &AtomicBool,
) -> Result<Slot> {
    let path = checked_slot(path)?;
    let source = original_source(&path, roots)?;
    ensure!(
        expected.is_none_or(|s| candidates::key(s) == candidates::key(&source)),
        "recorded source changed"
    );
    let mut slot = Slot { path, source, files: 0, bytes: 0 };
    let mut stack = Vec::new();
    if slot.path.try_exists()? {
        stack.push(slot.path.clone());
    }
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(directory(&dir)?)? {
            if cancel.load(Ordering::Relaxed) {
                return Err(batch::Cancelled.into());
            }
            let path = entry?.path();
            let meta = plain(&path)?;
            if meta.is_dir() {
                stack.push(path);
            } else {
                slot.files += 1;
                slot.bytes += meta.len();
            }
        }
    }
    Ok(slot)
}

pub(crate) fn find(
    roots: &[PathEntry],
    scope: &Scope,
    progress: impl Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<Found> {
    let mut found =
        Found { scope: scope.clone(), slots: vec![], missing: BTreeSet::new(), unreadable: vec![] };
    let roots = scope.cleanup_roots(roots);
    let paths = match scope {
        Scope::Batch(record) => recorded_slots(record, &roots, &mut found)?,
        Scope::Library => library_slots(&roots, &mut found.unreadable, &progress, cancel)?,
    };
    let total = paths.len();
    for (i, (path, expected)) in paths.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(batch::Cancelled.into());
        }
        match measure(&path, expected.as_deref(), &roots, cancel) {
            Ok(slot) => found.slots.push(slot),
            Err(e) if e.is::<batch::Cancelled>() => return Err(e),
            Err(e) => found.unreadable.push(format!("{}: {e:#}", display_path(&path))),
        }
        progress(i + 1, total);
    }
    Ok(found)
}

/// Publish intent before removing the first file. Both restore entry points refuse marked slots.
pub(super) fn begin_delete(slot: &Slot, roots: &[PathEntry]) -> Result<PathBuf> {
    let path = checked_slot(&slot.path)?;
    let source = original_source(&path, roots)?;
    ensure!(
        candidates::key(&source) == candidates::key(&slot.source),
        "backup changed since preview"
    );
    if !is_deleting(&path)? {
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().context("missing slot parent")?)?;
        serde_json::to_writer(
            file.as_file_mut(),
            Path::new(source.file_name().context("missing song name")?),
        )?;
        file.as_file().sync_all()?;
        file.persist_noclobber(marker(&path))?;
    }
    Ok(path)
}

pub(crate) fn delete(
    paths: &AppPaths,
    roots: &[PathEntry],
    found: &Found,
    progress: impl Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<DeleteReport> {
    let _lock = operations::lock(&paths.library_db)?;
    let roots = found.scope.cleanup_roots(roots);
    let slots = &found.slots;
    let mut report = DeleteReport::default();
    let mut deleted = vec![];
    progress(0, slots.len());
    for (done, slot) in slots.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let result = begin_delete(slot, &roots).and_then(|path| {
            if path.try_exists()? {
                fs::remove_dir_all(directory(&path)?)?;
            }
            Ok(path)
        });
        match result {
            Ok(path) => {
                report.deleted.push(display_path(&path));
                report.bytes += slot.bytes;
                deleted.push(path);
            }
            Err(error) => report.failed.push(DeleteFailure {
                slot: display_path(&slot.path),
                error: format!("{error:#}"),
            }),
        }
        progress(done + 1, slots.len());
    }
    if !deleted.is_empty() {
        if let Err(error) =
            batch::record_backup_outcome(paths, &deleted, batch::BackupOutcome::Deleted)
        {
            report.record_error = Some(format!("{error:#}"));
            return Ok(report);
        }
        for path in deleted {
            let cleanup = checked_slot(&path).and_then(|slot| Ok(fs::remove_file(marker(&slot))?));
            if let Err(error) = cleanup {
                report
                    .marker_errors
                    .push(DeleteFailure { slot: display_path(&path), error: format!("{error:#}") });
            } else if let Some(parent) = path.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
    Ok(report)
}
