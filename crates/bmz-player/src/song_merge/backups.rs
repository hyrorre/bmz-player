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
    /// The source folders kept in this slot, usually one.
    pub folders: Vec<String>,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Found {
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
    /// Batch records could not be updated; restoring a deleted backup from them fails later.
    pub record_error: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct DeleteFailure {
    pub slot: String,
    pub error: String,
}

/// Enabled roots, without roots nested in another one.
fn starts(roots: &[PathEntry]) -> Vec<PathBuf> {
    let mut starts: Vec<(PathBuf, PathBuf)> = roots
        .iter()
        .filter(|root| root.enabled)
        .map(|root| (candidates::key(Path::new(&root.path)), PathBuf::from(&root.path)))
        .collect();
    starts.sort();
    let mut kept: Vec<(PathBuf, PathBuf)> = vec![];
    for (key, path) in starts {
        if !kept.iter().any(|(known, _)| key.starts_with(known)) {
            kept.push((key, path));
        }
    }
    kept.into_iter().map(|(_, path)| path).collect()
}

/// Every merge backup under the enabled song roots. Links and junctions are not followed,
/// and names the library scan always skips are not searched.
pub(crate) fn find(
    roots: &[PathEntry],
    progress: impl Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<Found> {
    let mut found = Found::default();
    let mut stack = starts(roots);
    let mut visited = 0;
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(batch::Cancelled.into());
        }
        visited += 1;
        if visited % 64 == 0 {
            progress(visited, 0);
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => {
                found.unreadable.push(display_path(&dir));
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                found.unreadable.push(display_path(&dir));
                break;
            };
            // `is_dir` is false for symbolic links and junctions.
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            if name == BACKUPS {
                slots(&entry.path(), &mut found);
            } else if !is_excluded_name(&name) {
                stack.push(entry.path());
            }
        }
    }
    progress(visited, 0);
    found.slots.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

fn slots(backups: &Path, found: &mut Found) {
    let Ok(entries) = fs::read_dir(backups) else {
        found.unreadable.push(display_path(backups));
        return;
    };
    for entry in entries.flatten() {
        let is_slot = entry.file_type().is_ok_and(|kind| kind.is_dir())
            && entry.file_name().to_string_lossy().starts_with("merge-");
        if is_slot {
            found.slots.push(measure(entry.path(), &mut found.unreadable));
        }
    }
}

fn measure(path: PathBuf, unreadable: &mut Vec<String>) -> Slot {
    let mut slot = Slot { path, folders: vec![], files: 0, bytes: 0 };
    let mut stack = vec![slot.path.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            unreadable.push(display_path(&dir));
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if dir == slot.path {
                    slot.folders.push(entry.file_name().to_string_lossy().into_owned());
                }
                stack.push(entry.path());
            } else {
                slot.files += 1;
                slot.bytes += entry.metadata().map_or(0, |m| m.len());
            }
        }
    }
    slot.folders.sort();
    slot
}

fn remove(slot: &Path, roots: &[PathEntry]) -> Result<()> {
    let backups = slot.parent().context("missing backup directory")?;
    ensure!(
        backups.file_name().is_some_and(|n| n == BACKUPS)
            && slot.file_name().is_some_and(|n| n.to_string_lossy().starts_with("merge-")),
        "not a song merge backup"
    );
    let key = candidates::key(slot);
    ensure!(
        starts(roots).iter().any(|root| key.starts_with(candidates::key(root))),
        "outside enabled song roots"
    );
    for dir in [backups, slot] {
        ensure!(plain(dir)?.is_dir(), "expected directory: {}", display_path(dir));
    }
    fs::remove_dir_all(slot)?;
    // Leave the backup folder only while other backups remain in it.
    let _ = fs::remove_dir(backups);
    Ok(())
}

/// Permanently delete the listed backups, then mark them as gone in the batch records.
pub(crate) fn delete(
    paths: &AppPaths,
    roots: &[PathEntry],
    slots: &[Slot],
    progress: impl Fn(usize, usize),
    cancel: &AtomicBool,
) -> Result<DeleteReport> {
    let mut report = DeleteReport::default();
    let mut deleted = vec![];
    progress(0, slots.len());
    for (done, slot) in slots.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        match remove(&slot.path, roots) {
            Ok(()) => {
                report.deleted.push(display_path(&slot.path));
                report.bytes += slot.bytes;
                deleted.push(slot.path.clone());
            }
            Err(error) => report.failed.push(DeleteFailure {
                slot: display_path(&slot.path),
                error: format!("{error:#}"),
            }),
        }
        progress(done + 1, slots.len());
    }
    if !deleted.is_empty()
        && let Err(error) = batch::forget_backups(paths, &deleted)
    {
        report.record_error = Some(format!("{error:#}"));
    }
    Ok(report)
}
