//! The locks that keep an update apart from running BMZ processes, and what a process does
//! at startup.
//!
//! - `updater/update.lock`: held exclusively by the helper from its checks until it starts the
//!   updated package, and by a recovery. A starting process holds it shared only while it
//!   checks the journal and takes its instance lock, so no process starts in the middle of an
//!   update.
//! - `updater/instance.lock`: held shared by every BMZ process of the package for its life.
//!   The helper takes it exclusively once the player has exited. Nobody converts a shared
//!   lock into an exclusive one, which `flock` does not do atomically.
use super::{BuildManifest, Recovered, apply};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{fs::File, path::Path};

const NOTICE: &str = "updater/notice.json";
const FALLBACK: &str = "updater/notice-fallback.json";
const MAX_NOTICE_BYTES: usize = 64 * 1024;

pub(super) struct Locks {
    pub update: File,
    pub instance: File,
}

impl Locks {
    /// `None` for a package directory where this user cannot create the lock files.
    pub(super) fn open(root: &Path) -> Result<Option<Self>> {
        let Some(update) = super::open_lock(root, crate::UPDATE_LOCK)? else {
            return Ok(None);
        };
        let Some(instance) = super::open_lock(root, crate::INSTANCE_LOCK)? else {
            return Ok(None);
        };
        Ok(Some(Self { update, instance }))
    }
}

fn busy() -> anyhow::Error {
    anyhow::anyhow!("BMZ Player is being updated. Start it again when the update has finished.")
}

/// What a process of the package does after the startup checks.
#[derive(Debug)]
pub enum Startup {
    Running {
        /// The shared instance lock, held for the life of the process. `None` for a package
        /// directory without lock files that this user cannot create.
        lock: Option<File>,
        /// What the last update left for the player to show.
        notice: Option<Notice>,
        /// A cleanup that failed during the startup; the process can still run.
        warning: Option<String>,
    },
    /// The package is not the version of this process any more, or an interrupted update was
    /// undone: start the launcher again.
    Restart,
}

/// Checks the package before a process runs from it. `restarted` is set when the process was
/// started again by [`Startup::Restart`]; it then runs even when its version and the package
/// still disagree.
pub fn startup(root: &Path, version: &str, restarted: bool) -> Result<Startup> {
    let mut status = startup_deferred(root, version, restarted)?;
    if let Startup::Running { lock: Some(_), notice, .. } = &mut status {
        *notice = take_notice(root);
    }
    Ok(status)
}

/// Like [`startup`], but leave the notice on disk until [`take_notice`].
/// CLI commands, viewers and child processes cannot show the update dialog.
pub fn startup_deferred(root: &Path, version: &str, restarted: bool) -> Result<Startup> {
    let Some(locks) = Locks::open(root)? else {
        return Ok(Startup::Running { lock: None, notice: None, warning: None });
    };
    locks.update.try_lock_shared().map_err(|_| busy())?;
    let mut warning = None;
    if apply::pending_update(root)? {
        // Recovery needs both locks exclusively; this process holds none while it waits.
        locks.update.unlock()?;
        let recovered = recover_exclusive(root)?;
        locks.update.try_lock_shared().map_err(|_| busy())?;
        if apply::pending_complete(root)? == Some(false) {
            bail!("an interrupted update could not be undone; start BMZ Player again");
        }
        match recovered {
            Some(Recovered::RolledBack) if !restarted => return Ok(Startup::Restart),
            Some(Recovered::Completed { warning: Some(message) }) => warning = Some(message),
            _ => {}
        }
    }
    // A process that started before an update finished runs the old binary.
    if !restarted && BuildManifest::read(root).is_ok_and(|manifest| manifest.version != version) {
        return Ok(Startup::Restart);
    }
    locks.instance.try_lock_shared().map_err(|_| busy())?;
    if let Err(error) = apply::prune_stale_jobs(root) {
        warning.get_or_insert_with(|| format!("could not remove unused update files: {error:#}"));
    }
    locks.update.unlock()?;
    Ok(Startup::Running { lock: Some(locks.instance), notice: None, warning })
}

/// Finishes or undoes an interrupted update when no BMZ process of the package runs and no
/// other update or recovery is in progress.
pub fn recover_exclusive(root: &Path) -> Result<Option<Recovered>> {
    let locks = Locks::open(root)?.context("cannot lock the package directory")?;
    locks.update.try_lock().map_err(|_| busy())?;
    locks.instance.try_lock().map_err(|_| {
        anyhow::anyhow!(
            "an interrupted update must be finished, but another BMZ Player from this folder \
             is still running; close it and start BMZ Player again"
        )
    })?;
    apply::recover(root)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    /// The update was not applied; the previous version runs.
    Failed,
    /// The update was applied, but some old files could not be removed.
    Cleanup,
}

/// What the helper leaves for the player it starts after an update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    pub kind: NoticeKind,
    pub from: String,
    pub to: String,
    /// The details, in English.
    pub message: String,
}

impl Notice {
    pub(super) fn fits(&self) -> bool {
        // Include JSON escaping and the version fields, as in atomic_json.
        serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= MAX_NOTICE_BYTES)
    }
}

pub(super) fn write_notice(root: &Path, notice: &Notice) {
    use std::io::Write;

    // Recovery is complete. If a busy file blocks publication, keep the
    // details available without blocking startup of the restored player.
    let primary = root.join(NOTICE);
    let fallback = root.join(FALLBACK);
    match crate::transaction::atomic_json(&primary, notice) {
        Ok(()) => {
            let _ = std::fs::remove_file(fallback);
        }
        Err(error) => match crate::transaction::atomic_json(&fallback, notice) {
            Ok(()) => {
                let _ = std::fs::remove_file(primary);
            }
            Err(other) => {
                let _ = writeln!(
                    std::io::stderr(),
                    "Could not save the update notice ({error:#}, {other:#}): {}",
                    notice.message
                );
            }
        },
    }
}

/// Recovery can finish before a graphical instance shows the previous warning.
/// The updater holds the exclusive locks here. Leave unrelated notices alone.
pub(super) fn clear_cleanup_notice(root: &Path, from: &str, to: &str) {
    for name in [NOTICE, FALLBACK] {
        let path = root.join(name);
        if let Some(bytes) = notice_bytes(&path)
            && bytes.len() <= MAX_NOTICE_BYTES
            && let Ok(notice) = serde_json::from_slice::<Notice>(&bytes)
            && notice.kind == NoticeKind::Cleanup
            && notice.from == from
            && notice.to == to
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn notice_bytes(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;

    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path).ok()?.take(MAX_NOTICE_BYTES as u64 + 1).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Take the update notice when ready to display it, while holding the instance lock.
pub fn take_notice(root: &Path) -> Option<Notice> {
    [NOTICE, FALLBACK].into_iter().find_map(|name| {
        let path = root.join(name);
        let bytes = notice_bytes(&path)?;
        if let Err(error) = std::fs::remove_file(&path)
            && error.kind() == std::io::ErrorKind::NotFound
        {
            // Another instance already took this notice.
            return None;
        }
        (bytes.len() <= MAX_NOTICE_BYTES).then(|| serde_json::from_slice(&bytes).ok()).flatten()
    })
}
