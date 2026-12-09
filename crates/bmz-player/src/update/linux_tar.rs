//! In-app updates of the Linux tar.gz package, on the player's side: the startup checks, the
//! instance lock, and the hand-off to the helper. The helper (`bmz-updater`, copied into
//! `updater/`) replaces the files once every BMZ process of the package has exited, and starts
//! the launcher again. See `bmz_updater::linux_tar`.
use super::{PUBLIC_KEY, current_version};
use crate::distribution::DistributionKind;
use anyhow::{Context, Result};
use bmz_updater::{
    linux_tar::{self as package, BuildManifest, Notice, Startup},
    process::{Handoff, Request},
};
use std::{
    fs::File,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

/// This process's shared instance lock, held until it exits. The helper waits for it.
static INSTANCE_LOCK: Mutex<Option<File>> = Mutex::new(None);
/// What the last update left for this launch to show.
static NOTICE: Mutex<Option<Notice>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The package directory, for any version of the package.
fn package_root() -> Option<PathBuf> {
    let distribution = crate::distribution::current();
    (distribution.kind == DistributionKind::LinuxTar)
        .then(|| distribution.package_root.clone())
        .flatten()
}

/// The extracted release package this binary runs from, when its manifest names this version.
pub fn installed() -> Option<(PathBuf, BuildManifest)> {
    let root = package_root()?;
    let manifest = BuildManifest::read(&root).ok()?;
    (manifest.version == current_version()).then_some((root, manifest))
}

/// Whether the package at `root` can update itself: an official build that can verify
/// releases, ships the update helper, and sits in a package directory this user can change.
pub fn in_app_available(root: &Path) -> bool {
    PUBLIC_KEY.is_some_and(|key| !key.is_empty())
        && BuildManifest::read(root).is_ok_and(|manifest| {
            manifest.version == current_version()
                && manifest.files.runtime.contains_key(package::HELPER)
        })
        && package::package_writable(root)
}

/// Checks the package before this process uses it, and holds the shared instance lock for
/// the life of the process.
///
/// When the package is not this binary's version any more (an update finished while this
/// process was starting, or an interrupted update was undone), the launcher is started again
/// in place of this process when `may_restart` is set; this returns only on failure then.
/// Processes that BMZ Player starts for itself pass false and keep running.
pub fn startup(may_restart: bool) -> Result<()> {
    let Some(root) = package_root() else {
        return Ok(());
    };
    let restarted = !may_restart || std::env::var_os(package::RESTARTED_ENV).is_some();
    match package::startup(&root, current_version(), restarted)? {
        Startup::Running { lock: instance, notice, warning } => {
            if let Some(warning) = warning {
                crate::stdio::stderr_line(format_args!("Warning: {warning}"));
            }
            *lock(&INSTANCE_LOCK) = instance;
            *lock(&NOTICE) = notice;
            Ok(())
        }
        Startup::Restart => {
            crate::stdio::stderr_line(format_args!(
                "BMZ Player in {} changed while it was starting. Starting it again.",
                root.display()
            ));
            let error = crate::external_process::desktop_command(root.join(package::LAUNCHER))
                .args(std::env::args_os().skip(1))
                .env(package::RESTARTED_ENV, "1")
                .exec();
            Err(error).context("could not start BMZ Player again")
        }
    }
}

/// What the last update left for this launch to show, once.
pub fn take_notice() -> Option<Notice> {
    lock(&NOTICE).take()
}

/// Starts the helper for the update prepared in `request.work`. The helper checks the update
/// and waits; committing the returned hand-off lets it apply the update after this process
/// has exited. It starts with the environment the user started BMZ Player with.
pub fn start(request: &Request) -> Result<Handoff> {
    package::start(request, |helper| crate::external_process::desktop_command(helper))
}

/// A prepared work directory, removed unless it is handed to the helper.
#[derive(Debug)]
pub(super) struct PreparedWork {
    _lease: File,
    path: PathBuf,
    handed_over: AtomicBool,
}

impl PreparedWork {
    pub(super) fn new(work: package::WorkDir) -> Self {
        Self { _lease: work.lease, path: work.path, handed_over: AtomicBool::new(false) }
    }

    pub(super) fn hand_over(&self) {
        self.handed_over.store(true, Ordering::SeqCst);
    }
}

impl Drop for PreparedWork {
    fn drop(&mut self) {
        if !self.handed_over.load(Ordering::SeqCst)
            && let Err(error) = std::fs::remove_dir_all(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %self.path.display(), "failed to remove unused update");
        }
    }
}
