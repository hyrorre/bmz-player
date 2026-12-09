//! The hand-off from the player to the helper, and the helper commands.
//!
//! The player copies the installed helper into `updater/` and starts it with `--apply`. The
//! helper checks the prepared update and answers `READY`; the player then confirms with
//! `APPLY` and exits, as on Windows. The helper waits for every BMZ process of the package to
//! exit, applies the update, and starts the launcher of whatever version is in place.
//! `--recover` is what the launcher runs when it finds an interrupted update.
use super::{
    BuildManifest, Entry, FileEntry, HELPER, HELPER_LIBRARIES, LAUNCHER, RECOVERED_ENV,
    RESTARTED_ENV, Recovered, apply,
    locks::{self, Locks, Notice, NoticeKind},
};
use crate::{
    manifest::reject_link,
    process::{Handoff, Request, RestartContext, handshake, read_request, report_to_player},
    transaction::{atomic_json, durable_rename},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufRead, Read, Write},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The helper copy that applies the update and that the launcher runs to recover.
const INSTALLED_HELPER: &str = "updater/bmz-updater";
/// [`HELPER_LIBRARIES`] next to the copy, found through its `$ORIGIN/lib` run path.
const INSTALLED_LIBRARIES: &str = "updater/lib";
const REQUEST: &str = "request.json";
const LOG: &str = "update.log";
/// How long the new version may take to print its version.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the helper waits for other BMZ processes of the package to exit.
const INSTANCE_TIMEOUT: Duration = Duration::from_secs(60);
/// Test builds stop the helper with SIGKILL before this step of the update.
#[cfg(debug_assertions)]
const KILL_ENV: &str = "BMZ_UPDATE_TEST_KILL_AT";

/// Starts the helper of the installed package for the update prepared in `request.work`.
/// `command` builds the command for the helper path, with the environment the restarted
/// player should get. The returned hand-off applies the update once committed.
pub fn start(request: &Request, command: impl FnOnce(&Path) -> Command) -> Result<Handoff> {
    let root = request.root.canonicalize()?;
    let work = request.work.canonicalize()?;
    apply::check_prepared(&root, &work, false)?;
    let helper = install_helper(&root, &BuildManifest::read(&root)?)?;
    let request_path = work.join(REQUEST);
    atomic_json(&request_path, request)?;
    let mut command = command(&helper);
    command
        .arg("--apply")
        .arg(&request_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe. A new session keeps the helper running when the
    // terminal that started BMZ Player is closed during the update.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    handshake(spawn_copied(&mut command).context("failed to start update helper")?)
}

/// Starts a program that this process has just written. A process that another thread
/// starts at the same moment keeps the file open for writing until it runs its own program,
/// and until then the kernel refuses to run the file (`ETXTBSY`): try again shortly.
fn spawn_copied(command: &mut Command) -> std::io::Result<std::process::Child> {
    let mut attempts = 0;
    loop {
        match command.spawn() {
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy && attempts < 40 =>
            {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

/// Copies the helper and the libraries it loads from the installed package into `updater/`,
/// checked against the installed build manifest.
fn install_helper(root: &Path, manifest: &BuildManifest) -> Result<PathBuf> {
    let Some(Entry::File(entry)) = manifest.files.runtime.get(HELPER) else {
        bail!("this package has no update helper; update it from the release page");
    };
    ensure!(entry.executable, "the update helper is not executable");
    let helper = root.join(INSTALLED_HELPER);
    copy_verified(&root.join(HELPER), entry, &helper)?;
    let libraries = root.join(INSTALLED_LIBRARIES);
    for name in HELPER_LIBRARIES {
        let Some((path, entry)) = package_file(manifest, &format!("lib/{name}")) else {
            continue;
        };
        reject_link(&libraries)?;
        fs::create_dir_all(&libraries)?;
        copy_verified(&root.join(path), entry, &libraries.join(name))?;
    }
    Ok(helper)
}

/// The file that `path` names in the manifest, following package symlinks.
fn package_file<'a>(manifest: &'a BuildManifest, path: &str) -> Option<(String, &'a FileEntry)> {
    let mut path = path.to_owned();
    for _ in 0..8 {
        match manifest.files.runtime.get(&path)? {
            Entry::File(file) => return Some((path, file)),
            Entry::Symlink(link) => {
                let mut parts: Vec<&str> = path.split('/').collect();
                parts.pop();
                for part in link.symlink.split('/') {
                    match part {
                        "" | "." => {}
                        ".." => {
                            parts.pop()?;
                        }
                        _ => parts.push(part),
                    }
                }
                path = parts.join("/");
            }
        }
    }
    None
}

/// Copies `source` to `dest` through a temporary file, and keeps it only when it matches
/// `entry`. Replacing `dest` with a rename leaves a helper that still runs intact.
fn copy_verified(source: &Path, entry: &FileEntry, dest: &Path) -> Result<()> {
    reject_link(dest)?;
    let name = dest.file_name().context("missing file name")?.to_string_lossy();
    let temporary = dest.with_file_name(format!(".{name}.new"));
    let _ = fs::remove_file(&temporary);
    let mut input = File::open(source).with_context(|| format!("open {}", source.display()))?;
    let mode = if entry.executable { 0o755 } else { 0o644 };
    let mut output =
        fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&temporary)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    let mut size = 0u64;
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        output.write_all(&buffer[..read])?;
        size += read as u64;
    }
    output.sync_all()?;
    drop(output);
    if size != entry.size || format!("{:x}", hasher.finalize()) != entry.sha256 {
        let _ = fs::remove_file(&temporary);
        bail!("{} differs from the installed build manifest; update manually", source.display());
    }
    fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
    durable_rename(&temporary, dest)
}

/// `bmz-updater --apply REQUEST.json` for a Linux tar.gz package.
///
/// Until the player confirms with `APPLY`, errors go to the player, which shows them and keeps
/// running. After that the player is closing: the helper applies the update and replaces
/// itself with the launcher of the version in place, which shows what the helper left in
/// `updater/notice.json`. Returns the exit code when it cannot start the launcher.
pub fn apply_command(path: &Path) -> i32 {
    // The player's working directory, by its path: the directory itself may move into the
    // backup and be removed with it.
    let working_dir = std::env::current_dir().ok();
    let checked = read_request(path).and_then(|request| {
        let root = request.root.canonicalize()?;
        let work = request.work.canonicalize()?;
        let locks = Locks::open(&root)?.context("cannot lock the package directory")?;
        locks.update.try_lock().map_err(|_| {
            anyhow!("another BMZ Player from this folder is starting or being updated; try again")
        })?;
        ensure!(
            !apply::pending_update(&root)?,
            "an interrupted update must be finished first; start BMZ Player again"
        );
        let (prepared, _, _) = apply::check_prepared(&root, &work, false)?;
        Ok((Request { root, work, ..request }, locks, prepared))
    });
    let (request, locks, prepared) = match checked {
        Ok(checked) => checked,
        Err(error) => return report_to_player(&error),
    };
    println!("READY");
    if std::io::stdout().flush().is_err() {
        return 1;
    }
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err() || answer.trim() != "APPLY" {
        // Canceled before the player closed; nothing changed.
        return 1;
    }
    // From here on the player is gone: nothing reads stdout or stderr any more.
    let root = &request.root;
    let log = |text: &str| write_log(&request.work, text);
    let result = wait_for_instances(&locks.instance)
        .and_then(|()| apply::apply(root, &request.work, check_new_version, test_checkpoint));
    let notice = |kind, message: String| Notice {
        kind,
        from: prepared.from.clone(),
        to: prepared.to.clone(),
        message,
    };
    match result {
        Ok(applied) => {
            log(&format!(
                "Updated {} to {}. Kept changed files: {:?}\n",
                applied.from, applied.to, applied.kept
            ));
            if let Some(warning) = applied.warning {
                log(&format!("Cleanup after the update failed: {warning}\n"));
                let _ = locks::write_notice(root, &notice(NoticeKind::Cleanup, warning));
            }
        }
        Err(error) => {
            log(&format!("{error:#}\n"));
            if apply::pending_update(root).unwrap_or(true) {
                // The launcher finishes the recovery when BMZ Player is started again.
                return 1;
            }
            let _ = locks::write_notice(root, &notice(NoticeKind::Failed, format!("{error:#}")));
        }
    }
    drop(locks);
    let error = restart_command(root, &request.restart)
        .current_dir(restart_dir(root, working_dir.as_deref()))
        .exec();
    log(&format!("BMZ Player did not restart: {error}\n"));
    1
}

/// `bmz-updater --recover PACKAGE_DIR`: finishes or undoes an interrupted update. The
/// launcher runs it before it starts anything in `bin/`.
pub fn recover_command(root: &Path) -> i32 {
    let mut stderr = std::io::stderr();
    match locks::recover_exclusive(root) {
        Ok(None) => 0,
        Ok(Some(Recovered::RolledBack)) => {
            let _ = writeln!(stderr, "An interrupted update was undone.");
            0
        }
        Ok(Some(Recovered::Completed { warning })) => {
            let _ = writeln!(stderr, "An interrupted update was finished.");
            if let Some(warning) = warning {
                let _ = writeln!(stderr, "Warning: some old files could not be removed: {warning}");
            }
            0
        }
        Err(error) => {
            let _ = writeln!(stderr, "{error:#}");
            1
        }
    }
}

fn write_log(work: &Path, text: &str) {
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(work.join(LOG))
        .and_then(|mut log| log.write_all(text.as_bytes()));
}

/// Waits until every BMZ process of the package, the player that started the update
/// included, has exited. Nothing has changed when this fails.
fn wait_for_instances(instance: &File) -> Result<()> {
    let started = Instant::now();
    while instance.try_lock().is_err() {
        ensure!(
            started.elapsed() < INSTANCE_TIMEOUT,
            "another BMZ Player from this folder is still running; close it and update again"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn test_checkpoint(step: usize) -> Result<()> {
    #[cfg(debug_assertions)]
    if std::env::var(KILL_ENV).ok().and_then(|value| value.parse().ok()) == Some(step) {
        // SAFETY: sends a signal to this process.
        unsafe {
            libc::kill(libc::getpid(), libc::SIGKILL);
        }
    }
    let _ = step;
    Ok(())
}

/// Runs `<root>/bmz-player --version`, which loads every library the new version links.
/// The launcher skips its recovery step: the update in progress is this one.
fn check_new_version(root: &Path, version: &str) -> Result<()> {
    let mut command = Command::new(root.join(LAUNCHER));
    command.current_dir(root).env(RECOVERED_ENV, "1").env_remove(RESTARTED_ENV);
    check_version(command, version, CHECK_TIMEOUT)
}

/// Runs `command --version` and requires the output of `version` within `timeout`.
pub fn check_version(mut command: Command, version: &str, timeout: Duration) -> Result<()> {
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

/// Where the restarted player starts: where the player was, now in the updated package when
/// that was inside it, or the package directory when that place is gone. The storage paths
/// that the player passes on are absolute and do not depend on it.
pub fn restart_dir(root: &Path, working_dir: Option<&Path>) -> PathBuf {
    match working_dir {
        Some(dir) if dir.is_absolute() && dir.is_dir() => dir.to_path_buf(),
        _ => root.to_path_buf(),
    }
}

/// The launcher of the package with the storage and profile of the player that started the
/// update. Its output goes nowhere: the terminal that started BMZ Player may be gone.
pub fn restart_command(root: &Path, context: &RestartContext) -> Command {
    let mut command = Command::new(root.join(LAUNCHER));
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
        .env("BMZ_RESOURCE_DIR", &context.resource_dir)
        .env_remove(RECOVERED_ENV)
        .env_remove(RESTARTED_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}
