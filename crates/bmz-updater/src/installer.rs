//! Retire known app-local DLLs after a successful Inno Setup upgrade to SxS.

use crate::{
    manifest::{PackageKind, PackageManifest, checked_path, reject_link},
    transaction,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

pub const APPDATA_MIGRATION_LOCK_FILE: &str = ".bmz-data-migration.lock";
/// BMZ Playerが旧AppDataからの移行に失敗したときに旧AppDataへ残す記録。
pub const DATA_MIGRATION_FAILURE_FILE: &str = ".bmz-data-migration-failed.toml";
/// BMZ Playerが旧AppDataからデータを移している途中であることを示す印。移行元の旧AppDataに置く。
pub const DATA_MIGRATION_MARKER_FILE: &str = ".bmz-data-migration-in-progress.toml";
/// BMZ Playerが旧AppDataから移したデータを切り替えまで置く、インストール先の作業用ディレクトリ。
pub const DATA_MIGRATION_STAGING_DIR: &str = ".bmz-data-migration";
const BACKUP: &str = "updater/installer-dll-backup";
const PREVIOUS: &str = "updater/installer-dll-backup/previous-package.json";
const MANAGED_DATA_FILES: [&str; 6] = [
    "config.toml",
    "library.db",
    "library.db-wal",
    "library.db-shm",
    "library.db-journal",
    DATA_MIGRATION_FAILURE_FILE,
];
const MANAGED_DATA_DIRS: [&str; 4] = ["profiles", "cache", "logs", "skins"];
const MANAGED_UPDATER_FILES: [&str; 3] = ["bmz-package.json", "bmz-updater.exe", "active.json"];
const MANAGED_UPDATER_LOCKS: [&str; 2] = ["instance.lock", "update.lock"];
const MANAGED_UPDATER_DIRS: [&str; 2] = ["installer-dll-backup", "legacy-backups"];
const SQLITE_COMPANION_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];

pub fn prepare_dll_cleanup(root: &Path) -> Result<()> {
    let Some(old) = PackageManifest::read_optional(root)? else { return Ok(()) };
    if old.kind != PackageKind::Installer
        || (old.uses_sxs() && old.manifest_path() != crate::LEGACY_MANIFEST)
    {
        return Ok(());
    }
    let previous = checked_path(root, PREVIOUS)?;
    fs::create_dir_all(checked_path(root, BACKUP)?)?;
    // Keep the inventory even if Setup or an individual rename fails and Setup has to be rerun.
    transaction::atomic_json(&previous, &old)
}

pub fn retire_dlls(root: &Path, expected_version: &str) -> Result<()> {
    let Some(old) = PackageManifest::read_file(&checked_path(root, PREVIOUS)?)? else {
        return Ok(());
    };
    ensure!(old.kind == PackageKind::Installer, "invalid installer snapshot");
    let new = PackageManifest::read(root)?;
    ensure!(
        new.kind == PackageKind::Installer
            && new.uses_sxs()
            && new.version == expected_version
            && new.target == old.target,
        "SxS Setup did not install the expected package"
    );
    ensure!(transaction::pending_update(root)?.is_none(), "unfinished portable update");
    // Setup can finish with a file skipped or pending replacement. Check the installed loader inputs.
    for entry in new
        .files
        .iter()
        .filter(|entry| entry.path == "bmz-player.exe" || entry.path.starts_with("dll/"))
    {
        ensure!(
            entry.matches(&checked_path(root, &entry.path)?, &mut || Ok(()))?,
            "installed SxS file did not verify: {}",
            entry.path
        );
    }

    let mut dlls = Vec::new();
    for entry in old.files.iter().filter(|entry| {
        !entry.path.contains('/') && entry.path.to_ascii_lowercase().ends_with(".dll")
    }) {
        let name = &entry.path;
        match checked_path(root, name).and_then(|path| {
            let matches = entry.matches(&path, &mut || Ok(()))?;
            Ok((path, matches))
        }) {
            Ok((path, true)) => dlls.push((name, path)),
            Ok((path, false)) if path.exists() => println!("Preserving modified root DLL: {name}"),
            Err(error) => eprintln!("Preserving root DLL {name}: {error:#}"),
            _ => {}
        }
    }

    let mut complete = true;
    if !dlls.is_empty() {
        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_nanos();
        let backup = checked_path(root, &format!("{BACKUP}/{stamp}-{}", std::process::id()))?;
        fs::create_dir(&backup)?;
        for (name, path) in dlls {
            let destination = backup.join(name);
            match fs::rename(&path, &destination) {
                Ok(()) => println!("Retired root DLL to {}", destination.display()),
                Err(error) => {
                    eprintln!("Kept root DLL {name}: {error}");
                    complete = false;
                }
            }
        }
    }

    // Retire legacy root manifest and helper when upgrading to grouped layout.
    if new.manifest_path() == crate::MANIFEST && old.manifest_path() == crate::LEGACY_MANIFEST {
        retire_legacy_root_files(root, &old);
    }

    // Best-effort cleanup of legacy locks and completed legacy update dirs.
    #[cfg(windows)]
    if let Err(error) = crate::process::cleanup_legacy_layout(root) {
        eprintln!("Deferred legacy layout cleanup: {error:#}");
    }

    ensure!(complete, "some DLLs could not be retired; close running applications and rerun Setup");
    Ok(())
}

fn retire_legacy_root_files(root: &Path, old: &PackageManifest) {
    if let Ok(legacy_manifest) = checked_path(root, crate::LEGACY_MANIFEST)
        && let Ok(Some(on_disk)) = PackageManifest::read_file(&legacy_manifest)
        && on_disk == *old
    {
        if let Err(error) = fs::remove_file(&legacy_manifest) {
            eprintln!("Kept legacy manifest {}: {error}", crate::LEGACY_MANIFEST);
        } else {
            println!("Removed legacy manifest {}", crate::LEGACY_MANIFEST);
        }
    }

    if let Some(helper_entry) = old.files.iter().find(|entry| entry.path == crate::LEGACY_HELPER)
        && let Ok(legacy_helper) = checked_path(root, crate::LEGACY_HELPER)
        && helper_entry.matches(&legacy_helper, &mut || Ok(())).unwrap_or(false)
    {
        if let Err(error) = fs::remove_file(&legacy_helper) {
            eprintln!("Kept legacy helper {}: {error}", crate::LEGACY_HELPER);
        } else {
            println!("Removed legacy helper {}", crate::LEGACY_HELPER);
        }
    }
}

/// Remove only BMZ-managed user data belonging to a single installation (`{install_dir}/data` and
/// `{install_dir}/updater`), refusing symlinks/reparse points at every path component including
/// parent directories, preserving unknown files, aborting before any deletion when the
/// installation or its data directory is in use, and reporting every genuine deletion failure.
pub fn purge_installer_data(install_dir: &Path) -> Result<()> {
    purge_installer_data_with(install_dir, || {})
}

/// `before_lock`は、最初の確認とロック取得の間に移行が始まって止まる競合をテストで再現するために使う。
fn purge_installer_data_with(install_dir: &Path, before_lock: impl FnOnce()) -> Result<()> {
    let install_dir = validate_purge_root(install_dir)?;
    let data_dir = install_dir.join("data");
    let updater_dir = install_dir.join("updater");
    let staging_dir = install_dir.join(DATA_MIGRATION_STAGING_DIR);
    // 旧AppDataからの移行が途中で止まっている間は、移したデータが作業用ディレクトリにある。
    // 移行を終わらせるか巻き戻すまで、このインストールのデータを消さない。
    ensure_no_unfinished_data_migration(&staging_dir)?;
    before_lock();

    let mut failures = Vec::new();
    let data_exists = match inspect_optional_purge_dir(&data_dir) {
        Ok(exists) => exists,
        Err(error) => {
            record_failure(&mut failures, format!("{error:#}"));
            false
        }
    };
    let updater_exists = match inspect_optional_purge_dir(&updater_dir) {
        Ok(exists) => exists,
        Err(error) => {
            record_failure(&mut failures, format!("{error:#}"));
            false
        }
    };

    // Abort before deleting anything if this installation is still running or updating.
    let mut updater_locks = Vec::new();
    if updater_exists {
        for name in MANAGED_UPDATER_LOCKS {
            if let Some(guard) = acquire_existing_updater_lock(&updater_dir.join(name))? {
                updater_locks.push(guard);
            }
        }
    }

    let mut data_lock = None;
    if data_exists {
        data_lock = acquire_existing_data_dir_exclusive_lock(&data_dir)?;
        preflight_unopened_sqlite_databases(&data_dir)?;
        if data_lock.is_none() {
            let guard = acquire_data_dir_exclusive_lock(&data_dir)?;
            if let Err(error) = preflight_unopened_sqlite_databases(&data_dir) {
                if let Some(guard) = guard {
                    let only_lock = dir_has_only_names(&data_dir, &[APPDATA_MIGRATION_LOCK_FILE]);
                    release_and_cleanup_lock(guard, true, only_lock);
                }
                return Err(error);
            }
            data_lock = guard;
        }
    }

    // ロックを取る前に移行が始まり、異常終了してロックが外れていることがある。
    // 削除の直前にもう一度確かめ、移行が途中なら何も消さない。
    if let Err(error) = ensure_no_unfinished_data_migration(&staging_dir) {
        if let Some(guard) = data_lock {
            release_and_cleanup_lock(guard, false, false);
        }
        for guard in updater_locks {
            release_and_cleanup_lock(guard, false, false);
        }
        return Err(error);
    }

    if data_exists {
        purge_managed_data_contents(&data_dir, &mut failures);
    }
    if updater_exists {
        purge_managed_updater_contents(&updater_dir, &mut failures);
    }

    if let Some(guard) = data_lock {
        let only_lock = dir_has_only_names(&data_dir, &[APPDATA_MIGRATION_LOCK_FILE]);
        release_and_cleanup_lock(guard, failures.is_empty(), only_lock);
    }
    if data_exists {
        remove_dir_if_empty(&data_dir, &mut failures);
    }

    let updater_ok = failures.is_empty();
    for guard in updater_locks {
        let only_locks = dir_has_only_names(&updater_dir, &MANAGED_UPDATER_LOCKS);
        release_and_cleanup_lock(guard, updater_ok, only_locks);
    }
    if updater_exists {
        remove_dir_if_empty(&updater_dir, &mut failures);
    }

    remove_dir_if_empty(&install_dir, &mut failures);
    finish_purge(failures)
}

/// Remove only BMZ-managed files inside explicitly confirmed legacy AppData directories
/// (`%APPDATA%\BMZ Player` and `%LOCALAPPDATA%\BMZ Player`), checking every path component
/// including parent directories for symlinks/reparse points, coordinating on
/// `.bmz-data-migration.lock` and open SQLite/log files so nothing is deleted while another
/// BMZ Player instance is using or migrating legacy AppData, and preserving unknown files.
pub fn purge_legacy_appdata(roaming_dir: &Path, local_dir: &Path) -> Result<()> {
    purge_legacy_appdata_with(roaming_dir, local_dir, || {})
}

/// `before_lock`は、最初の確認とロック取得の間に移行が始まって止まる競合をテストで再現するために使う。
fn purge_legacy_appdata_with(
    roaming_dir: &Path,
    local_dir: &Path,
    before_lock: impl FnOnce(),
) -> Result<()> {
    let roaming_dir = validate_purge_root(roaming_dir)?;
    let local_dir = validate_purge_root(local_dir)?;
    let marker = roaming_dir.join(DATA_MIGRATION_MARKER_FILE);
    // 移行が途中で止まった旧AppDataは、残りのデータがインストール先の作業用ディレクトリにある。
    // 移行するインストールが終わらせるまで消さない。ここでは早めに断り、排他ロックを取った後にも
    // もう一度確かめる。
    ensure_no_unfinished_data_migration(&marker)?;
    before_lock();

    let roaming_exists = inspect_optional_purge_dir(&roaming_dir)?;
    let local_exists = inspect_optional_purge_dir(&local_dir)?;

    let mut roaming_lock = None;
    if roaming_exists {
        // Check any existing lock file first so shared users and concurrent migrations fail fast
        // without creating or removing anything.
        roaming_lock = acquire_existing_data_dir_exclusive_lock(&roaming_dir)?;
    }

    // Detect lock-unaware legacy clients (e.g. v0.5.5) holding SQLite DBs or logs open before
    // creating a lock file or deleting any managed file in either roaming or local AppData.
    if roaming_exists {
        preflight_unopened_sqlite_databases(&roaming_dir)?;
    }
    if local_exists {
        preflight_unopened_local_dir(&local_dir)?;
    }

    if roaming_exists && roaming_lock.is_none() {
        let guard = acquire_data_dir_exclusive_lock(&roaming_dir)?;
        let recheck = preflight_unopened_sqlite_databases(&roaming_dir).and_then(|()| {
            if local_exists {
                preflight_unopened_local_dir(&local_dir)?;
            }
            Ok(())
        });
        if let Err(error) = recheck {
            if let Some(guard) = guard {
                let only_lock = dir_has_only_names(&roaming_dir, &[APPDATA_MIGRATION_LOCK_FILE]);
                release_and_cleanup_lock(guard, true, only_lock);
            }
            return Err(error);
        }
        roaming_lock = guard;
    }

    // 最初の確認の後、ロックを取るまでの間に移行が始まって異常終了すると、ロックは外れて印だけが
    // 残る。移行は排他ロックを取ってから印を書くので、ロックを持った今の確認で漏れはない。
    if roaming_exists && let Err(error) = ensure_no_unfinished_data_migration(&marker) {
        if let Some(guard) = roaming_lock {
            release_and_cleanup_lock(guard, false, false);
        }
        return Err(error);
    }

    let mut failures = Vec::new();
    if roaming_exists {
        purge_managed_data_contents(&roaming_dir, &mut failures);
    }
    if local_exists {
        safe_remove_dir_tree(&local_dir.join("cache"), &mut failures);
        safe_remove_dir_tree(&local_dir.join("logs"), &mut failures);
        remove_dir_if_empty(&local_dir, &mut failures);
    }

    if let Some(guard) = roaming_lock {
        let only_lock = dir_has_only_names(&roaming_dir, &[APPDATA_MIGRATION_LOCK_FILE]);
        release_and_cleanup_lock(guard, failures.is_empty(), only_lock);
    }
    if roaming_exists {
        remove_dir_if_empty(&roaming_dir, &mut failures);
    }

    finish_purge(failures)
}

fn ensure_no_unfinished_data_migration(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        _ => bail!(
            "BMZ Player data migration is unfinished ({}); start BMZ Player to finish it before deleting data",
            path.display()
        ),
    }
}

struct ExclusiveLockGuard {
    file: File,
    path: PathBuf,
}

fn inspect_optional_purge_dir(dir: &Path) -> Result<bool> {
    reject_link(dir)
        .with_context(|| format!("refusing to purge link/reparse point {}", dir.display()))?;
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => bail!("expected directory, refusing to purge {}", dir.display()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("failed to inspect {}", dir.display())),
    }
}

fn acquire_existing_data_dir_exclusive_lock(
    data_root: &Path,
) -> Result<Option<ExclusiveLockGuard>> {
    let lock_path = data_root.join(APPDATA_MIGRATION_LOCK_FILE);
    reject_link(&lock_path).with_context(|| {
        format!("refusing to use link/reparse point lock {}", lock_path.display())
    })?;
    match fs::symlink_metadata(&lock_path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => bail!("expected regular file for lock {}", lock_path.display()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to inspect {}", lock_path.display()));
        }
    }
    open_and_lock_data_dir(&lock_path, data_root, false).map(Some)
}

fn acquire_data_dir_exclusive_lock(data_root: &Path) -> Result<Option<ExclusiveLockGuard>> {
    if !inspect_optional_purge_dir(data_root)? {
        return Ok(None);
    }
    let lock_path = data_root.join(APPDATA_MIGRATION_LOCK_FILE);
    reject_link(&lock_path).with_context(|| {
        format!("refusing to use link/reparse point lock {}", lock_path.display())
    })?;
    if let Ok(meta) = fs::symlink_metadata(&lock_path)
        && !meta.is_file()
    {
        bail!("expected regular file for lock {}", lock_path.display());
    }
    open_and_lock_data_dir(&lock_path, data_root, true).map(Some)
}

fn open_and_lock_data_dir(
    lock_path: &Path,
    data_root: &Path,
    create: bool,
) -> Result<ExclusiveLockGuard> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(lock_path)
        .with_context(|| format!("failed to open data lock {}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(ExclusiveLockGuard { file, path: lock_path.to_path_buf() }),
        Err(TryLockError::WouldBlock) => bail!(
            "data directory {} is in use or being migrated by another BMZ Player process",
            data_root.display()
        ),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("failed to lock {}", lock_path.display()))
        }
    }
}

fn acquire_existing_updater_lock(lock_path: &Path) -> Result<Option<ExclusiveLockGuard>> {
    reject_link(lock_path).with_context(|| {
        format!("refusing to use link/reparse point lock {}", lock_path.display())
    })?;
    match fs::symlink_metadata(lock_path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => bail!("expected regular file for lock {}", lock_path.display()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to inspect {}", lock_path.display()));
        }
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(not(windows))]
    options.write(true);
    let file = options
        .open(lock_path)
        .with_context(|| format!("failed to open updater lock {}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(ExclusiveLockGuard { file, path: lock_path.to_path_buf() })),
        Err(TryLockError::WouldBlock) => bail!(
            "installation lock {} is held by a running BMZ Player or updater process",
            lock_path.display()
        ),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("failed to lock {}", lock_path.display()))
        }
    }
}

fn preflight_unopened_sqlite_databases(data_root: &Path) -> Result<()> {
    for name in ["library.db", "library.db-wal", "library.db-shm", "library.db-journal"] {
        probe_managed_file_if_present(&data_root.join(name))?;
    }
    if let Ok(entries) = fs::read_dir(data_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if is_migration_lock_path(&path) || reject_link(&path).is_err() {
                continue;
            }
            if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
                && is_sqlite_related_name(&path)
            {
                probe_managed_file_if_present(&path)?;
            }
        }
    }
    preflight_unopened_dir_tree(&data_root.join("profiles"))
}

fn preflight_unopened_local_dir(local_dir: &Path) -> Result<()> {
    preflight_unopened_dir_tree(&local_dir.join("logs"))
}

fn preflight_unopened_dir_tree(dir: &Path) -> Result<()> {
    if reject_link(dir).is_err() {
        return Ok(());
    }
    let meta = match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => meta,
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to inspect {}", dir.display()));
        }
    };
    let _ = meta;
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to list {}", dir.display()));
        }
    };
    for entry in entries {
        let entry = entry.with_context(|| format!("failed to read entry in {}", dir.display()))?;
        let child = entry.path();
        if reject_link(&child).is_err() {
            continue;
        }
        let child_meta = match fs::symlink_metadata(&child) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to inspect {}", child.display()));
            }
        };
        if child_meta.is_dir() {
            preflight_unopened_dir_tree(&child)?;
        } else if child_meta.is_file() {
            probe_file_not_open(&child)?;
        }
    }
    Ok(())
}

fn probe_managed_file_if_present(path: &Path) -> Result<()> {
    if reject_link(path).is_err() {
        return Ok(());
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => probe_file_not_open(path),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("failed to inspect {}", path.display())),
    }
}

#[cfg(windows)]
fn probe_file_not_open(path: &Path) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

    if reject_link(path).is_err() {
        return Ok(());
    }
    match OpenOptions::new()
        .read(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => bail!(
            "managed data file {} is currently open in another BMZ Player process ({error})",
            path.display()
        ),
    }
}

#[cfg(not(windows))]
fn probe_file_not_open(_path: &Path) -> Result<()> {
    Ok(())
}

fn is_migration_lock_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(APPDATA_MIGRATION_LOCK_FILE))
}

fn is_sqlite_related_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".db") {
        return true;
    }
    SQLITE_COMPANION_SUFFIXES
        .iter()
        .any(|suffix| lower.strip_suffix(suffix).is_some_and(|base| base.ends_with(".db")))
}

fn dir_has_only_names(dir: &Path, allowed: &[&str]) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return false;
        };
        if !allowed.iter().any(|candidate| name.eq_ignore_ascii_case(candidate)) {
            return false;
        }
    }
    true
}

fn release_and_cleanup_lock(
    guard: ExclusiveLockGuard,
    allow_remove: bool,
    dir_only_has_locks: bool,
) {
    let ExclusiveLockGuard { file, path } = guard;
    drop(file);
    if !allow_remove {
        return;
    }
    #[cfg(windows)]
    {
        let _ = dir_only_has_locks;
        remove_unused_lock_file_windows(&path);
    }
    #[cfg(not(windows))]
    {
        if dir_only_has_locks
            && reject_link(&path).is_ok()
            && fs::symlink_metadata(&path).is_ok_and(|meta| {
                meta.is_file() && meta.len() == 0 && !meta.permissions().readonly()
            })
        {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Delete an empty lock file only when no other process has it open.
///
/// The file is opened without sharing and deleted through that handle, so a process that opens
/// the lock file at the same moment either blocks this deletion or gets a sharing violation and
/// retries; two processes never end up locking different files with the same name.
#[cfg(windows)]
pub fn remove_unused_lock_file_windows(path: &Path) {
    let Ok(file) = open_for_verified_removal(path) else {
        // Another process opened the lock file (or it was already removed): keep locking intact.
        return;
    };
    if let Ok(meta) = file.metadata()
        && meta.len() == 0
        && !meta.permissions().readonly()
    {
        let _ = crate::windows_path::set_delete_disposition(&file, true);
    }
}

/// Prevent other opens, writes and renames until the verified handle is closed.
#[cfg(windows)]
pub fn open_for_verified_removal(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::{
        Foundation::GENERIC_READ,
        Storage::FileSystem::{DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT},
    };

    let file = OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::other("expected a regular file without a reparse point"));
    }
    Ok(file)
}

/// Mark a verified group for deletion on close. Returns false if the OS cannot
/// remove a read-only member safely and the whole group was retained.
#[cfg(windows)]
pub fn mark_verified_files_for_removal(files: &[(PathBuf, File)]) -> Result<bool> {
    mark_verified_with(files, mark_read_only)
}

#[cfg(windows)]
fn mark_verified_with(
    files: &[(PathBuf, File)],
    mark_read_only: impl Fn(&File) -> std::io::Result<()>,
) -> Result<bool> {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_CALL_NOT_IMPLEMENTED, ERROR_INVALID_FUNCTION,
        ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
    };
    crate::windows_path::try_mark_files_for_removal(files, |file, delete| {
        if !delete || !file.metadata()?.permissions().readonly() {
            crate::windows_path::set_delete_disposition(file, delete)?;
            return Ok(true);
        }
        // Windows 8.1 and some file systems lack FileDispositionInfoEx or
        // reject its read-only flag. Leave the attributes and all links alone.
        match mark_read_only(file) {
            Ok(()) => Ok(true),
            Err(error)
                if matches!(
                    error.raw_os_error().map(|e| e as u32),
                    Some(
                        ERROR_INVALID_PARAMETER
                            | ERROR_INVALID_FUNCTION
                            | ERROR_NOT_SUPPORTED
                            | ERROR_CALL_NOT_IMPLEMENTED
                            | ERROR_ACCESS_DENIED
                    )
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    })
}

#[cfg(windows)]
fn mark_read_only(file: &File) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_INFO_EX, FileDispositionInfoEx, SetFileInformationByHandle,
    };

    // A read-only config may have been copied successfully. Keep its attributes intact
    // if the rest of the group cannot be removed.
    let disposition = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn finish_purge(failures: Vec<String>) -> Result<()> {
    if failures.is_empty() {
        return Ok(());
    }
    bail!("failed to purge {} managed path(s):\n{}", failures.len(), failures.join("\n"));
}

fn record_failure(failures: &mut Vec<String>, message: String) {
    eprintln!("Purge error: {message}");
    failures.push(message);
}

fn validate_purge_root(path: &Path) -> Result<PathBuf> {
    ensure!(!path.as_os_str().is_empty(), "purge target path must not be empty");
    ensure!(path.is_absolute(), "purge target path must be absolute: {}", path.display());
    let mut current = PathBuf::new();
    let mut normal_count = 0usize;
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => current.push(prefix.as_os_str()),
            Component::RootDir => current.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                bail!("purge target path must not contain '..': {}", path.display());
            }
            Component::Normal(part) => {
                current.push(part);
                normal_count += 1;
                reject_link(&current).with_context(|| {
                    format!("refusing to purge through link/reparse point {}", current.display())
                })?;
            }
        }
    }
    ensure!(normal_count >= 2, "refusing to purge top-level or root directory: {}", path.display());
    Ok(current)
}

fn purge_managed_data_contents(data_root: &Path, failures: &mut Vec<String>) {
    for file in MANAGED_DATA_FILES {
        safe_remove_file(&data_root.join(file), failures);
    }
    for dir in MANAGED_DATA_DIRS {
        safe_remove_dir_tree(&data_root.join(dir), failures);
    }
}

fn purge_managed_updater_contents(updater_dir: &Path, failures: &mut Vec<String>) {
    for file in MANAGED_UPDATER_FILES {
        safe_remove_file(&updater_dir.join(file), failures);
    }
    for dir in MANAGED_UPDATER_DIRS {
        safe_remove_dir_tree(&updater_dir.join(dir), failures);
    }
    match fs::read_dir(updater_dir) {
        Ok(entries) => {
            for entry in entries {
                match entry {
                    Ok(entry) => {
                        let is_job = entry
                            .file_name()
                            .to_str()
                            .is_some_and(|name| name.to_ascii_lowercase().starts_with("job-"));
                        if !is_job {
                            continue;
                        }
                        let path = entry.path();
                        if let Err(error) = reject_link(&path) {
                            record_failure(
                                failures,
                                format!("refusing to traverse {}: {error:#}", path.display()),
                            );
                            continue;
                        }
                        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
                            safe_remove_dir_tree(&path, failures);
                        }
                    }
                    Err(error) => record_failure(
                        failures,
                        format!("failed to read entry in {}: {error}", updater_dir.display()),
                    ),
                }
            }
        }
        Err(error) => {
            record_failure(failures, format!("failed to list {}: {error}", updater_dir.display()))
        }
    }
}

fn safe_remove_file(path: &Path, failures: &mut Vec<String>) {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            record_failure(failures, format!("failed to inspect {}: {error}", path.display()));
            return;
        }
    };
    if let Err(error) = reject_link(path) {
        record_failure(
            failures,
            format!("refusing to remove link/reparse point {}: {error:#}", path.display()),
        );
        return;
    }
    if !meta.is_file() {
        record_failure(failures, format!("refusing to remove non-file entry {}", path.display()));
        return;
    }
    if let Err(error) = fs::remove_file(path)
        && error.kind() != ErrorKind::NotFound
    {
        record_failure(failures, format!("failed to delete file {}: {error}", path.display()));
    }
}

fn safe_remove_dir_tree(dir: &Path, failures: &mut Vec<String>) {
    let meta = match fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            record_failure(failures, format!("failed to inspect {}: {error}", dir.display()));
            return;
        }
    };
    if let Err(error) = reject_link(dir) {
        record_failure(
            failures,
            format!("refusing to traverse link/reparse point {}: {error:#}", dir.display()),
        );
        return;
    }
    if !meta.is_dir() {
        record_failure(
            failures,
            format!("expected directory, refusing to remove {}", dir.display()),
        );
        return;
    }

    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            record_failure(failures, format!("failed to list {}: {error}", dir.display()));
            return;
        }
    };

    let mut had_child_failure = false;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                record_failure(
                    failures,
                    format!("failed to read entry in {}: {error}", dir.display()),
                );
                had_child_failure = true;
                continue;
            }
        };
        let child = entry.path();
        if let Err(error) = reject_link(&child) {
            record_failure(
                failures,
                format!("refusing to traverse link/reparse point {}: {error:#}", child.display()),
            );
            had_child_failure = true;
            continue;
        }
        let child_meta = match fs::symlink_metadata(&child) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                record_failure(failures, format!("failed to inspect {}: {error}", child.display()));
                had_child_failure = true;
                continue;
            }
        };
        let before = failures.len();
        if child_meta.is_dir() {
            safe_remove_dir_tree(&child, failures);
        } else if child_meta.is_file() {
            safe_remove_file(&child, failures);
        } else {
            record_failure(
                failures,
                format!("refusing to remove unsupported entry {}", child.display()),
            );
        }
        if failures.len() > before {
            had_child_failure = true;
        }
    }

    if had_child_failure {
        return;
    }
    if let Err(error) = fs::remove_dir(dir)
        && error.kind() != ErrorKind::NotFound
    {
        record_failure(failures, format!("failed to remove directory {}: {error}", dir.display()));
    }
}

fn remove_dir_if_empty(dir: &Path, failures: &mut Vec<String>) {
    let meta = match fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            record_failure(failures, format!("failed to inspect {}: {error}", dir.display()));
            return;
        }
    };
    if reject_link(dir).is_err() || !meta.is_dir() {
        return;
    }
    let mut entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            record_failure(failures, format!("failed to list {}: {error}", dir.display()));
            return;
        }
    };
    if entries.next().is_some() {
        println!("Preserving non-empty directory: {}", dir.display());
        return;
    }
    drop(entries);
    if let Err(error) = fs::remove_dir(dir)
        && error.kind() != ErrorKind::NotFound
    {
        record_failure(
            failures,
            format!("failed to remove empty directory {}: {error}", dir.display()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::PackageFile;
    use sha2::{Digest, Sha256};

    fn sha256_hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[cfg(windows)]
    #[test]
    fn verified_cleanup_keeps_the_group_if_read_only_disposition_is_unavailable() {
        use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED};
        for error in [ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED] {
            let temp = tempfile::tempdir().unwrap();
            let db = temp.path().join("library.db");
            let wal = temp.path().join("library.db-wal");
            fs::write(&db, b"read-only").unwrap();
            fs::write(&wal, b"committed").unwrap();
            let mut permissions = fs::metadata(&db).unwrap().permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&db, permissions).unwrap();
            let files = [wal.clone(), db.clone()].map(|path| {
                let handle = open_for_verified_removal(&path).unwrap();
                (path, handle)
            });
            let removed = mark_verified_with(&files, |_| {
                Err(std::io::Error::from_raw_os_error(error as i32))
            })
            .unwrap();
            assert!(!removed);
            drop(files);
            assert_eq!(fs::read(&db).unwrap(), b"read-only");
            assert!(fs::metadata(&db).unwrap().permissions().readonly());
            assert_eq!(fs::read(&wal).unwrap(), b"committed");
        }
    }

    #[test]
    fn retires_unmodified_legacy_dlls_manifest_helper_and_prunes_backups() {
        let stamp = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root =
            std::env::temp_dir().join(format!("bmz-installer-test-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&root).unwrap();

        let old_exe = b"old-exe";
        let old_dll = b"old-dll";
        let mod_dll_orig = b"mod-dll-orig";
        let mod_dll_user = b"mod-dll-user";
        let old_helper = b"old-helper";

        fs::write(root.join("bmz-player.exe"), old_exe).unwrap();
        fs::write(root.join("avcodec.dll"), old_dll).unwrap();
        fs::write(root.join("modified.dll"), mod_dll_user).unwrap();
        fs::write(root.join("bmz-updater.exe"), old_helper).unwrap();

        let old_manifest = PackageManifest {
            schema: 1,
            min_updater_protocol: 3,
            kind: PackageKind::Installer,
            version: "0.5.3".into(),
            target: "windows-x64".into(),
            files: vec![
                PackageFile {
                    path: "bmz-player.exe".into(),
                    sha256: sha256_hex(old_exe),
                    size: old_exe.len() as u64,
                },
                PackageFile {
                    path: "avcodec.dll".into(),
                    sha256: sha256_hex(old_dll),
                    size: old_dll.len() as u64,
                },
                PackageFile {
                    path: "modified.dll".into(),
                    sha256: sha256_hex(mod_dll_orig),
                    size: mod_dll_orig.len() as u64,
                },
                PackageFile {
                    path: "bmz-updater.exe".into(),
                    sha256: sha256_hex(old_helper),
                    size: old_helper.len() as u64,
                },
            ],
        };
        transaction::atomic_json(&root.join(crate::LEGACY_MANIFEST), &old_manifest).unwrap();

        prepare_dll_cleanup(&root).unwrap();
        assert!(root.join(PREVIOUS).exists());

        // Simulate SxS + grouped Setup installing new files over the directory.
        let sxs_files: [(&str, &[u8]); 7] = [
            ("bmz-player.exe", b"new-exe"),
            (crate::HELPER, b"new-helper"),
            ("dll/avcodec.dll", b"new-dll"),
            ("dll/dll.manifest", b"<assembly/>"),
            ("dll/vcruntime140.dll", b"vc"),
            ("dll/ucrtbase.dll", b"ucrt"),
            ("dll/api-ms-win-crt-runtime-l1-1-0.dll", b"fwd"),
        ];
        fs::create_dir_all(root.join("dll")).unwrap();
        fs::create_dir_all(root.join("updater")).unwrap();
        let mut new_files = Vec::new();
        for (path, bytes) in sxs_files {
            fs::write(root.join(path), bytes).unwrap();
            new_files.push(PackageFile {
                path: path.into(),
                sha256: sha256_hex(bytes),
                size: bytes.len() as u64,
            });
        }
        let new_manifest = PackageManifest {
            schema: 1,
            min_updater_protocol: crate::PROTOCOL,
            kind: PackageKind::Installer,
            version: "0.5.6".into(),
            target: "windows-x64".into(),
            files: new_files,
        };
        transaction::atomic_json(&root.join(crate::MANIFEST), &new_manifest).unwrap();

        retire_dlls(&root, "0.5.6").unwrap();

        assert!(!root.join("avcodec.dll").exists(), "unmodified root DLL must be retired");
        assert!(root.join("modified.dll").exists(), "modified root DLL must be preserved");
        assert!(!root.join(crate::LEGACY_MANIFEST).exists(), "legacy manifest removed");
        assert!(!root.join(crate::LEGACY_HELPER).exists(), "legacy helper removed");

        // Subsequent startup cleanup prunes verified unmodified retired DLLs and backup folder.
        crate::cleanup::prune_completed_artifacts(&root).unwrap();
        assert!(!root.join(BACKUP).exists(), "verified installer DLL backup should be pruned");

        let _ = fs::remove_dir_all(&root);
    }

    fn test_root(label: &str) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::Builder::new()
            .prefix(&format!("bmz-updater-installer-{label}-"))
            .tempdir()
            .unwrap();
        // Canonicalize the OS temp base so macOS `/var` -> `/private/var` does not trip link checks.
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("root");
        fs::create_dir_all(&root).unwrap();
        (temp, root)
    }

    fn write_file(path: &Path, content: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn create_dir_link(target: &Path, link_path: &Path) {
        if let Some(parent) = link_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link_path)
                .arg(target)
                .status()
                .unwrap();
            assert!(status.success(), "mklink /J failed");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link_path).unwrap();
        }
    }

    #[test]
    fn purge_installer_data_removes_managed_entries_and_preserves_unknown_files() {
        let (_temp, root) = test_root("purge-normal");
        let install = root.join("install");
        write_file(&install.join("data").join("config.toml"), b"cfg");
        write_file(&install.join("data").join("library.db"), b"db");
        write_file(&install.join("data").join("library.db-wal"), b"wal");
        write_file(&install.join("data").join(".bmz-data-migration.lock"), b"");
        write_file(&install.join("data").join("profiles").join("default").join("score.db"), b"s");
        write_file(&install.join("data").join("skins").join("custom").join("play.lua"), b"lua");
        write_file(&install.join("data").join("cache").join("c.bin"), b"c");
        write_file(&install.join("data").join("logs").join("bmz.log"), b"l");
        write_file(&install.join("data").join("unknown-user-note.txt"), b"keep data file");
        write_file(&install.join("updater").join("bmz-package.json"), b"{}");
        write_file(&install.join("updater").join("job-123").join("backup"), b"b");
        write_file(&install.join("updater").join("installer-dll-backup").join("a.dll"), b"dll");
        write_file(&install.join("unknown.txt"), b"keep root file");
        write_file(
            &install.join("resources").join("skins").join("custom").join("日本語 skin.lua"),
            b"custom skin",
        );

        purge_installer_data(&install).unwrap();

        assert!(!install.join("data").join("config.toml").exists());
        assert!(!install.join("data").join("library.db").exists());
        assert!(!install.join("data").join("profiles").exists());
        assert!(!install.join("data").join("skins").exists());
        assert!(!install.join("updater").exists());
        assert_eq!(
            fs::read(install.join("data").join("unknown-user-note.txt")).unwrap(),
            b"keep data file"
        );
        assert_eq!(fs::read(install.join("unknown.txt")).unwrap(), b"keep root file");
        assert_eq!(
            fs::read(
                install.join("resources").join("skins").join("custom").join("日本語 skin.lua")
            )
            .unwrap(),
            b"custom skin"
        );
    }

    #[test]
    fn purge_installer_data_rejects_junction_as_data_root_without_touching_target() {
        let (_temp, root) = test_root("purge-data-junction");
        let install = root.join("install");
        let external = root.join("external-data");
        fs::create_dir_all(&install).unwrap();
        write_file(&external.join("config.toml"), b"external config");
        write_file(&external.join("profiles").join("default").join("score.db"), b"external score");
        create_dir_link(&external, &install.join("data"));

        let err = purge_installer_data(&install).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("reparse point") || message.contains("symlink"),
            "unexpected error: {message}"
        );
        assert_eq!(fs::read(external.join("config.toml")).unwrap(), b"external config");
        assert_eq!(
            fs::read(external.join("profiles").join("default").join("score.db")).unwrap(),
            b"external score"
        );
    }

    #[test]
    fn purge_installer_data_rejects_junction_in_parent_dir_without_touching_target() {
        let (_temp, root) = test_root("purge-parent-junction");
        let real_parent = root.join("real-parent");
        let linked_parent = root.join("linked-parent");
        write_file(&real_parent.join("install").join("data").join("config.toml"), b"keep me");
        create_dir_link(&real_parent, &linked_parent);

        let err = purge_installer_data(&linked_parent.join("install")).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("reparse point") || message.contains("symlink"),
            "unexpected error: {message}"
        );
        assert_eq!(
            fs::read(real_parent.join("install").join("data").join("config.toml")).unwrap(),
            b"keep me"
        );
    }

    #[test]
    fn purge_installer_data_rejects_nested_junction_without_touching_external_target() {
        let (_temp, root) = test_root("purge-nested-junction");
        let install = root.join("install");
        let external_skin = root.join("external-skin");
        write_file(&install.join("data").join("config.toml"), b"cfg");
        write_file(&external_skin.join("sentinel.txt"), b"external skin sentinel");
        create_dir_link(&external_skin, &install.join("data").join("skins").join("linked-skin"));

        let err = purge_installer_data(&install).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("reparse point") || message.contains("symlink"),
            "unexpected error: {message}"
        );
        assert_eq!(
            fs::read(external_skin.join("sentinel.txt")).unwrap(),
            b"external skin sentinel"
        );
        assert!(!install.join("data").join("config.toml").exists());
    }

    #[cfg(windows)]
    #[test]
    fn purge_installer_data_reports_locked_file_failure() {
        use std::os::windows::fs::OpenOptionsExt;

        let (_temp, root) = test_root("purge-locked");
        let install = root.join("install");
        let cfg = install.join("data").join("config.toml");
        write_file(&cfg, b"locked");
        write_file(&install.join("data").join("library.db"), b"removable");

        let lock = fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&cfg).unwrap();
        let err = purge_installer_data(&install).unwrap_err();
        drop(lock);

        let message = format!("{err:#}");
        assert!(message.contains("config.toml"), "unexpected error: {message}");
        assert!(cfg.exists());
        assert!(!install.join("data").join("library.db").exists());
    }

    #[test]
    fn purge_rechecks_unfinished_migration_after_taking_the_lock() {
        // 既存のロックファイルを使う経路と、新しく作る経路の両方を試す。
        for existing_lock in [false, true] {
            let (_temp, root) = test_root("purge-migration-race");
            let roaming = root.join("roaming").join("BMZ Player");
            let local = root.join("local").join("BMZ Player");
            write_file(&roaming.join("config.toml"), b"cfg");
            write_file(&roaming.join("profiles").join("default").join("score.db"), b"score");
            write_file(&local.join("cache").join("c.bin"), b"c");
            if existing_lock {
                write_file(&roaming.join(APPDATA_MIGRATION_LOCK_FILE), b"");
            }

            // 最初の確認の後で移行が始まり、印を書いて異常終了した。
            let err = purge_legacy_appdata_with(&roaming, &local, || {
                write_file(&roaming.join(DATA_MIGRATION_MARKER_FILE), b"id = \"x\"\n");
            })
            .unwrap_err();
            assert!(format!("{err:#}").contains("unfinished"), "unexpected error: {err:#}");
            assert_eq!(fs::read(roaming.join("config.toml")).unwrap(), b"cfg");
            assert_eq!(
                fs::read(roaming.join("profiles").join("default").join("score.db")).unwrap(),
                b"score"
            );
            assert_eq!(fs::read(local.join("cache").join("c.bin")).unwrap(), b"c");
        }

        for existing_lock in [false, true] {
            let (_temp, root) = test_root("purge-install-migration-race");
            let install = root.join("install");
            write_file(&install.join("data").join("config.toml"), b"cfg");
            write_file(&install.join("updater").join("bmz-package.json"), b"{}");
            if existing_lock {
                write_file(&install.join("data").join(APPDATA_MIGRATION_LOCK_FILE), b"");
                write_file(&install.join("updater").join("instance.lock"), b"");
            }

            let err = purge_installer_data_with(&install, || {
                write_file(
                    &install.join(DATA_MIGRATION_STAGING_DIR).join("state.toml"),
                    b"phase = \"moving\"\n",
                );
            })
            .unwrap_err();
            assert!(format!("{err:#}").contains("unfinished"), "unexpected error: {err:#}");
            assert_eq!(fs::read(install.join("data").join("config.toml")).unwrap(), b"cfg");
            assert_eq!(fs::read(install.join("updater").join("bmz-package.json")).unwrap(), b"{}");
            assert!(install.join(DATA_MIGRATION_STAGING_DIR).join("state.toml").is_file());
        }
    }

    #[test]
    fn purge_refuses_while_a_data_migration_is_unfinished() {
        let (_temp, root) = test_root("purge-unfinished-migration");
        let roaming = root.join("roaming").join("BMZ Player");
        let local = root.join("local").join("BMZ Player");
        let install = root.join("install");
        write_file(&roaming.join("config.toml"), b"cfg");
        write_file(&roaming.join(DATA_MIGRATION_MARKER_FILE), b"id = \"x\"\n");
        write_file(&local.join("cache").join("c.bin"), b"c");
        write_file(&install.join("data").join("config.toml"), b"cfg");
        write_file(
            &install.join(DATA_MIGRATION_STAGING_DIR).join("data").join("songs").join("a.bms"),
            b"song",
        );

        let err = purge_legacy_appdata(&roaming, &local).unwrap_err();
        assert!(format!("{err:#}").contains("unfinished"), "unexpected error: {err:#}");
        assert_eq!(fs::read(roaming.join("config.toml")).unwrap(), b"cfg");
        assert_eq!(fs::read(local.join("cache").join("c.bin")).unwrap(), b"c");

        let err = purge_installer_data(&install).unwrap_err();
        assert!(format!("{err:#}").contains("unfinished"), "unexpected error: {err:#}");
        assert_eq!(fs::read(install.join("data").join("config.toml")).unwrap(), b"cfg");
        assert!(
            install
                .join(DATA_MIGRATION_STAGING_DIR)
                .join("data")
                .join("songs")
                .join("a.bms")
                .is_file()
        );

        // 移行が終わって印と作業用ディレクトリが消えれば削除できる。
        fs::remove_file(roaming.join(DATA_MIGRATION_MARKER_FILE)).unwrap();
        fs::remove_dir_all(install.join(DATA_MIGRATION_STAGING_DIR)).unwrap();
        purge_legacy_appdata(&roaming, &local).unwrap();
        purge_installer_data(&install).unwrap();
        assert!(!roaming.join("config.toml").exists());
        assert!(!install.join("data").exists());
    }

    #[test]
    fn purge_legacy_appdata_removes_managed_entries_and_rejects_links() {
        let (_temp, root) = test_root("purge-legacy");
        let roaming = root.join("roaming").join("BMZ Player");
        let local = root.join("local").join("BMZ Player");
        write_file(&roaming.join("config.toml"), b"cfg");
        write_file(&roaming.join("profiles").join("default").join("score.db"), b"score");
        write_file(&roaming.join("custom-keep.txt"), b"keep");
        write_file(&local.join("cache").join("c.bin"), b"c");
        write_file(&local.join("logs").join("bmz.log"), b"l");

        purge_legacy_appdata(&roaming, &local).unwrap();
        assert!(!roaming.join("config.toml").exists());
        assert!(!roaming.join("profiles").exists());
        assert_eq!(fs::read(roaming.join("custom-keep.txt")).unwrap(), b"keep");
        assert!(!local.exists());

        // Refuses junction on legacy roaming dir without deleting external files.
        let external = root.join("external-roaming");
        let linked_roaming = root.join("roaming-link").join("BMZ Player");
        write_file(&external.join("config.toml"), b"do not delete");
        create_dir_link(&external, &linked_roaming);

        let err = purge_legacy_appdata(&linked_roaming, &local).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("reparse point") || message.contains("symlink"),
            "unexpected error: {message}"
        );
        assert_eq!(fs::read(external.join("config.toml")).unwrap(), b"do not delete");
    }

    #[test]
    fn purge_legacy_appdata_aborts_without_deleting_anything_when_shared_lock_is_held() {
        let (_temp, root) = test_root("purge-legacy-shared-lock");
        let roaming = root.join("roaming").join("BMZ Player");
        let local = root.join("local").join("BMZ Player");
        let lock_path = roaming.join(APPDATA_MIGRATION_LOCK_FILE);
        write_file(&roaming.join("config.toml"), b"cfg");
        write_file(&roaming.join("library.db"), b"lib");
        write_file(&roaming.join("profiles").join("default").join("score.db"), b"score");
        write_file(&roaming.join("profiles").join("default").join("replays").join("r1.bin"), b"rp");
        write_file(&roaming.join("skins").join("custom").join("play.lua"), b"lua");
        write_file(&roaming.join("custom-keep.txt"), b"keep");
        write_file(&local.join("cache").join("c.bin"), b"cache");
        write_file(&local.join("logs").join("bmz-player.log"), b"log");
        write_file(&lock_path, b"");

        let shared_lock = OpenOptions::new().read(true).write(true).open(&lock_path).unwrap();
        shared_lock.try_lock_shared().unwrap();

        let err = purge_legacy_appdata(&roaming, &local).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("in use") || message.contains("migrated"),
            "unexpected error: {message}"
        );

        // Nothing in either roaming or local AppData may be deleted while shared lock is held.
        assert_eq!(fs::read(roaming.join("config.toml")).unwrap(), b"cfg");
        assert_eq!(fs::read(roaming.join("library.db")).unwrap(), b"lib");
        assert_eq!(
            fs::read(roaming.join("profiles").join("default").join("score.db")).unwrap(),
            b"score"
        );
        assert_eq!(
            fs::read(roaming.join("profiles").join("default").join("replays").join("r1.bin"))
                .unwrap(),
            b"rp"
        );
        assert_eq!(
            fs::read(roaming.join("skins").join("custom").join("play.lua")).unwrap(),
            b"lua"
        );
        assert_eq!(fs::read(roaming.join("custom-keep.txt")).unwrap(), b"keep");
        assert!(lock_path.exists());
        assert_eq!(fs::read(local.join("cache").join("c.bin")).unwrap(), b"cache");
        assert_eq!(fs::read(local.join("logs").join("bmz-player.log")).unwrap(), b"log");

        // Once the shared lock is released, purge succeeds and preserves only unknown files.
        drop(shared_lock);
        purge_legacy_appdata(&roaming, &local).unwrap();
        assert!(!roaming.join("config.toml").exists());
        assert!(!roaming.join("library.db").exists());
        assert!(!roaming.join("profiles").exists());
        assert!(!roaming.join("skins").exists());
        assert_eq!(fs::read(roaming.join("custom-keep.txt")).unwrap(), b"keep");
        assert!(!local.exists());
    }

    #[test]
    fn purge_legacy_appdata_aborts_without_deleting_anything_when_exclusive_migration_lock_is_held()
    {
        let (_temp, root) = test_root("purge-legacy-exclusive-lock");
        let roaming = root.join("roaming").join("BMZ Player");
        let local = root.join("local").join("BMZ Player");
        let lock_path = roaming.join(APPDATA_MIGRATION_LOCK_FILE);
        write_file(&roaming.join("config.toml"), b"cfg");
        write_file(&roaming.join("library.db"), b"lib");
        write_file(&roaming.join("profiles").join("default").join("score.db"), b"score");
        write_file(&local.join("cache").join("c.bin"), b"cache");
        write_file(&local.join("logs").join("bmz-player.log"), b"log");
        write_file(&lock_path, b"");

        let migration_lock = OpenOptions::new().read(true).write(true).open(&lock_path).unwrap();
        migration_lock.try_lock().unwrap();

        let err = purge_legacy_appdata(&roaming, &local).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("in use") || message.contains("migrated"),
            "unexpected error: {message}"
        );

        assert_eq!(fs::read(roaming.join("config.toml")).unwrap(), b"cfg");
        assert_eq!(fs::read(roaming.join("library.db")).unwrap(), b"lib");
        assert_eq!(
            fs::read(roaming.join("profiles").join("default").join("score.db")).unwrap(),
            b"score"
        );
        assert!(lock_path.exists());
        assert_eq!(fs::read(local.join("cache").join("c.bin")).unwrap(), b"cache");
        assert_eq!(fs::read(local.join("logs").join("bmz-player.log")).unwrap(), b"log");

        // Releasing the migration lock allows clean full removal including empty directories.
        drop(migration_lock);
        purge_legacy_appdata(&roaming, &local).unwrap();
        assert!(!roaming.exists());
        assert!(!local.exists());
    }

    #[cfg(windows)]
    #[test]
    fn purge_legacy_appdata_aborts_without_deleting_anything_when_legacy_client_holds_files_open() {
        let (_temp, root) = test_root("purge-legacy-open-db");
        let roaming = root.join("roaming").join("BMZ Player");
        let local = root.join("local").join("BMZ Player");
        let library_db = roaming.join("library.db");
        let score_db = roaming.join("profiles").join("default").join("score.db");
        let log_file = local.join("logs").join("bmz-player.log");

        write_file(&roaming.join("config.toml"), b"cfg");
        write_file(&library_db, b"SQLite format 3\0lib");
        write_file(&score_db, b"SQLite format 3\0score");
        write_file(&local.join("cache").join("c.bin"), b"cache");
        write_file(&log_file, b"log");

        // No `.bmz-data-migration.lock` exists: simulate lock-unaware v0.5.5 holding each file
        // open with default Windows sharing (FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).
        for (label, target) in
            [("library.db", &library_db), ("score.db", &score_db), ("bmz-player.log", &log_file)]
        {
            let handle = OpenOptions::new().read(true).write(true).open(target).unwrap();
            let err = purge_legacy_appdata(&roaming, &local).unwrap_err();
            drop(handle);

            let message = format!("{err:#}");
            assert!(message.contains("currently open"), "{label}: unexpected error: {message}");
            assert!(
                !roaming.join(APPDATA_MIGRATION_LOCK_FILE).exists(),
                "{label}: should abort before creating a lock file"
            );
            assert_eq!(fs::read(roaming.join("config.toml")).unwrap(), b"cfg");
            assert_eq!(fs::read(&library_db).unwrap(), b"SQLite format 3\0lib");
            assert_eq!(fs::read(&score_db).unwrap(), b"SQLite format 3\0score");
            assert_eq!(fs::read(local.join("cache").join("c.bin")).unwrap(), b"cache");
            assert_eq!(fs::read(&log_file).unwrap(), b"log");
        }

        // Once the legacy client closes its files, purge removes both legacy AppData directories.
        purge_legacy_appdata(&roaming, &local).unwrap();
        assert!(!roaming.exists());
        assert!(!local.exists());
    }

    #[test]
    fn purge_installer_data_aborts_without_deleting_anything_when_locks_are_held() {
        let (_temp, root) = test_root("purge-install-locks");
        let install = root.join("install");
        let instance_lock_path = install.join("updater").join("instance.lock");
        let data_lock_path = install.join("data").join(APPDATA_MIGRATION_LOCK_FILE);
        write_file(&install.join("data").join("config.toml"), b"cfg");
        write_file(&install.join("data").join("library.db"), b"lib");
        write_file(&data_lock_path, b"");
        write_file(&install.join("updater").join("bmz-package.json"), b"{}");
        write_file(&instance_lock_path, b"");

        // Active instance lock blocks deletion of both data/ and updater/.
        let instance_lock =
            OpenOptions::new().read(true).write(true).open(&instance_lock_path).unwrap();
        instance_lock.try_lock_shared().unwrap();
        let err = purge_installer_data(&install).unwrap_err();
        assert!(format!("{err:#}").contains("installation lock"));
        assert_eq!(fs::read(install.join("data").join("config.toml")).unwrap(), b"cfg");
        assert_eq!(fs::read(install.join("updater").join("bmz-package.json")).unwrap(), b"{}");
        drop(instance_lock);

        // Active data lock blocks deletion of both data/ and updater/.
        let data_lock = OpenOptions::new().read(true).write(true).open(&data_lock_path).unwrap();
        data_lock.try_lock_shared().unwrap();
        let err = purge_installer_data(&install).unwrap_err();
        assert!(format!("{err:#}").contains("in use"));
        assert_eq!(fs::read(install.join("data").join("config.toml")).unwrap(), b"cfg");
        assert_eq!(fs::read(install.join("updater").join("bmz-package.json")).unwrap(), b"{}");
        drop(data_lock);

        purge_installer_data(&install).unwrap();
        assert!(!install.join("data").exists());
        assert!(!install.join("updater").exists());
    }
}
