//! Finding and permanently deleting the backup folders that song merges leave in
//! `.bmz-merge-backups/merge-*` next to each source folder.

use super::*;
use crate::config::app_config::PathEntry;
use crate::paths::AppPaths;
use crate::storage::scan::is_excluded_name;
use serde::Serialize;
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
    Folder(PathBuf),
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

fn recorded_slots(record: &Path) -> Result<SlotPaths> {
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
        if is_deleting(slot)? || (!entry.deleted && slot.try_exists()?) {
            paths.insert((slot.to_owned(), Some(source)));
        }
    }
    Ok(paths)
}

fn folder_slots(
    selected: &Path,
    roots: &[PathEntry],
    unreadable: &mut Vec<String>,
    progress: &impl Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<SlotPaths> {
    let mut paths = SlotPaths::new();
    let scope = directory(selected)?;
    ensure!(within_physical_root(&scope, roots), "outside enabled song roots");
    let key = candidates::key(&scope);
    let mut stack = Vec::new();
    for root in roots.iter().filter(|r| r.enabled && r.recursive) {
        let root_path = Path::new(&root.path);
        let root_key = candidates::key(root_path);
        if !key.starts_with(&root_key) && !root_key.starts_with(&key) {
            continue;
        }
        let Ok(root_dir) = directory(root_path) else {
            unreadable.push(display_path(root_path));
            continue;
        };
        if scope.starts_with(&root_dir) {
            stack.push(scope.clone());
            break;
        }
        if root_dir.starts_with(&scope) {
            stack.push(root_dir);
        }
    }
    let mut visited = BTreeSet::new();
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(batch::Cancelled.into());
        }
        if !visited.insert(candidates::key(&dir)) {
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
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            if name == BACKUPS {
                let backups = entry.path();
                let slots = directory(&backups).and_then(|p| Ok(fs::read_dir(p)?));
                let Ok(slots) = slots else {
                    unreadable.push(display_path(&backups));
                    continue;
                };
                for child in slots {
                    let Ok(child) = child else {
                        unreadable.push(display_path(&backups));
                        continue;
                    };
                    let name = child.file_name();
                    let name = name.to_string_lossy();
                    if !name.starts_with("merge-") {
                        continue;
                    }
                    if child.file_type().is_ok_and(|kind| kind.is_dir()) {
                        paths.insert((child.path(), None));
                    } else if let Some(slot) = name.strip_suffix(DELETING) {
                        paths.insert((backups.join(slot), None));
                    }
                }
            } else if !is_excluded_name(&name) {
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
    let mut found = Found { scope: scope.clone(), slots: vec![], unreadable: vec![] };
    let paths = match scope {
        Scope::Batch(record) => recorded_slots(record)?,
        Scope::Folder(dir) => folder_slots(dir, roots, &mut found.unreadable, &progress, cancel)?,
    };
    let total = paths.len();
    for (i, (path, expected)) in paths.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(batch::Cancelled.into());
        }
        match measure(&path, expected.as_deref(), roots, cancel) {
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
    slots: &[Slot],
    progress: impl Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<DeleteReport> {
    let _lock = operations::lock(&paths.library_db)?;
    let mut report = DeleteReport::default();
    let mut deleted = vec![];
    progress(0, slots.len());
    for (done, slot) in slots.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let result = begin_delete(slot, roots).and_then(|path| {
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
                    .failed
                    .push(DeleteFailure { slot: display_path(&path), error: format!("{error:#}") });
            } else if let Some(parent) = path.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
    Ok(report)
}
