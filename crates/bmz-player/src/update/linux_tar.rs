//! In-app updates of the Linux tar.gz package: the instance lock, the replacement of the
//! package files, the restart through the launcher, and the recovery of an interrupted
//! update at startup. The file operations are in `bmz_updater::linux_tar`.
use super::{Handoff, PUBLIC_KEY, current_version};
use crate::distribution::DistributionKind;
use anyhow::{Context, Result, anyhow, bail, ensure};
use bmz_updater::{linux_tar as package, linux_tar::BuildManifest, process::RestartContext};
use std::{
    fs::File,
    io::Read,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// This process's shared instance lock. An update converts it to exclusive.
static INSTANCE_LOCK: Mutex<Option<File>> = Mutex::new(None);
/// The update being applied, joined before the process exits.
static APPLYING: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
/// Set once the updated package is in place and the player should start it on exit.
static RESTART: Mutex<Option<Restart>> = Mutex::new(None);
/// How long the new version may take to print its version.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug)]
pub struct Restart {
    root: PathBuf,
    context: RestartContext,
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
/// releases, and a package directory this user can change.
pub fn in_app_available(root: &Path) -> bool {
    PUBLIC_KEY.is_some_and(|key| !key.is_empty())
        && BuildManifest::read(root).is_ok_and(|manifest| manifest.version == current_version())
        && package::package_writable(root)
}

/// Holds the shared instance lock for this process. An update that was interrupted is
/// undone first, and the restored version is started in place of this process.
pub fn startup() -> Result<()> {
    let Some(root) = package_root() else {
        return Ok(());
    };
    let Some(lock) = package::open_instance_lock(&root)? else {
        return Ok(());
    };
    let busy =
        || anyhow!("BMZ Player is being updated. Start it again when the update has finished.");
    if package::pending_update(&root)? {
        lock.try_lock().map_err(|_| busy())?;
        let recovered = package::recover(&root).context(
            "an interrupted update could not be undone; close every BMZ Player and start it again",
        )?;
        if recovered == Some(package::Recovered::RolledBack) {
            crate::stdio::stderr_line(format_args!(
                "An interrupted update was undone. Starting the previous version again."
            ));
            drop(lock);
            // This binary may be the new version; start the restored one instead.
            let error = launcher_command(&root).args(std::env::args_os().skip(1)).exec();
            return Err(error).context("could not start the restored BMZ Player");
        }
    }
    lock.try_lock_shared().map_err(|_| busy())?;
    if let Err(error) = package::prune_stale_jobs(&root) {
        crate::stdio::stderr_line(format_args!(
            "Warning: could not remove unused update files: {error:#}"
        ));
    }
    *lock_guard() = Some(lock);
    Ok(())
}

fn lock_guard() -> MutexGuard<'static, Option<File>> {
    lock(&INSTANCE_LOCK)
}

/// The launcher with the environment the user started it with.
fn launcher_command(root: &Path) -> Command {
    crate::external_process::desktop_command(root.join(package::LAUNCHER))
}

/// A prepared work directory, removed unless the update is applied.
#[derive(Debug)]
pub(super) struct PreparedWork {
    _lease: File,
    path: PathBuf,
    applied: AtomicBool,
}

impl PreparedWork {
    pub(super) fn new(work: package::WorkDir) -> Self {
        Self { _lease: work.lease, path: work.path, applied: AtomicBool::new(false) }
    }

    pub(super) fn take(&self) -> PathBuf {
        self.applied.store(true, Ordering::SeqCst);
        self.path.clone()
    }
}

impl Drop for PreparedWork {
    fn drop(&mut self) {
        if !self.applied.load(Ordering::SeqCst)
            && let Err(error) = std::fs::remove_dir_all(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %self.path.display(), "failed to remove unused update");
        }
    }
}

/// Applies the prepared update on its own thread. On success the result asks the player to
/// close and start the new version; on failure the previous version is in place again.
pub fn spawn_apply(
    work: PathBuf,
    restart: RestartContext,
    failed: String,
    tx: Sender<Result<Handoff>>,
) -> Result<()> {
    let root = package_root().context("missing package directory")?;
    let handle = std::thread::Builder::new().name("update-apply".into()).spawn(move || {
        let result = apply(&root, &work)
            .map(|()| Handoff::Restart(Restart { root, context: restart }))
            .map_err(|error| {
                tracing::error!(error = %format!("{error:#}"), "Linux package update failed");
                anyhow!("{failed}\n{error:#}")
            });
        let _ = tx.send(result);
    })?;
    *lock(&APPLYING) = Some(handle);
    Ok(())
}

fn apply(root: &Path, work: &Path) -> Result<()> {
    let guard = lock_guard();
    let instance = guard.as_ref().context("the package directory has no instance lock")?;
    // Converting a shared flock to exclusive releases it when another process holds one.
    if instance.try_lock().is_err() {
        let _ = instance.try_lock_shared();
        bail!("another BMZ Player is running from this folder; close it and try again");
    }
    let result = package::apply(root, work, check_new_version, |_| Ok(()));
    match result {
        Ok(applied) => {
            tracing::info!(
                from = %applied.from,
                to = %applied.to,
                kept = applied.kept.len(),
                job = ?applied.job,
                "updated Linux package"
            );
            // Keep the lock exclusive until the new version replaces this process.
            Ok(())
        }
        Err(error) => {
            let _ = instance.try_lock_shared();
            Err(error)
        }
    }
}

/// Runs `<root>/bmz-player --version`, which loads every library the new version links.
fn check_new_version(root: &Path, version: &str) -> Result<()> {
    check_version(launcher_command(root), version, CHECK_TIMEOUT)
}

fn check_version(mut command: Command, version: &str, timeout: Duration) -> Result<()> {
    let mut child = command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not start the new version")?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("the new version did not start within {} seconds", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let read = |stream: Option<&mut dyn Read>| {
        let mut text = String::new();
        if let Some(stream) = stream {
            let _ = stream.take(4096).read_to_string(&mut text);
        }
        text
    };
    let stdout = read(child.stdout.as_mut().map(|stream| stream as &mut dyn Read));
    let stderr = read(child.stderr.as_mut().map(|stream| stream as &mut dyn Read));
    ensure!(status.success(), "the new version failed to start ({status}): {}", stderr.trim());
    ensure!(
        stdout.starts_with(&format!("bmz-player {version} (")),
        "the new version reported {:?}",
        stdout.lines().next().unwrap_or_default()
    );
    Ok(())
}

pub(super) fn request_restart(restart: Restart) {
    *lock(&RESTART) = Some(restart);
}

/// Waits for an update that is still being applied, so that closing the window does not
/// end the process in the middle of it.
pub fn finish_apply() {
    if let Some(handle) = lock(&APPLYING).take() {
        let _ = handle.join();
    }
}

pub fn take_restart() -> Option<Restart> {
    lock(&RESTART).take()
}

/// Replaces this process with the updated package, with the same storage and profile.
/// Returns only on failure.
pub fn restart(restart: Restart) -> anyhow::Error {
    anyhow::Error::new(restart_command(&restart).exec())
        .context("BMZ Player was updated but could not restart; start it again")
}

fn restart_command(restart: &Restart) -> Command {
    let mut command = launcher_command(&restart.root);
    let context = &restart.context;
    let profile = &context.profile;
    if !profile.is_empty()
        && profile.len() <= 64
        && profile.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        command.arg("--profile").arg(profile);
    }
    command
        .env("BMZ_DATA_DIR", &context.data_dir)
        .env("BMZ_CACHE_DIR", &context.cache_dir)
        .env("BMZ_LOGS_DIR", &context.logs_dir)
        .env("BMZ_RESOURCE_DIR", &context.resource_dir);
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &Path, body: &str) -> Command {
        let path = dir.join("bmz-player");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Command::new(path)
    }

    #[test]
    fn the_new_version_must_start_and_report_its_version() {
        let temp = tempfile::tempdir().unwrap();
        let timeout = Duration::from_secs(10);
        let ok = script(temp.path(), r#"echo "bmz-player 1.2.0 (abcdef0)""#);
        check_version(ok, "1.2.0", timeout).unwrap();

        let old = script(temp.path(), r#"echo "bmz-player 1.1.0 (abcdef0)""#);
        assert!(check_version(old, "1.2.0", timeout).is_err());

        let broken = script(temp.path(), "echo 'libavcodec.so.62: cannot open' >&2; exit 127");
        let error = check_version(broken, "1.2.0", timeout).unwrap_err();
        assert!(format!("{error:#}").contains("libavcodec.so.62"), "{error:#}");

        let hung = script(temp.path(), "exec sleep 30");
        let started = Instant::now();
        assert!(check_version(hung, "1.2.0", Duration::from_millis(300)).is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn restart_keeps_storage_and_profile() {
        let restart = Restart {
            root: PathBuf::from("/opt/bmz-player-v1.2.0-linux-x64"),
            context: RestartContext {
                data_dir: "/opt/bmz-player-v1.2.0-linux-x64/data".into(),
                cache_dir: "/home/u/.cache/bmz-player".into(),
                logs_dir: "/home/u/.local/state/bmz-player/logs".into(),
                resource_dir: "/opt/bmz-player-v1.2.0-linux-x64/resources".into(),
                profile: "main-2".into(),
            },
        };
        let command = restart_command(&restart);
        assert_eq!(command.get_program(), "/opt/bmz-player-v1.2.0-linux-x64/bmz-player");
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["--profile", "main-2"]);
        let env: std::collections::HashMap<_, _> = command.get_envs().collect();
        assert_eq!(
            env.get(std::ffi::OsStr::new("BMZ_DATA_DIR")).copied().flatten(),
            Some(std::ffi::OsStr::new("/opt/bmz-player-v1.2.0-linux-x64/data"))
        );
        assert_eq!(
            env.get(std::ffi::OsStr::new("BMZ_LOGS_DIR")).copied().flatten(),
            Some(std::ffi::OsStr::new("/home/u/.local/state/bmz-player/logs"))
        );

        // A profile name that is not a profile directory name is left out.
        let mut odd = restart;
        odd.context.profile = "../other".into();
        assert_eq!(restart_command(&odd).get_args().count(), 0);
    }
}
