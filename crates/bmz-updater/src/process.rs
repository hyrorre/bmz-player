use crate::{
    manifest::{PackageManifest, checked_path},
    progress::{ApplyProgress, ApplyStage, ApplyTexts, MessageKind, ProgressWindow},
    transaction,
};

static COMMITTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn committed() -> bool {
    COMMITTED.load(std::sync::atomic::Ordering::Relaxed)
}
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(windows)]
mod legacy_cleanup;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartContext {
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub resource_dir: PathBuf,
    pub profile: String,
}

/// Written by the player and read by the helper of the same installed version.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub root: PathBuf,
    pub work: PathBuf,
    pub restart: RestartContext,
    /// Texts in the player's language for the progress window and the messages after it.
    #[serde(default)]
    pub texts: ApplyTexts,
}

/// How long the progress window waits for the restarted player before it closes anyway.
const RESTART_READY_TIMEOUT: Duration = Duration::from_secs(30);

// Windows can take an exclusive byte-range lock on a read-only handle, so locks are opened
// read-only. That keeps a lock file with the read-only attribute usable.
fn lock_file(root: &Path, name: &str) -> Result<File> {
    let path = checked_path(root, name)?;
    match File::open(&path) {
        Ok(file) => return Ok(file),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    fs::create_dir_all(path.parent().context("missing lock directory")?)?;
    create_lock(&path)
}

/// Creates a missing lock file, or opens the one that another process created first.
fn create_lock(path: &Path) -> Result<File> {
    let create = || match File::options().read(true).write(true).create_new(true).open(path) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => File::open(path),
        result => result,
    };
    let result = create();
    #[cfg(windows)]
    if let Err(error) = &result
        && missing_permission(path, error)
    {
        // A name waiting for deletion can disappear before the native query. Try once more,
        // then report missing permission without the I/O error that callers retry.
        return match create() {
            Err(error) if missing_permission(path, &error) => {
                bail!("could not create {}: {error}", path.display())
            }
            result => Ok(result?),
        };
    }
    Ok(result?)
}

/// Win32 also reports a name waiting for deletion as access denied. Only that state is transient.
#[cfg(windows)]
fn missing_permission(path: &Path, error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32)
        && !crate::windows_path::delete_pending(path)
}

/// A directory or reparse point cannot serve as a lock, so no BMZ process coordinates on it.
fn regular_file(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_file()
    }
}

/// All packaged BMZ processes hold this until shutdown (including Viewer/CLI).
pub struct InstanceGuard {
    _locks: Vec<File>,
    pub cleanup_error: Option<anyhow::Error>,
}

pub fn instance_guard(root: &Path) -> Result<InstanceGuard> {
    let package = PackageManifest::read(root)?;
    let legacy = package.manifest_path() == crate::LEGACY_MANIFEST;
    let mut guards = Vec::new();
    let instance = checked_path(root, crate::INSTANCE_LOCK)?;
    let exists = instance.try_exists()?;
    if !legacy || exists {
        // Packages ship an empty instance lock, permitting read-only launches with data overrides.
        let file = lock_file(root, crate::INSTANCE_LOCK)?;
        file.try_lock_shared().context("BMZ is being updated")?;
        guards.push(file);
    }

    #[cfg(windows)]
    let cleanup_error = if !legacy
        && package.kind == crate::manifest::PackageKind::Portable
        && package.version == env!("CARGO_PKG_VERSION")
    {
        // The shared modern lock protects against apply/recovery without blocking other launches.
        let legacy_err = legacy_cleanup::cleanup(root).err();
        let prune_err = crate::cleanup::prune_completed_artifacts(root).err();
        legacy_err.or(prune_err)
    } else {
        None
    };
    #[cfg(not(windows))]
    let cleanup_error = None;

    let old_instance = open_legacy_lock(root, crate::LEGACY_INSTANCE_LOCK, legacy)?;
    if let Some(file) = old_instance {
        file.try_lock_shared().context("BMZ is being updated")?;
        guards.push(file);
    }
    ensure!(
        transaction::pending_update(root)?.is_none(),
        "interrupted update: run bmz-updater --recover INSTALL_DIR before starting BMZ"
    );
    Ok(InstanceGuard { _locks: guards, cleanup_error })
}

#[cfg(windows)]
pub(crate) fn cleanup_legacy_layout(root: &Path) -> Result<()> {
    legacy_cleanup::cleanup(root)
}

/// Safe startup cleanup for packaged installer builds without holding a persistent instance lock.
#[cfg(windows)]
pub fn cleanup_installer_startup(root: &Path) -> Result<()> {
    let Some(package) = PackageManifest::read_optional(root)? else {
        return Ok(());
    };
    if package.kind != crate::manifest::PackageKind::Installer
        || package.manifest_path() == crate::LEGACY_MANIFEST
        || package.version != env!("CARGO_PKG_VERSION")
    {
        return Ok(());
    }
    if transaction::pending_update(root)?.is_some() {
        return Ok(());
    }
    let legacy_err = legacy_cleanup::cleanup(root).err();
    let prune_err = crate::cleanup::prune_completed_artifacts(root).err();
    if let Some(err) = legacy_err.or(prune_err) {
        return Err(err);
    }
    Ok(())
}

fn open_legacy_lock(root: &Path, name: &str, create: bool) -> Result<Option<File>> {
    let open = || -> Result<Option<File>> {
        crate::manifest::reject_link(root)?;
        let path = root.join(name);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !regular_file(&metadata) => {
                ensure!(!create, "required legacy lock is not a regular file");
                return Ok(None);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        match File::open(&path) {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if create {
                    create_lock(&path).map(Some)
                } else {
                    Ok(None)
                }
            }
            Err(error) => Err(error.into()),
        }
    };
    #[cfg(windows)]
    let result = legacy_cleanup::retry_legacy_open(&root.join(name), open);
    #[cfg(not(windows))]
    let result = open();
    result.with_context(|| format!("could not open {name}"))
}

fn update_guards(root: &Path) -> Result<(Vec<File>, Vec<File>)> {
    let update = lock_file(root, crate::UPDATE_LOCK)?;
    update.try_lock().context("another updater is running")?;
    let legacy = checked_path(root, crate::LEGACY_MANIFEST)?.try_exists()?
        || transaction::pending_update_in(root, crate::LEGACY_WORK_DIR)?.is_some();
    // Existing legacy locks are always joined. Every grouped helper also holds the modern update
    // lock, so legacy locks are created only while a protocol 1 helper may use the installation.
    let old_instance = open_legacy_lock(root, crate::LEGACY_INSTANCE_LOCK, legacy)?;
    let mut updates = vec![update];
    if let Some(lock) = open_legacy_lock(root, crate::LEGACY_UPDATE_LOCK, legacy)? {
        lock.try_lock().context("another updater is running")?;
        updates.push(lock);
    }
    let mut instances = vec![lock_file(root, crate::INSTANCE_LOCK)?];
    instances.extend(old_instance);
    Ok((updates, instances))
}

pub struct Handoff {
    child: Option<Child>,
    /// The helper's stdout after `READY`.
    output: Option<std::process::ChildStdout>,
}

impl Handoff {
    /// What the helper writes after `APPLY`: the Linux helper reports its progress there
    /// (`linux_tar::Report`). Nothing else reads it.
    pub fn take_output(&mut self) -> Option<std::process::ChildStdout> {
        self.output.take()
    }

    /// Only commit when the UI has rechecked that it is still safe to shut down.
    pub fn commit(mut self) -> Result<()> {
        let child = self.child.as_mut().context("missing updater process")?;
        child.stdin.take().context("missing updater pipe")?.write_all(b"APPLY\n")?;
        self.child.take();
        // Detach. The updater waits for the shared instance locks to be released.
        Ok(())
    }
}

impl Drop for Handoff {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn start(request: &Request) -> Result<Handoff> {
    transaction::preflight(&request.root, &request.work)?;
    let exe = checked_path(&request.work, "helper.exe")?;
    let package = PackageManifest::read(&request.root)?;
    fs::copy(checked_path(&request.root, package.helper_path())?, &exe)?;
    let request_path = request.work.join("request.json");
    transaction::atomic_json(&request_path, request)?;
    let mut command = Command::new(exe);
    command
        .arg("--apply")
        .arg(request_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    handshake(command.spawn().context("failed to start update helper")?)
}

/// Waits for the helper to report `READY` after its checks, or the error that stopped it.
pub(crate) fn handshake(mut child: Child) -> Result<Handoff> {
    let stdout = child.stdout.take().context("missing updater stdout")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let mut reader = BufReader::new(stdout);
        let result = reader.read_line(&mut line).map(|_| line);
        // The helper writes nothing more until `APPLY`, so nothing is left in the buffer.
        let output = reader.buffer().is_empty().then(|| reader.into_inner());
        let _ = tx.send(result.map(|line| (line, output)));
    });
    match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(Ok((line, output))) if line.trim() == "READY" => {
            Ok(Handoff { child: Some(child), output })
        }
        Ok(Ok((line, _))) if line.starts_with("ERROR ") => {
            let _ = child.wait();
            bail!("{}", line.trim_start_matches("ERROR ").trim());
        }
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            bail!("updater did not become ready; BMZ has not been closed")
        }
    }
}

/// Runs `--apply REQUEST.json` and returns the exit code.
///
/// Until the player confirms with `APPLY`, errors go to the player, which shows them in its update
/// dialog and keeps running. After that the player is closing, so the helper reports the progress
/// and the outcome in its own windows.
pub fn apply_command(path: &Path) -> i32 {
    let request = match read_request(path) {
        Ok(request) => request,
        Err(error) => return report_to_player(&error),
    };
    let texts = &request.texts;
    match run_request(&request) {
        Ok(None) => 0,
        Ok(Some(warning)) => {
            let message = texts.restart_failure_message(&warning);
            crate::progress::show_message(&texts.title, &message, MessageKind::Warning);
            0
        }
        Err(error) if !committed() => report_to_player(&error),
        Err(error) => {
            let root = request.root.canonicalize().unwrap_or_else(|_| request.root.clone());
            // A failed check counts as unfinished: the recovery command is safe to run either way.
            let recover = transaction::pending_update(&root)
                .map_or(true, |pending| pending.is_some())
                .then(|| recovery_command(&root));
            let message = texts.failure_message(recover.as_deref(), &error);
            crate::progress::show_message(&texts.title, &message, MessageKind::Error);
            if recover.is_none() {
                let work = request.work.canonicalize().unwrap_or_else(|_| request.work.clone());
                restart_after_failure(&root, &work, &request.restart);
            }
            1
        }
    }
}

/// Starts the previous version again once the failure message is closed. Started earlier, its
/// window takes the focus and the message opens behind it. Nothing starts when BMZ was opened
/// again meanwhile or recovery is required.
fn restart_after_failure(root: &Path, work: &Path, context: &RestartContext) {
    let restarted = transaction::pending_update(root).and_then(|pending| {
        ensure!(pending.is_none(), "update recovery is required before restarting BMZ");
        let (_updates, instances) = update_guards(root)?;
        for instance in &instances {
            instance.try_lock().context("BMZ is already running")?;
        }
        // The player takes the instance lock itself, so it is released before the start.
        drop(instances);
        restart(root, context)
    });
    if let Err(error) = restarted {
        write_update_log(work, &restart_failure_log(&error), true);
    }
}

pub(crate) fn report_to_player(error: &anyhow::Error) -> i32 {
    eprintln!("{error:#}");
    println!("ERROR {}", format!("{error:#}").replace(['\n', '\r'], " "));
    1
}

/// The running helper is a copy inside the update's work directory, so it still exists when the
/// installed updater was being replaced. The command is for PowerShell, the default Windows shell:
/// a quoted program path runs there only after `&`.
fn recovery_command(root: &Path) -> String {
    let helper = std::env::current_exe().unwrap_or_else(|_| root.join(crate::HELPER));
    format!(
        "& {} --recover {}",
        powershell_literal(&crate::progress::display_path(&helper)),
        powershell_literal(&crate::progress::display_path(root))
    )
}

/// A single-quoted PowerShell string, which expands nothing. PowerShell also ends such a string at
/// the typographic single quotes, so each of them is doubled like `'`.
fn powershell_literal(text: &str) -> String {
    let mut literal = String::with_capacity(text.len() + 2);
    literal.push('\'');
    for character in text.chars() {
        if matches!(character, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            literal.push(character);
        }
        literal.push(character);
    }
    literal.push('\'');
    literal
}

pub fn read_request(path: &Path) -> Result<Request> {
    ensure!(path.metadata()?.len() <= 64 * 1024, "invalid updater request");
    Ok(serde_json::from_reader(File::open(path)?)?)
}

/// An applied update can return a warning if BMZ could not be restarted or exited while starting.
pub fn run_request(request: &Request) -> Result<Option<anyhow::Error>> {
    let root = request.root.canonicalize()?;
    let work = request.work.canonicalize()?;
    let (_update_locks, instances) = update_guards(&root)?;
    transaction::preflight(&root, &work)?;
    println!("READY");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    ensure!(answer.trim() == "APPLY", "update was canceled before shutdown");
    COMMITTED.store(true, std::sync::atomic::Ordering::Relaxed);
    // Closed on return, before any message box, so it never stays behind a message.
    let window = ProgressWindow::open(&request.texts);
    window.update(ApplyProgress::at(ApplyStage::Waiting, false));
    let result = wait_for_instances(&instances).and_then(|()| {
        transaction::apply_reporting(&root, &work, |progress| window.update(progress))
    });
    drop(instances);
    if result.is_ok() {
        window.update(ApplyProgress::at(ApplyStage::Starting, true));
    }
    match finish_request(&root, &work, &request.restart, result)? {
        Ok(child) => Ok(wait_for_restart(&work, child, RESTART_READY_TIMEOUT)),
        Err(warning) => Ok(Some(warning)),
    }
}

/// Waits for the restarted player and logs it when the player exited with a failure while
/// starting. The update stays, since only the start failed; the message is the one for a restart
/// that failed.
fn wait_for_restart(work: &Path, child: Child, timeout: Duration) -> Option<anyhow::Error> {
    let error = wait_until_ready(child, timeout).err()?;
    write_update_log(work, &restart_failure_log(&error), true);
    Some(error)
}

/// The `update.log` line when BMZ was not started, or exited while starting.
fn restart_failure_log(error: &anyhow::Error) -> String {
    format!("BMZ did not restart: {error:#}\n")
}

/// Waits until every other BMZ process has closed. Nothing has changed when this fails.
fn wait_for_instances(instances: &[File]) -> Result<()> {
    let started = Instant::now();
    for instance in instances {
        while instance.try_lock().is_err() {
            ensure!(
                started.elapsed() < Duration::from_secs(60),
                "another BMZ process is still running; close it and retry"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

/// Writes the outcome to `update.log`. After a successful update it returns the restarted player,
/// or why it could not be started. After a failure the previous version is started only once the
/// message is closed (see [`restart_after_failure`]).
fn finish_request(
    root: &Path,
    work: &Path,
    context: &RestartContext,
    result: Result<()>,
) -> Result<Result<Child>> {
    if let Err(error) = result {
        write_update_log(work, &format!("{error:#}\n"), false);
        return Err(error);
    }
    // Only launch if the installation is coherent.
    let restarted = transaction::pending_update(root).and_then(|pending| {
        ensure!(pending.is_none(), "update recovery is required before restarting BMZ");
        restart(root, context)
    });
    let mut log = "Update completed.\n".to_owned();
    if let Err(error) = &restarted {
        log.push_str(&restart_failure_log(error));
    }
    write_update_log(work, &log, false);
    Ok(restarted)
}

fn write_update_log(work: &Path, text: &str, append: bool) {
    let written = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .append(append)
        .truncate(!append)
        .open(work.join("update.log"))
        .and_then(|mut log| log.write_all(text.as_bytes()));
    if let Err(error) = written {
        eprintln!("could not write update log: {error}");
    }
}

/// Keeps the progress window until the restarted player can take input, so no moment passes
/// without any BMZ window. Gives up when the player exits or after `timeout`.
///
/// Returns an error only when the player has exited with a failure by then. A timeout, or a
/// player the wait cannot watch, still counts as started: the update itself is complete.
fn wait_until_ready(mut child: Child, timeout: Duration) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::WAIT_TIMEOUT, System::Threading::WaitForInputIdle};
        let deadline = Instant::now() + timeout;
        loop {
            // SAFETY: the handle belongs to `child`, which outlives the call.
            let status = unsafe { WaitForInputIdle(child.as_raw_handle(), 200) };
            // 0 means ready. A console build has no input queue and fails at once.
            if status != WAIT_TIMEOUT
                || Instant::now() >= deadline
                || !matches!(child.try_wait(), Ok(None))
            {
                break;
            }
        }
    }
    #[cfg(not(windows))]
    let _ = timeout;
    match child.try_wait() {
        Ok(Some(status)) if !status.success() => bail!("BMZ exited while starting ({status})"),
        _ => Ok(()),
    }
}

fn process_cwd_fits(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        // Leave room for the trailing separator and NUL. Count verbatim prefixes conservatively.
        path.as_os_str().encode_wide().count() <= 258
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}

struct StartupProbeDir(PathBuf);

impl Drop for StartupProbeDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

fn startup_probe_dir(work: &Path, temp: &Path) -> Result<StartupProbeDir> {
    crate::manifest::reject_link(work)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let name = format!("bmz-sxs-{}-{stamp}", std::process::id());
    let path = std::path::absolute(work)?.join(&name);
    let path = if process_cwd_fits(&path) { path } else { std::path::absolute(temp)?.join(name) };
    ensure!(
        process_cwd_fits(&path),
        "SxS loader check needs a shorter temporary directory: {}",
        path.display()
    );
    fs::create_dir(&path).with_context(|| {
        format!("could not create a directory for the SxS loader check: {}", path.display())
    })?;
    Ok(StartupProbeDir(path))
}

pub(crate) fn verify_player_startup(root: &Path, work: &Path, version: &str) -> Result<()> {
    let cwd = startup_probe_dir(work, &std::env::temp_dir())?;
    let output = checked_path(work, "startup-version.txt")?;
    let stdout = File::options().write(true).create_new(true).open(&output)?;
    let mut command = Command::new(checked_path(root, "bmz-player.exe")?);
    command
        .current_dir(&cwd.0)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let system = std::env::var_os("SystemRoot").context("SystemRoot is missing")?;
        let system = Path::new(&system);
        command.env("PATH", std::env::join_paths([system.join("System32"), system.to_path_buf()])?);
        command.creation_flags(0x08000000);
    }
    // --version exits before the player's startup guard and any data migration.
    let mut child =
        command.spawn().context("SxS loader check could not start the updated player")?;
    // The first start of a new executable can wait for antivirus scans of every bundled DLL,
    // which takes several seconds on Windows 8.1 VMs and slow disks.
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait().context("could not stop the timed-out SxS loader check")?;
            bail!("SxS loader check timed out");
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    ensure!(status.success(), "SxS loader check failed: {status}");
    let mut version_text = String::new();
    File::open(output)?.take(4096).read_to_string(&mut version_text)?;
    ensure!(
        version_text.starts_with(&format!("bmz-player {version} (")),
        "unexpected player version in the SxS loader check"
    );
    Ok(())
}

fn restart(root: &Path, context: &RestartContext) -> Result<Child> {
    ensure!(
        !context.profile.is_empty()
            && context.profile.len() <= 64
            && context.profile.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        "invalid restart profile"
    );
    let mut command = Command::new(root.join("bmz-player.exe"));
    if process_cwd_fits(root) {
        command.current_dir(root);
    }
    command
        .arg("--profile")
        .arg(&context.profile)
        .env("BMZ_DATA_DIR", &context.data_dir)
        .env("BMZ_CACHE_DIR", &context.cache_dir)
        .env("BMZ_LOGS_DIR", &context.logs_dir)
        .env("BMZ_RESOURCE_DIR", &context.resource_dir)
        .spawn()
        .context("updated BMZ could not be restarted")
}

pub fn recover(root: &Path) -> Result<()> {
    let root = root.canonicalize()?;
    let (_updates, instances) = update_guards(&root)?;
    for instance in &instances {
        instance.try_lock().context("close all BMZ processes before recovery")?;
    }
    transaction::recover(&root)
}

pub fn available_space(root: &Path) -> Result<u64> {
    #[cfg(windows)]
    {
        let root = crate::windows_path::verbatim_path(root)?;
        let mut available = 0;
        if unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                root.as_ptr(),
                &mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(available)
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        Ok(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_long_work_path_can_start_the_loader_probe() {
        use std::os::windows::ffi::OsStrExt;

        let temp = tempfile::tempdir().unwrap();
        let work = temp.path().join("a".repeat(110)).join("b".repeat(110));
        fs::create_dir_all(&work).unwrap();
        let work = work.canonicalize().unwrap();
        assert!(work.as_os_str().encode_wide().count() > 260);

        let cwd = startup_probe_dir(&work, temp.path()).unwrap();
        let path = cwd.0.clone();
        assert_eq!(path.parent(), Some(temp.path()));
        let status = Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .current_dir(&path)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        drop(cwd);
        assert!(!path.exists());
    }

    #[cfg(windows)]
    #[test]
    fn the_loader_probe_rejects_a_long_temporary_path() {
        let fixture = tempfile::tempdir().unwrap();
        let work = fixture.path().join("a".repeat(110)).join("b".repeat(110));
        let temp = fixture.path().join("c".repeat(110)).join("d".repeat(110));
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&temp).unwrap();

        let error = startup_probe_dir(&work, &temp).err().expect("the probe path is too long");
        assert!(error.to_string().contains("SxS loader check needs a shorter temporary directory"));
        assert!(fs::read_dir(work).unwrap().next().is_none());
        assert!(fs::read_dir(temp).unwrap().next().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn the_player_can_be_spawned_from_a_deep_installation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("a".repeat(110)).join("b".repeat(110));
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        assert!(!process_cwd_fits(&root));
        fs::copy(std::env::current_exe().unwrap(), root.join("bmz-player.exe")).unwrap();
        let context = RestartContext {
            data_dir: temp.path().join("data"),
            cache_dir: temp.path().join("cache"),
            logs_dir: temp.path().join("logs"),
            resource_dir: root.join("resources"),
            profile: "default".to_owned(),
        };

        // The copied test executable exits after rejecting --profile. Only spawn is under test.
        restart(&root, &context).unwrap().wait().unwrap();
    }

    #[test]
    fn a_restart_failure_after_apply_preserves_the_update_and_reports_a_warning() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        crate::manifest::write_test_package(
            root,
            "0.4.0",
            &[("bmz-player.exe", b"old app"), (crate::HELPER, b"old helper")],
        );
        let work = transaction::new_work_dir(root).unwrap();
        crate::manifest::write_test_package(
            &work.join("stage"),
            "0.5.0",
            &[("bmz-player.exe", b"new app"), (crate::HELPER, b"new helper")],
        );
        let context = RestartContext {
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            logs_dir: root.join("logs"),
            resource_dir: root.join("resources"),
            profile: String::new(),
        };

        let result = transaction::apply(root, &work);
        let warning = finish_request(root, &work, &context, result).unwrap().unwrap_err();
        assert_eq!(warning.to_string(), "invalid restart profile");
        assert_eq!(PackageManifest::read(root).unwrap().version, "0.5.0");
        assert!(transaction::pending_update(root).unwrap().is_none());
        assert_eq!(
            fs::read_to_string(work.join("update.log")).unwrap(),
            "Update completed.\nBMZ did not restart: invalid restart profile\n"
        );
    }

    #[test]
    fn a_failed_update_starts_the_previous_version_only_after_the_message() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        crate::manifest::write_test_package(
            root,
            "0.4.0",
            &[("bmz-player.exe", b"old app"), (crate::HELPER, b"old helper")],
        );
        let work = transaction::new_work_dir(root).unwrap();
        let context = RestartContext {
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            logs_dir: root.join("logs"),
            resource_dir: root.join("resources"),
            profile: String::new(),
        };

        // A start attempt here would log why the invalid profile kept BMZ closed.
        let error = finish_request(root, &work, &context, Err(anyhow::anyhow!("broken")));
        assert_eq!(error.unwrap_err().to_string(), "broken");
        assert_eq!(fs::read_to_string(work.join("update.log")).unwrap(), "broken\n");

        let running = instance_guard(root).unwrap();
        restart_after_failure(root, &work, &context);
        drop(running);
        restart_after_failure(root, &work, &context);
        let log = fs::read_to_string(work.join("update.log")).unwrap();
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 3, "{log}");
        assert_eq!(lines[0], "broken");
        assert!(lines[1].starts_with("BMZ did not restart: BMZ is already running"), "{log}");
        assert_eq!(lines[2], "BMZ did not restart: invalid restart profile");
    }

    #[test]
    fn a_request_from_a_player_without_texts_still_applies_in_english() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("request.json");
        fs::write(
            &path,
            r#"{"root": "C:/BMZ", "work": "C:/BMZ/updater/job-1", "restart": {
                "data_dir": "d", "cache_dir": "c", "logs_dir": "l",
                "resource_dir": "r", "profile": "default"}}"#,
        )
        .unwrap();
        let request = read_request(&path).unwrap();
        assert_eq!(request.texts, ApplyTexts::default());
    }

    // Elsewhere the wait does nothing. A spawned child there also shares the other tests' lock
    // files until it runs its program, which makes their lock checks fail at random.
    #[cfg(windows)]
    #[test]
    fn the_restart_wait_ends_when_the_player_has_no_input_queue() {
        // A console program never becomes input-idle, so the wait must not run to its timeout.
        let child = Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let started = Instant::now();
        // An input wait the system cannot do is no failure of the player.
        assert!(wait_until_ready(child, Duration::from_secs(20)).is_ok());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(windows)]
    #[test]
    fn a_player_that_fails_while_starting_is_reported_after_the_update() {
        let temp = tempfile::tempdir().unwrap();
        let work = temp.path();
        write_update_log(work, "Update completed.\n", false);
        // The test executable rejects --profile and exits with a failure, like a player that
        // crashes while starting. A console program ends the input wait at once, so it is waited
        // for first.
        let exited = |argument: &str| {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .arg(argument)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            child.wait().unwrap();
            child
        };

        assert!(wait_for_restart(work, exited("--list"), Duration::from_secs(20)).is_none());
        let error = wait_for_restart(work, exited("--profile"), Duration::from_secs(20))
            .expect("the failed start is reported");
        assert!(error.to_string().starts_with("BMZ exited while starting ("), "{error}");
        let log = fs::read_to_string(work.join("update.log")).unwrap();
        assert_eq!(log, format!("Update completed.\nBMZ did not restart: {error}\n"));
    }

    #[test]
    fn the_recovery_command_names_the_running_helper_and_a_typable_root() {
        let command = recovery_command(Path::new(r"\\?\C:\Games\BMZ Player"));
        let helper = crate::progress::display_path(&std::env::current_exe().unwrap());
        let helper = powershell_literal(&helper);
        assert_eq!(command, format!(r"& {helper} --recover 'C:\Games\BMZ Player'"));
    }

    #[test]
    fn the_recovery_command_keeps_quotes_and_dollar_signs_literal() {
        let command = recovery_command(Path::new("C:\\Games\\Pat's \u{2019}$BMZ"));
        let (_, root) = command.rsplit_once(" --recover ").unwrap();
        assert_eq!(root, "'C:\\Games\\Pat''s \u{2019}\u{2019}$BMZ'");
    }

    #[test]
    fn all_running_instances_block_exclusive_update_lock() {
        let temp = tempfile::tempdir().unwrap();
        crate::manifest::write_test_package(
            temp.path(),
            "0.5.0",
            &[("bmz-player.exe", b"app"), (crate::HELPER, b"helper")],
        );
        let first = instance_guard(temp.path()).unwrap();
        let second = instance_guard(temp.path()).unwrap();
        let updater = lock_file(temp.path(), crate::INSTANCE_LOCK).unwrap();
        assert!(updater.try_lock().is_err());
        drop(first);
        assert!(updater.try_lock().is_err());
        drop(second);
        updater.try_lock().unwrap();
        assert!(instance_guard(temp.path()).is_err());
    }

    #[test]
    fn bridge_updates_wait_for_legacy_instances_and_guard_both_lock_generations() {
        let temp = tempfile::tempdir().unwrap();
        crate::manifest::write_test_package(
            temp.path(),
            "0.4.0",
            &[("bmz-player.exe", b"app"), (crate::LEGACY_HELPER, b"helper")],
        );
        let running = instance_guard(temp.path()).unwrap();
        let (_updates, locks) = update_guards(temp.path()).unwrap();
        assert_eq!(locks.len(), 2);
        assert!(locks[1].try_lock().is_err());
        drop(running);
        for lock in &locks {
            lock.try_lock().unwrap();
        }
        assert!(instance_guard(temp.path()).is_err());
        assert!(update_guards(temp.path()).is_err());
    }

    #[test]
    fn a_legacy_install_requires_its_instance_lock_for_startup_and_recovery() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        crate::manifest::write_test_package(
            root,
            "0.4.0",
            &[("bmz-player.exe", b"app"), (crate::LEGACY_HELPER, b"helper")],
        );
        let legacy_lock = root.join(crate::LEGACY_INSTANCE_LOCK);
        fs::create_dir(&legacy_lock).unwrap();
        assert!(!root.join(crate::INSTANCE_LOCK).exists());

        assert!(instance_guard(root).is_err());
        assert!(recover(root).is_err());
        assert!(!root.join(crate::INSTANCE_LOCK).exists());
        assert!(legacy_lock.is_dir());
    }
}
