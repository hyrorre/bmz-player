// 自動移行はWindowsのinstaller配置だけで動く。他のOSではテストからだけ使う。
#![cfg_attr(not(windows), allow(dead_code))]

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use bmz_updater::manifest::{hash_file, reject_link};
#[cfg(test)]
use rusqlite::{Connection, OpenFlags};

use super::rebase::{
    PathRebaser, RebaseReport, SkinRefs, rebase_collection_db, rebase_config_toml,
    rebase_library_db, rebase_profile_toml, verify_sqlite_integrity,
};
use super::{
    AppPaths, SQLITE_COMPANION_SUFFIXES, has_existing_user_data, is_writable_install_root,
    platform_data_dir, same_path, sqlite_companion_path,
};

#[path = "migration_transfer.rs"]
mod transfer;

#[path = "migration_snapshot.rs"]
mod snapshot;

#[cfg(windows)]
#[path = "migration_progress_windows.rs"]
mod progress_window;

use transfer::{
    Direction, Layout, MIGRATION_ID_FILE, MigrationState, Mover, Phase, Scan, TransferOptions,
    count_files, path_exists, scan_roots,
};
pub use transfer::{ProgressSink, ProgressStage, ProgressUpdate};

pub const APPDATA_MIGRATION_LOCK_FILE: &str = bmz_updater::installer::APPDATA_MIGRATION_LOCK_FILE;
const MIGRATION_LOCK_FILE: &str = APPDATA_MIGRATION_LOCK_FILE;
/// 移行に失敗して元へ戻したことの記録。旧AppDataに置く。
pub const DATA_MIGRATION_FAILURE_FILE: &str = bmz_updater::installer::DATA_MIGRATION_FAILURE_FILE;
const FAILURE_RECORD_FILE: &str = DATA_MIGRATION_FAILURE_FILE;
/// 移行中であることを旧AppDataに残す印。データを動かし始める前に書き、
/// 切り替えか巻き戻しが終わってから消す。
const MARKER_FILE: &str = bmz_updater::installer::DATA_MIGRATION_MARKER_FILE;
const SHARED_LOCK_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
const SHARED_LOCK_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Holds a shared OS file lock on the active data directory (`data/` or legacy AppData) while
/// this process is running, coordinating with concurrent AppData migration and installer data
/// purge (`bmz-updater --purge-installer-data` / `--purge-legacy-appdata`).
///
/// Startup lock order is always:
/// 1. `updater/instance.lock` (shared, via `bmz_player::update::startup_guard`) for packaged
///    binaries and updater state;
/// 2. For an installer first run or migration, the installation lock (exclusive, temporary);
/// 3. `<data_dir>/.bmz-data-migration.lock` (shared, held by this guard) for user data.
///
/// `bmz_updater::installer::purge_installer_data()` acquires exclusive locks in the same order
/// using non-blocking `try_lock()`, preventing deadlocks while blocking deletion whenever any
/// BMZ Player process is starting or running against either the installation or its data dir.
#[derive(Debug)]
pub struct AppDataUseGuard {
    _file: File,
}

impl AppDataUseGuard {
    fn from_locked_file(data_dir: &Path, file: File) -> Result<Self> {
        // 移行が途中で止まった旧AppDataは、データがそろっていないので使わない。
        if let Some(unfinished) = unfinished_migration(data_dir) {
            return Err(unfinished.into());
        }
        Ok(Self { _file: file })
    }
}

/// For writable Windows installer installations without env overrides, move existing
/// legacy AppData (`%APPDATA%\BMZ Player` + `%LOCALAPPDATA%\BMZ Player\{cache,logs}`) into
/// an adjacent `data/` directory before opening any database.
///
/// Files are moved with `rename` when AppData and the installation share a volume, and copied,
/// verified and then deleted otherwise. A progress window appears when the move takes a while.
/// Progress is resumable after interruption, failures are rolled back and recorded so the next
/// startup does not retry, and only an unrecoverable split state aborts startup.
///
/// `show_error_dialogs` is false for CLI subcommands and `--smoke-*` runs: errors are then only
/// returned (and printed by the caller) instead of waiting on a modal message box.
pub fn migrate_installer_appdata_if_needed(show_error_dialogs: bool) -> Result<()> {
    begin_installer_startup(show_error_dialogs).map(drop)
}

fn begin_installer_startup(show_error_dialogs: bool) -> Result<Option<InstallationGuard>> {
    #[cfg(windows)]
    {
        use bmz_updater::manifest::PackageKind;

        let Ok(exe) = std::env::current_exe() else { return Ok(None) };
        let Some(root) = exe.parent() else { return Ok(None) };
        let Ok(Some(manifest)) = bmz_updater::manifest::PackageManifest::read_optional(root) else {
            return Ok(None);
        };
        if manifest.kind != PackageKind::Installer {
            return Ok(None);
        }
        prepare_installation(root, &super::PathOverrides::from_env(), || {
            let Some(appdata) = platform_data_dir() else { return Ok(()) };
            let cache = super::platform_cache_dir();
            let logs = super::platform_logs_dir();
            let mut window = progress_window::ProgressWindow::default();
            let result = migrate_appdata_with(
                root,
                &appdata,
                cache.as_deref(),
                logs.as_deref(),
                &mut window,
                TransferOptions::default(),
            );
            drop(window);
            match result {
                Ok(_) => Ok(()),
                Err(MigrationError::Deferred(error) | MigrationError::Failed(error)) => {
                    crate::stdio::stderr_line(format_args!(
                        "Warning: could not move legacy AppData into adjacent data/: {error:#}; continuing with AppData"
                    ));
                    Ok(())
                }
                Err(MigrationError::Incomplete(error)) => {
                    if show_error_dialogs {
                        progress_window::show_incomplete_migration_error(
                            &root.join(transfer::STAGING_DIR_NAME),
                            &appdata,
                            &error,
                        );
                    }
                    Err(error.context("data migration from legacy AppData is incomplete"))
                }
            }
        })
    }
    #[cfg(not(windows))]
    {
        let _ = show_error_dialogs;
        Ok(None)
    }
}

fn prepare_installation(
    root: &Path,
    overrides: &super::PathOverrides,
    migrate: impl FnOnce() -> Result<()>,
) -> Result<Option<InstallationGuard>> {
    // An explicit, unrelated data directory never needs the shared staging area.
    if let Some(data) = &overrides.data
        && !std::path::absolute(data)?.ancestors().any(|path| {
            super::path_file_name_eq(path, "data")
                && path.parent().is_some_and(|parent| same_path(parent, root))
        })
    {
        return Ok(None);
    }
    let Some(owner) = claim_installation(root)? else { return Ok(None) };
    // A cache or log override disables migration but can still create adjacent data/.
    if overrides.data.is_none() && overrides.cache.is_none() && overrides.logs.is_none() {
        migrate()?;
    } else {
        // A previous owner may have exited immediately before renaming staging/data.
        // Preserve its destination until a normal startup can resume that migration.
        let layout = Layout::new(root);
        ensure!(
            !path_exists(&layout.staging)? || path_exists(&layout.adjacent)?,
            "unfinished migration in {}: restart without data, cache or log overrides to resume",
            layout.staging.display()
        );
    }
    Ok(Some(owner))
}

/// Users of a shared installation have different AppData locks. Serialize
/// staging and first-time creation of data/ using the installation itself.
struct InstallationGuard {
    file: Option<File>,
    #[cfg(windows)]
    path: PathBuf,
}

impl Drop for InstallationGuard {
    fn drop(&mut self) {
        drop(self.file.take());
        #[cfg(windows)]
        remove_idle_lock_file(&self.path);
    }
}

fn claim_installation(root: &Path) -> Result<Option<InstallationGuard>> {
    let layout = Layout::new(root);
    if !path_exists(&layout.staging)?
        && (path_exists(&layout.adjacent)? || !is_writable_install_root(root))
    {
        return Ok(None);
    }
    reject_link(root)?;
    #[cfg(windows)]
    let file = acquire_migration_lock(root, "installation")?;
    #[cfg(not(windows))]
    let file = {
        // Unix tests can lock the directory without creating a file.
        let file = File::open(root)?;
        file.try_lock().context("another startup is using this installation")?;
        file
    };
    Ok(Some(InstallationGuard {
        file: Some(file),
        #[cfg(windows)]
        path: root.join(MIGRATION_LOCK_FILE),
    }))
}

/// Resolve startup `AppPaths`, running automatic legacy AppData migration when applicable,
/// and acquire a shared lock (`.bmz-data-migration.lock`) on the resolved `data_dir`
/// (whether adjacent `data/`, legacy AppData, or an env-overridden directory).
///
/// If another process currently holds an exclusive lock (e.g. an ongoing migration or
/// uninstaller data purge), waits briefly for it to finish and re-resolves `AppPaths` so a
/// newly created adjacent `data/` directory is picked up cleanly. If the shared lock still
/// cannot be acquired, returns `Err` so startup aborts *before* opening any config, log, or DB.
///
/// With `show_error_dialogs`, an unfinished or unrecoverable migration is also shown in a message
/// box. CLI subcommands and `--smoke-*` runs pass false and rely on stderr and the exit code.
pub fn prepare_startup_app_paths(
    restart_paths: Option<AppPaths>,
    show_error_dialogs: bool,
) -> Result<(AppPaths, Option<AppDataUseGuard>)> {
    let result = prepare_startup_app_paths_with(
        restart_paths,
        || begin_installer_startup(show_error_dialogs),
        super::resolve_app_paths,
        SHARED_LOCK_WAIT_TIMEOUT,
    );
    #[cfg(windows)]
    if show_error_dialogs
        && let Err(error) = &result
        && let Some(unfinished) =
            error.chain().find_map(|cause| cause.downcast_ref::<UnfinishedMigration>())
    {
        progress_window::show_unfinished_migration_error(
            unfinished.install_root.as_deref(),
            &unfinished.marker,
        );
    }
    result
}

fn prepare_startup_app_paths_with<T>(
    restart_paths: Option<AppPaths>,
    mut run_migration: impl FnMut() -> Result<T>,
    mut resolve_paths: impl FnMut() -> Result<AppPaths>,
    wait_timeout: Duration,
) -> Result<(AppPaths, Option<AppDataUseGuard>)> {
    let deadline = Instant::now() + wait_timeout;
    if let Some(paths) = restart_paths {
        loop {
            match acquire_data_dir_shared_lock_inner(&paths.data_dir) {
                Ok(guard) => return Ok((paths, Some(guard))),
                Err(LockAcquireError::WouldBlock(error)) => {
                    if Instant::now() >= deadline {
                        return Err(error);
                    }
                    std::thread::sleep(SHARED_LOCK_POLL_INTERVAL);
                }
                Err(LockAcquireError::Other(error)) => return Err(error),
            }
        }
    }

    // Even an empty profile can create data/ here, blocking a concurrent
    // migration's final rename. Keep the installation claim until resolution.
    let _installation = run_migration()?;
    loop {
        let paths = resolve_paths()?;
        match acquire_data_dir_shared_lock_inner(&paths.data_dir) {
            Ok(guard) => {
                // Migration may have finished between resolution and locking, without contention.
                let current = resolve_paths()?;
                if current.data_dir == paths.data_dir {
                    return Ok((current, Some(guard)));
                }
                ensure!(Instant::now() < deadline, "data directory changed during startup");
            }
            Err(LockAcquireError::WouldBlock(error)) => {
                if Instant::now() >= deadline {
                    return Err(error);
                }
                std::thread::sleep(SHARED_LOCK_POLL_INTERVAL);
            }
            Err(LockAcquireError::Other(error)) => return Err(error),
        }
    }
}

enum LockAcquireError {
    WouldBlock(anyhow::Error),
    Other(anyhow::Error),
}

impl From<LockAcquireError> for anyhow::Error {
    fn from(value: LockAcquireError) -> Self {
        match value {
            LockAcquireError::WouldBlock(err) | LockAcquireError::Other(err) => err,
        }
    }
}

/// Acquire a shared lock (`.bmz-data-migration.lock`) on `app_paths.data_dir`.
///
/// Propagates errors instead of swallowing them so callers never open DBs or configs while
/// another process holds an exclusive migration or uninstall-purge lock on that data directory.
pub fn hold_data_dir_shared_lock(app_paths: &AppPaths) -> Result<AppDataUseGuard> {
    acquire_data_dir_shared_lock_inner(&app_paths.data_dir).map_err(Into::into)
}

/// Acquire a shared lock on legacy AppData when `app_paths.data_dir` resolves to it.
///
/// Propagates errors instead of swallowing them so callers never open DBs or configs while
/// another process holds an exclusive AppData migration/cleanup lock.
pub fn hold_appdata_shared_lock_if_using_legacy(
    app_paths: &AppPaths,
) -> Result<Option<AppDataUseGuard>> {
    let appdata = platform_data_dir();
    let Some(appdata) = appdata.as_deref() else {
        return Ok(None);
    };
    if !same_path(&app_paths.data_dir, appdata) {
        return Ok(None);
    }
    acquire_data_dir_shared_lock_inner(&app_paths.data_dir).map(Some).map_err(Into::into)
}

/// 保存先のファイルを書き換えるコマンド（`bmz-player data rebase-paths`）用の排他ロック。
/// 同じ保存先を使う BMZ Player（ウィンドウ・Viewer・動画出力・ほかのコマンド）が動いている間は、
/// 共有ロックがあるので取れない。待たずにエラーを返す。
pub fn lock_data_dir_exclusively(data_dir: &Path) -> Result<AppDataUseGuard> {
    let lock_path = data_dir.join(MIGRATION_LOCK_FILE);
    reject_link(&lock_path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("failed to open data lock {}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => AppDataUseGuard::from_locked_file(data_dir, file),
        Err(TryLockError::WouldBlock) => bail!(
            "BMZ Player is using {}. Close every BMZ Player window and command that uses it, then try again",
            data_dir.display()
        ),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("failed to lock {}", lock_path.display()))
        }
    }
}

#[cfg(test)]
pub(crate) fn acquire_appdata_shared_lock(appdata_dir: &Path) -> Result<AppDataUseGuard> {
    acquire_data_dir_shared_lock_inner(appdata_dir).map_err(Into::into)
}

fn acquire_data_dir_shared_lock_inner(
    data_dir: &Path,
) -> std::result::Result<AppDataUseGuard, LockAcquireError> {
    if !data_dir.exists() {
        std::fs::create_dir_all(data_dir)
            .with_context(|| format!("failed to create data directory {}", data_dir.display()))
            .map_err(LockAcquireError::Other)?;
    }
    if !data_dir.is_dir() {
        return Err(LockAcquireError::Other(anyhow::anyhow!(
            "data path is not a directory: {}",
            data_dir.display()
        )));
    }
    let lock_path = data_dir.join(MIGRATION_LOCK_FILE);
    reject_link(&lock_path).map_err(LockAcquireError::Other)?;
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
    {
        Ok(file) => file,
        #[cfg(windows)]
        Err(error) if matches!(error.raw_os_error(), Some(32 | 33)) => {
            // Transient Windows sharing/lock violation while an uninstaller cleans up an idle lock.
            return Err(LockAcquireError::WouldBlock(anyhow::anyhow!(
                "data directory {} is exclusively locked by another migration or cleanup; please retry after it finishes",
                data_dir.display()
            )));
        }
        Err(error) => {
            return Err(LockAcquireError::Other(
                anyhow::Error::from(error)
                    .context(format!("failed to open data lock {}", lock_path.display())),
            ));
        }
    };
    match file.try_lock_shared() {
        Ok(()) => {
            AppDataUseGuard::from_locked_file(data_dir, file).map_err(LockAcquireError::Other)
        }
        Err(TryLockError::WouldBlock) => Err(LockAcquireError::WouldBlock(anyhow::anyhow!(
            "data directory {} is exclusively locked by another migration or cleanup; please retry after it finishes",
            data_dir.display()
        ))),
        Err(TryLockError::Error(error)) => Err(LockAcquireError::Other(
            anyhow::Error::from(error).context(format!("failed to lock {}", lock_path.display())),
        )),
    }
}

fn acquire_appdata_migration_lock(appdata_dir: &Path) -> Result<File> {
    acquire_migration_lock(appdata_dir, "legacy AppData")
}

fn acquire_migration_lock(directory: &Path, label: &str) -> Result<File> {
    let lock_path = directory.join(MIGRATION_LOCK_FILE);
    reject_link(&lock_path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("failed to open migration lock {}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(SourceInUse(format!(
            "{label} {} is in use by another process or migration",
            directory.display()
        ))
        .into()),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("failed to lock {}", lock_path.display()))
        }
    }
}

#[cfg(test)]
fn migrate_appdata_to_adjacent_data(
    install_root: &Path,
    appdata_dir: &Path,
    legacy_cache_dir: Option<&Path>,
    legacy_logs_dir: Option<&Path>,
) -> Result<bool> {
    migrate_appdata_with(
        install_root,
        appdata_dir,
        legacy_cache_dir,
        legacy_logs_dir,
        &mut (),
        TransferOptions::default(),
    )
    .map(|outcome| outcome == MigrationOutcome::Migrated)
    .map_err(MigrationError::into_inner)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MigrationOutcome {
    /// 移行の対象ではなかった、または前回の失敗が記録されている。
    Skipped,
    Migrated,
}

#[derive(Debug)]
enum MigrationError {
    /// 他のプロセスが使用中などで始められなかった。記録せず、次回の起動でやり直す。
    Deferred(anyhow::Error),
    /// 失敗し、移したデータを元へ戻した。記録し、同じバージョンではやり直さない。
    Failed(anyhow::Error),
    /// 途中で止まり、元へ戻せなかった。データが2か所に分かれているため起動しない。
    /// 次回の起動で続きから再開する。
    Incomplete(anyhow::Error),
}

#[cfg(test)]
impl MigrationError {
    fn into_inner(self) -> anyhow::Error {
        match self {
            Self::Deferred(error) | Self::Failed(error) | Self::Incomplete(error) => error,
        }
    }
}

/// 他のプロセスがAppDataやDBを使っているため、今は移行できないことを表す。
#[derive(Debug)]
struct SourceInUse(String);

impl std::fmt::Display for SourceInUse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SourceInUse {}

fn is_source_in_use(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<SourceInUse>())
}

/// 前回の失敗の記録。同じバージョンでは移行をやり直さない。
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct FailureRecord {
    app_version: String,
    failed_at_unix: u64,
    error: String,
}

fn failure_recorded(appdata_dir: &Path) -> bool {
    let path = appdata_dir.join(FAILURE_RECORD_FILE);
    if reject_link(&path).is_err() {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(&path) else { return false };
    toml::from_str::<FailureRecord>(&text)
        .is_ok_and(|record| record.app_version == env!("CARGO_PKG_VERSION"))
}

fn record_failure(appdata_dir: &Path, error: &anyhow::Error) {
    let record = FailureRecord {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        failed_at_unix: unix_now(),
        error: format!("{error:#}"),
    };
    let path = appdata_dir.join(FAILURE_RECORD_FILE);
    let result = reject_link(&path).and_then(|()| {
        let text = toml::to_string(&record)?;
        std::fs::write(&path, text)?;
        Ok(())
    });
    if let Err(write_error) = result {
        crate::stdio::stderr_line(format_args!(
            "Warning: could not record the failed data migration in {}: {write_error:#}",
            path.display()
        ));
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// 旧AppDataに残す移行中の印。どのインストール先へ、どの移行で移しているかを持つ。
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct MigrationMarker {
    id: String,
    install_root: PathBuf,
    started_at_unix: u64,
}

fn write_marker(appdata_dir: &Path, marker: &MigrationMarker) -> Result<()> {
    let path = appdata_dir.join(MARKER_FILE);
    reject_link(&path)?;
    let tmp = appdata_dir.join(format!("{MARKER_FILE}.tmp"));
    reject_link(&tmp)?;
    {
        let mut file =
            File::create(&tmp).with_context(|| format!("failed to create {}", tmp.display()))?;
        std::io::Write::write_all(&mut file, toml::to_string(marker)?.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, &path).with_context(|| format!("failed to write {}", path.display()))
}

fn read_marker(appdata_dir: &Path) -> Result<Option<MigrationMarker>> {
    let path = appdata_dir.join(MARKER_FILE);
    reject_link(&path)?;
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", path.display()));
        }
    };
    toml::from_str(&text).with_context(|| format!("failed to parse {}", path.display())).map(Some)
}

/// 旧AppDataの移行が途中で止まっていて、そのAppDataを使えないことを表す。
#[derive(Debug)]
pub(crate) struct UnfinishedMigration {
    marker: PathBuf,
    install_root: Option<PathBuf>,
}

impl std::fmt::Display for UnfinishedMigration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.install_root {
            Some(root) => write!(
                f,
                "saved data is being moved into {} and the move has not finished; start BMZ Player from that folder to finish it (marker: {})",
                root.display(),
                self.marker.display()
            ),
            None => write!(
                f,
                "saved data has an unfinished move whose destination cannot be read (marker: {})",
                self.marker.display()
            ),
        }
    }
}

impl std::error::Error for UnfinishedMigration {}

/// `data_dir`に移行中の印があり、その移行がまだ終わっていなければ返す。
///
/// 印が指すインストール先に作業用ディレクトリが無ければ、切り替えか巻き戻しは終わっており、
/// 印だけが残っている。インストール先を確かめられない場合（外付けドライブを外したなど）は、
/// データが残っているかもしれないので終わっていないものとみなす。
fn unfinished_migration(data_dir: &Path) -> Option<UnfinishedMigration> {
    let marker_path = data_dir.join(MARKER_FILE);
    match std::fs::symlink_metadata(&marker_path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        _ => {}
    }
    let unfinished = |install_root: Option<PathBuf>| {
        Some(UnfinishedMigration { marker: marker_path.clone(), install_root })
    };
    let marker = match read_marker(data_dir) {
        Ok(Some(marker)) => marker,
        Ok(None) => return None,
        Err(_) => return unfinished(None),
    };
    let layout = Layout::new(&marker.install_root);
    match std::fs::symlink_metadata(&marker.install_root) {
        Ok(meta) if meta.is_dir() => {}
        _ => return unfinished(Some(marker.install_root)),
    }
    match std::fs::symlink_metadata(&layout.staging) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Ok(_) if staging_is_leftover(&layout) => None,
        _ => unfinished(Some(marker.install_root)),
    }
}

/// 移行の本体。進捗は`sink`へ送る。
///
/// 1. 旧AppDataに移行中の印を書き、他のインストールやCLIが途中のAppDataを使わないようにする。
/// 2. 設定・`library.db`・`profile.toml`・`collection.db`は、パスを付け替えた複製を
///    ステージングに作る。元は切り替えが終わるまで残す。
/// 3. それ以外は移動元から`<install>/.bmz-data-migration/data`へ移す。同じドライブなら
///    `rename`、できなければコピーして大きさを確かめてから元を消す。
/// 4. ステージングに移行IDを書いて`data`へ`rename`し、残った元の設定・DBと印を消す。
///
/// 段階は`.bmz-data-migration/state.toml`に記録する。途中で止まった場合は次回の起動で
/// 続きから再開し、失敗した場合は移した物を元へ戻してから失敗を記録する。
fn migrate_appdata_with(
    install_root: &Path,
    appdata_dir: &Path,
    legacy_cache_dir: Option<&Path>,
    legacy_logs_dir: Option<&Path>,
    sink: &mut dyn ProgressSink,
    options: TransferOptions,
) -> std::result::Result<MigrationOutcome, MigrationError> {
    reject_link(install_root).map_err(MigrationError::Failed)?;
    let layout = Layout::new(install_root);
    reject_link(&layout.staging).map_err(MigrationError::Incomplete)?;
    if path_exists(&layout.staging).map_err(MigrationError::Incomplete)? {
        if staging_is_leftover(&layout) {
            remove_leftover_staging(&layout, appdata_dir, options)?;
        }
        // ロックを取って確かめる間に状態が書かれていた（別の起動が始めた）物は消していない。
        // 新しい移行は始めず、続きから扱う。
        if path_exists(&layout.staging).map_err(MigrationError::Incomplete)? {
            return resume_migration(&layout, appdata_dir, sink, options);
        }
    }

    reject_link(&layout.adjacent).map_err(MigrationError::Failed)?;
    if path_exists(&layout.adjacent).map_err(MigrationError::Failed)? {
        // 既にあるexe横の`data`は上書きも統合もしない。
        return Ok(MigrationOutcome::Skipped);
    }
    if !path_exists(appdata_dir).map_err(MigrationError::Failed)? {
        return Ok(MigrationOutcome::Skipped);
    }
    reject_link(appdata_dir).map_err(MigrationError::Failed)?;
    if !has_existing_user_data(appdata_dir) || !is_writable_install_root(install_root) {
        return Ok(MigrationOutcome::Skipped);
    }
    if failure_recorded(appdata_dir) {
        return Ok(MigrationOutcome::Skipped);
    }

    let lock = acquire_appdata_migration_lock(appdata_dir).map_err(MigrationError::Deferred)?;

    // 別のインストールが移行の途中なら手を付けない。起動はAppDataの共有ロックを取った後の
    // 確認で止まる。印だけが残っている場合は、ロックを持っている今のうちに消す。
    if let Some(unfinished) = unfinished_migration(appdata_dir) {
        return Err(MigrationError::Deferred(unfinished.into()));
    }
    remove_file_if_exists(&appdata_dir.join(MARKER_FILE)).map_err(MigrationError::Failed)?;

    let mut state = MigrationState::new(
        appdata_dir,
        auxiliary_source(appdata_dir, legacy_cache_dir, "cache").map_err(MigrationError::Failed)?,
        auxiliary_source(appdata_dir, legacy_logs_dir, "logs").map_err(MigrationError::Failed)?,
    );

    // 大きなデータを動かす前に、リンク・特殊ファイル・使用中のDBを調べる。
    let scan = match preflight(&layout, &state) {
        Ok(scan) => scan,
        Err(error) => return Err(classify_and_record(appdata_dir, error)),
    };

    // 作業用ディレクトリは、この起動が作れたときだけ後で消す。既にあるのは、同じインストール先を
    // 別のユーザーの起動などが使い始めた物なので、消さずに次回へ回す。
    if let Some(hook) = options.before_create_staging {
        hook(&layout, appdata_dir);
    }
    if let Err(error) = std::fs::create_dir(&layout.staging) {
        let exists = error.kind() == std::io::ErrorKind::AlreadyExists;
        let error = anyhow::Error::from(error)
            .context(format!("failed to create {}", layout.staging.display()));
        return Err(if exists {
            MigrationError::Deferred(error)
        } else {
            classify_and_record(appdata_dir, error)
        });
    }
    let prepared = std::fs::create_dir(&layout.staging_data)
        .with_context(|| format!("failed to create {}", layout.staging_data.display()))
        .and_then(|()| layout.write_state(&state))
        .and_then(|()| write_marker(appdata_dir, &marker_for(&layout, &state)))
        // 設定・DBの複製はまだ何も移していない段階で作る。失敗しても作業用ディレクトリを消すだけで済む。
        .and_then(|()| prepare_snapshots(&layout, &mut state, sink));
    if let Err(error) = prepared {
        return Err(match discard_new_staging(&layout, &state) {
            Ok(()) => classify_and_record(appdata_dir, error),
            // 作業用ディレクトリと印を残し、次回の起動で続きから扱う。
            Err(cleanup_error) => MigrationError::Incomplete(error.context(format!(
                "could not remove the unfinished migration in {}: {cleanup_error:#}",
                layout.staging.display()
            ))),
        });
    }

    run_moves_and_commit(&layout, state, Some(scan), sink, options, lock)
}

/// この起動が作り、まだ何も移していない作業用ディレクトリを消す。印は作業用ディレクトリを
/// 消せたときだけ消し、消せなければ両方を残す。
fn discard_new_staging(layout: &Layout, state: &MigrationState) -> Result<()> {
    std::fs::remove_dir_all(&layout.staging)
        .with_context(|| format!("failed to remove {}", layout.staging.display()))?;
    remove_own_marker(state)
}

/// 状態の記録もファイルも無い作業用ディレクトリか。状態を書く前、または切り替え後に
/// 作業用ディレクトリを消す途中で止まった跡で、移したデータは入っていない。
fn staging_is_leftover(layout: &Layout) -> bool {
    !layout.staging.join("state.toml").exists()
        && transfer::count_files(&layout.staging).is_ok_and(|count| count == 0)
}

/// 空の作業用ディレクトリを消す。ロックを取ってから確かめ直し、その間に状態が書かれていれば
/// 消さずに残す。呼び出し側は、残っていれば続きから扱う。
fn remove_leftover_staging(
    layout: &Layout,
    appdata_dir: &Path,
    options: TransferOptions,
) -> std::result::Result<(), MigrationError> {
    // 同じインストールの別の起動が作り始めた物を消さないよう、AppDataのロックを取ってから消す。
    let lock = if path_exists(appdata_dir).map_err(MigrationError::Incomplete)? {
        Some(acquire_appdata_migration_lock(appdata_dir).map_err(MigrationError::Deferred)?)
    } else {
        None
    };
    if let Some(hook) = options.after_leftover_staging_lock {
        hook(layout, appdata_dir);
    }
    if staging_is_leftover(layout) {
        std::fs::remove_dir_all(&layout.staging)
            .with_context(|| format!("failed to remove {}", layout.staging.display()))
            .map_err(MigrationError::Incomplete)?;
    }
    drop(lock);
    Ok(())
}

fn marker_for(layout: &Layout, state: &MigrationState) -> MigrationMarker {
    MigrationMarker {
        id: state.id.clone(),
        install_root: layout.install_root.clone(),
        started_at_unix: unix_now(),
    }
}

/// `%LOCALAPPDATA%\BMZ Player\cache`など、AppDataの外にある移動元を決める。
/// 無ければAppData内の同名ディレクトリがAppDataと一緒に移る。
fn auxiliary_source(
    appdata_dir: &Path,
    legacy_dir: Option<&Path>,
    name: &str,
) -> Result<Option<PathBuf>> {
    let Some(dir) = legacy_dir else { return Ok(None) };
    if same_path(dir, &appdata_dir.join(name)) {
        return Ok(None);
    }
    reject_link(dir)?;
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => Ok(Some(dir.to_path_buf())),
        Ok(_) => bail!("legacy {name} path is not a directory: {}", dir.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("failed to inspect {}", dir.display())),
    }
}

fn classify_and_record(appdata_dir: &Path, error: anyhow::Error) -> MigrationError {
    if is_source_in_use(&error) {
        MigrationError::Deferred(error)
    } else {
        record_failure(appdata_dir, &error);
        MigrationError::Failed(error)
    }
}

fn preflight(layout: &Layout, state: &MigrationState) -> Result<Scan> {
    let scan = scan_roots(&layout.roots(state), true)?;
    // 移すDBと付随ファイルを他のプロセスが開いていないことを確かめる。
    // 設定・DBの複製を作る物は`snapshot_sqlite_database`が同じ確認をする。
    for db in &scan.sqlite_databases {
        probe_unopened_sqlite_files(db)?;
    }
    Ok(scan)
}

fn resume_migration(
    layout: &Layout,
    appdata_dir: &Path,
    sink: &mut dyn ProgressSink,
    options: TransferOptions,
) -> std::result::Result<MigrationOutcome, MigrationError> {
    let mut state = layout.read_state().map_err(MigrationError::Incomplete)?;
    if !same_path(&state.appdata, appdata_dir) {
        return Err(MigrationError::Incomplete(anyhow::anyhow!(
            "unfinished data migration in {} belongs to {}, not {}",
            layout.staging.display(),
            state.appdata.display(),
            appdata_dir.display()
        )));
    }
    // 別のプロセスが移行中なら待たせる。保存先の共有ロックが取れるまで起動は進まない。
    std::fs::create_dir_all(appdata_dir)
        .with_context(|| format!("failed to create {}", appdata_dir.display()))
        .map_err(MigrationError::Incomplete)?;
    let lock = match acquire_appdata_migration_lock(appdata_dir) {
        Ok(lock) => lock,
        Err(error) if is_source_in_use(&error) => return Err(MigrationError::Deferred(error)),
        Err(error) => return Err(MigrationError::Incomplete(error)),
    };

    // 旧AppDataの印がこの移行の物であることを確かめる。印は移動を始める前に書くので、
    // 無ければ書き直す。別の移行の印なら、どちらのデータも消さずに止める。
    match read_marker(appdata_dir) {
        Ok(Some(marker)) if marker.id == state.id => {}
        Ok(Some(marker)) => {
            return Err(MigrationError::Incomplete(anyhow::anyhow!(
                "{} belongs to another data migration ({} into {}); nothing was deleted",
                appdata_dir.join(MARKER_FILE).display(),
                marker.id,
                marker.install_root.display()
            )));
        }
        Ok(None) if state.phase == Phase::Moving => {
            write_marker(appdata_dir, &marker_for(layout, &state))
                .map_err(MigrationError::Incomplete)?;
        }
        Ok(None) => {}
        Err(error) => return Err(MigrationError::Incomplete(error)),
    }

    // A sync may have renamed a source while a partial copy was in staging.
    // Preserve that copy outside both live trees before moving or rolling back.
    if state.phase != Phase::Committing {
        snapshot::rescue_unpaired_copies(layout, &state).map_err(MigrationError::Incomplete)?;
    }
    match state.phase {
        Phase::Committing => finish_commit(layout, &state, lock, options),
        Phase::RollingBack => {
            let error =
                anyhow::anyhow!("a previous data migration was interrupted while rolling back");
            match rollback(layout, state, sink) {
                Ok(()) => {
                    record_failure(appdata_dir, &error);
                    Err(MigrationError::Failed(error))
                }
                Err(rollback_error) => {
                    Err(MigrationError::Incomplete(rollback_error.context(error.to_string())))
                }
            }
        }
        Phase::Moving => {
            // 元の設定・DBは移動元に残っているので、複製は作り直す。
            let prepared = preflight(layout, &state).and_then(|scan| {
                prepare_snapshots(layout, &mut state, sink)?;
                Ok(scan)
            });
            match prepared {
                Ok(scan) => run_moves_and_commit(layout, state, Some(scan), sink, options, lock),
                Err(error) => roll_back_after_error(layout, state, sink, error),
            }
        }
    }
}

fn run_moves_and_commit(
    layout: &Layout,
    mut state: MigrationState,
    scan: Option<Scan>,
    sink: &mut dyn ProgressSink,
    options: TransferOptions,
    lock: File,
) -> std::result::Result<MigrationOutcome, MigrationError> {
    let moved = (|| -> Result<()> {
        let scan = match scan {
            Some(scan) => scan,
            None => scan_roots(&layout.roots(&state), false)?,
        };
        let mut mover = Mover::new(sink, scan, Direction::Forward, options);
        for root in layout.roots(&state) {
            mover.move_root(&root)?;
        }
        Ok(())
    })();
    if let Err(error) = moved {
        if options.fail_after_files.is_some() && options.simulate_interruption {
            // テスト用: 電源断などで止まった状態を作る。
            return Err(MigrationError::Incomplete(error));
        }
        return roll_back_after_error(layout, state, sink, error);
    }

    // `data`がこの移行で切り替えた物だと後で確かめられるよう、移行IDを書いてから切り替える。
    let switched = std::fs::write(layout.staging_data.join(MIGRATION_ID_FILE), &state.id)
        .with_context(|| {
            format!("failed to write migration id into {}", layout.staging_data.display())
        })
        .and_then(|()| {
            state.phase = Phase::Committing;
            layout.write_state(&state)
        })
        .and_then(|()| {
            if options.interrupt_before_switch {
                bail!("injected interruption before switching to data/");
            }
            std::fs::rename(&layout.staging_data, &layout.adjacent).with_context(|| {
                format!(
                    "failed to move {} to {}",
                    layout.staging_data.display(),
                    layout.adjacent.display()
                )
            })
        });
    if let Err(error) = switched {
        if options.interrupt_before_switch {
            return Err(MigrationError::Incomplete(error));
        }
        state.phase = Phase::Moving;
        return roll_back_after_error(layout, state, sink, error);
    }
    finish_commit(layout, &state, lock, options)
}

fn roll_back_after_error(
    layout: &Layout,
    state: MigrationState,
    sink: &mut dyn ProgressSink,
    error: anyhow::Error,
) -> std::result::Result<MigrationOutcome, MigrationError> {
    let appdata = state.appdata.clone();
    match rollback(layout, state, sink) {
        Ok(()) => Err(classify_and_record(&appdata, error)),
        Err(rollback_error) => Err(MigrationError::Incomplete(error.context(format!(
            "could not move migrated data back to the legacy AppData: {rollback_error:#}"
        )))),
    }
}

/// ステージングへ移した物を移動元へ戻し、ステージングと移行中の印を消す。
fn rollback(layout: &Layout, mut state: MigrationState, sink: &mut dyn ProgressSink) -> Result<()> {
    state.phase = Phase::RollingBack;
    layout.write_state(&state)?;
    remove_file_if_exists(&layout.staging_data.join(MIGRATION_ID_FILE))?;
    let roots = layout.rollback_roots(&state);
    let scan = scan_roots(&roots, false)?;
    let mut mover = Mover::new(sink, scan, Direction::Rollback, TransferOptions::default());
    for root in &roots {
        mover.move_root(root)?;
    }
    if path_exists(&layout.staging_data)? {
        let remaining = count_files(&layout.staging_data)?;
        ensure!(
            remaining == 0,
            "{remaining} files remain in {} after rolling back",
            layout.staging_data.display()
        );
    }
    std::fs::remove_dir_all(&layout.staging)
        .with_context(|| format!("failed to remove {}", layout.staging.display()))?;
    // 作業用ディレクトリが無くなった時点で、印は残っていても使われない。消せなくても続ける。
    let _ = remove_own_marker(&state);
    Ok(())
}

/// この移行の印を消す。作業用ディレクトリを消した後にだけ呼ぶ。
///
/// 移行中はAppDataの排他ロックを持ち、他の移行は印を書けないので、読めない印もこの移行の物として消す。
fn remove_own_marker(state: &MigrationState) -> Result<()> {
    let own = match read_marker(&state.appdata) {
        Ok(Some(marker)) => marker.id == state.id,
        Ok(None) => return Ok(()),
        Err(_) => true,
    };
    if own {
        remove_file_if_exists(&state.appdata.join(MARKER_FILE))?;
    }
    Ok(())
}

/// `data`への切り替えを終え、後片付けをする。
///
/// `data`とステージングの`data`が両方あるとき、または`data`がこの移行で切り替えた物だと
/// 確かめられないときは、別の`data`が作られたとみなし、何も消さずに止める。
fn finish_commit(
    layout: &Layout,
    state: &MigrationState,
    lock: File,
    options: TransferOptions,
) -> std::result::Result<MigrationOutcome, MigrationError> {
    let staged = path_exists(&layout.staging_data).map_err(MigrationError::Incomplete)?;
    let adjacent = path_exists(&layout.adjacent).map_err(MigrationError::Incomplete)?;
    match (staged, adjacent) {
        (true, true) => {
            return Err(MigrationError::Incomplete(anyhow::anyhow!(
                "both {} and {} exist; nothing was deleted",
                layout.staging_data.display(),
                layout.adjacent.display()
            )));
        }
        (true, false) => {
            std::fs::rename(&layout.staging_data, &layout.adjacent)
                .with_context(|| {
                    format!(
                        "failed to move {} to {}",
                        layout.staging_data.display(),
                        layout.adjacent.display()
                    )
                })
                .map_err(MigrationError::Incomplete)?;
        }
        (false, true) => {
            let id_path = layout.adjacent.join(MIGRATION_ID_FILE);
            let switched_id = reject_link(&id_path)
                .and_then(|()| Ok(std::fs::read_to_string(&id_path)?))
                .unwrap_or_default();
            if switched_id.trim() != state.id {
                return Err(MigrationError::Incomplete(anyhow::anyhow!(
                    "{} was not created by data migration {}; nothing was deleted",
                    layout.adjacent.display(),
                    state.id
                )));
            }
        }
        (false, false) => {
            return Err(MigrationError::Incomplete(anyhow::anyhow!(
                "neither {} nor {} exists",
                layout.staging_data.display(),
                layout.adjacent.display()
            )));
        }
    }
    // 後片付けが終わるまで印を残し、他のインストールに旧AppDataを使わせない。印を消すのは
    // 作業用ディレクトリを消した後にする。先に消すと、再開した後片付けが他のインストールが
    // 新しく作った設定・DBまで消してしまう。
    let cleaned = (|| -> Result<()> {
        remove_snapshot_sources(state, &layout.adjacent)?;
        if options.fail_cleanup {
            bail!("injected failure while cleaning up after switching to data/");
        }
        std::fs::remove_dir_all(&layout.staging)
            .with_context(|| format!("failed to remove {}", layout.staging.display()))?;
        remove_own_marker(state)?;
        Ok(())
    })();
    drop(lock);
    if let Err(error) = cleaned {
        crate::stdio::stderr_line(format_args!(
            "Warning: data migration finished, but legacy files could not be removed: {error:#}"
        ));
        return Ok(MigrationOutcome::Migrated);
    }
    // 作業用ディレクトリを消した後なので、移行IDは不要。残っても害はない。
    let _ = std::fs::remove_file(layout.adjacent.join(MIGRATION_ID_FILE));
    remove_empty_legacy_dirs(state);
    Ok(MigrationOutcome::Migrated)
}

fn remove_file_if_exists(path: &Path) -> Result<()> {
    reject_link(path)?;
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("failed to remove {}", path.display())),
    }
}

// A previous copy may have stopped before clearing the read-only attribute.
// Only the staging tree contains disposable snapshots, never the source.
fn remove_staged_snapshot(path: &Path) -> Result<()> {
    reject_link(path)?;
    #[cfg(windows)]
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.is_file()
        && meta.permissions().readonly()
        && super::file_link_count(path)? == 1
    {
        make_copy_writable(path)?;
    }
    remove_file_if_exists(path)
}

/// SQLiteの本体が同一でも、WALだけに新しい書き込みがある場合がある。
fn sqlite_sources(db: &Path) -> Result<Vec<PathBuf>> {
    let mut sources = vec![db.to_owned()];
    for suffix in SQLITE_COMPANION_SUFFIXES {
        let companion = sqlite_companion_path(db, suffix);
        reject_link(&companion)?;
        if path_exists(&companion)? {
            sources.push(companion);
        }
    }
    Ok(sources)
}

/// 中断中に旧版や同期ソフトが保存したファイルを消さない。記録上のパスは照合にだけ使う。
fn remove_unchanged_source(state: &MigrationState, path: &Path) -> Result<()> {
    remove_unchanged_source_with(state, path, None, || {})
}

fn remove_unchanged_source_with(
    state: &MigrationState,
    path: &Path,
    published: Option<&snapshot::PublishedCopy>,
    after_verification: impl FnOnce(),
) -> Result<()> {
    reject_link(path)?;
    if !path_exists(path)? {
        return Ok(());
    }
    if !snapshot::remove_verified(state, path, published, after_verification)? {
        crate::stdio::stderr_line(format_args!(
            "Warning: kept new, changed or read-only legacy data at {}",
            path.display()
        ));
    }
    Ok(())
}

/// 複製を作った元の設定・DBを消す。`data`へ切り替えた後にだけ呼ぶ。
fn remove_snapshot_sources(state: &MigrationState, destination: &Path) -> Result<()> {
    let appdata_dir = &state.appdata;
    if !path_exists(appdata_dir)? {
        return Ok(());
    }
    let remove = |path: &Path| -> Result<()> {
        if !path_exists(path)? {
            return Ok(());
        }
        // Keep the verified destination open until Windows has marked all
        // matching sources for deletion. Never rely on the migration ID alone.
        let guard = match snapshot::lock_published_copy(state, destination, path) {
            Ok(Some(file)) => file,
            Ok(None) => {
                crate::stdio::stderr_line(format_args!(
                    "Warning: kept {} because its migrated copy was missing, changed or unverified",
                    path.display()
                ));
                return Ok(());
            }
            Err(error) => {
                crate::stdio::stderr_line(format_args!(
                    "Warning: kept {} because its migrated copy could not be checked: {error:#}",
                    path.display()
                ));
                return Ok(());
            }
        };
        remove_unchanged_source_with(state, path, Some(&guard), || {})
    };
    remove(&appdata_dir.join("config.toml"))?;
    remove(&appdata_dir.join("library.db"))?;
    remove_unchanged_source(state, &appdata_dir.join(FAILURE_RECORD_FILE))?;
    let profiles_dir = appdata_dir.join("profiles");
    reject_link(&profiles_dir)?;
    if profiles_dir.is_dir() {
        for entry in std::fs::read_dir(&profiles_dir)? {
            let entry = entry?;
            let profile_dir = entry.path();
            reject_link(&profile_dir)?;
            if !profile_dir.is_dir() {
                continue;
            }
            remove(&profile_dir.join("profile.toml"))?;
            remove(&profile_dir.join("collection.db"))?;
            let _ = std::fs::remove_dir(&profile_dir);
        }
        let _ = std::fs::remove_dir(&profiles_dir);
    }
    Ok(())
}

/// 空になった旧AppDataとLocalAppDataのディレクトリを消す。中身が残っていれば何もしない。
fn remove_empty_legacy_dirs(state: &MigrationState) {
    let appdata = &state.appdata;
    if let Ok(mut entries) = std::fs::read_dir(appdata) {
        let only_lock = entries.next().is_some_and(|entry| {
            entry.is_ok_and(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(MIGRATION_LOCK_FILE))
            })
        }) && entries.next().is_none();
        if only_lock {
            remove_idle_lock_file(&appdata.join(MIGRATION_LOCK_FILE));
        }
        let _ = std::fs::remove_dir(appdata);
    }
    for dir in [&state.cache_source, &state.logs_source].into_iter().flatten() {
        let _ = std::fs::remove_dir(dir);
        if let Some(parent) = dir.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}

/// 誰も開いていないロックファイルだけを消す。Windowsでは排他で開いたハンドルから消し、
/// 消す直前に他のプロセスが開いてロックが分かれることを防ぐ。
fn remove_idle_lock_file(path: &Path) {
    #[cfg(windows)]
    bmz_updater::installer::remove_unused_lock_file_windows(path);
    #[cfg(not(windows))]
    {
        let _ = std::fs::remove_file(path);
    }
}

/// パスを付け替える設定・DBの複製をステージングに作る。元は移動元に残す。
fn prepare_snapshots(
    layout: &Layout,
    state: &mut MigrationState,
    sink: &mut dyn ProgressSink,
) -> Result<()> {
    sink.update(ProgressUpdate {
        stage: ProgressStage::Preparing,
        done_bytes: 0,
        total_bytes: 0,
        done_files: 0,
        total_files: 0,
    });
    let appdata = &state.appdata;
    let staging = &layout.staging_data;
    snapshot::discard_interrupted_copy(&layout.staging)?;
    // Movingから再開したときは複製を作り直す。Committingへの切り替えと一緒に記録する。
    let hashes = &mut state.snapshot_hashes;
    hashes.clear();
    let destinations = &mut state.destination_hashes;
    destinations.clear();
    let failure = appdata.join(FAILURE_RECORD_FILE);
    reject_link(&failure)?;
    if failure.is_file() {
        hashes.insert(FAILURE_RECORD_FILE.into(), hash_file(&failure)?);
    }
    let destination = AppPaths::from_dirs(
        layout.install_root.join("resources"),
        layout.adjacent.clone(),
        layout.adjacent.join("cache"),
        layout.adjacent.join("logs"),
    );
    let rebaser = PathRebaser::new(appdata, &layout.adjacent, SkinRefs::DataRelative)
        .with_skin_paths(&destination)?;
    // 移行先は新しい複製なので、何を書き換えたかは記録しない。
    let mut report = RebaseReport::default();

    let config_toml = appdata.join("config.toml");
    reject_link(&config_toml)?;
    if config_toml.is_file() {
        let dst = staging.join("config.toml");
        hashes.insert("config.toml".into(), copy_small_file(&config_toml, &dst)?);
        rebase_config_toml(&dst, &rebaser, &mut report, true)?;
        destinations.insert("config.toml".into(), hash_file(&dst)?);
    }

    let library_db = appdata.join("library.db");
    reject_link(&library_db)?;
    if library_db.is_file() {
        let dst = staging.join("library.db");
        hashes.extend(snapshot_sqlite_database(appdata, &library_db, &dst, &layout.staging)?);
        rebase_library_db(&dst, &rebaser, &mut report, true)?;
        destinations.insert("library.db".into(), hash_file(&dst)?);
    }

    let profiles_dir = appdata.join("profiles");
    reject_link(&profiles_dir)?;
    if profiles_dir.is_dir() {
        for entry in std::fs::read_dir(&profiles_dir)? {
            let entry = entry?;
            let profile_dir = entry.path();
            reject_link(&profile_dir)?;
            if !profile_dir.is_dir() {
                continue;
            }
            let staged_profile = staging.join("profiles").join(entry.file_name());
            let profile_toml = profile_dir.join("profile.toml");
            reject_link(&profile_toml)?;
            if profile_toml.is_file() {
                let dst = staged_profile.join("profile.toml");
                let hash = copy_small_file(&profile_toml, &dst)?;
                hashes.insert(profile_toml.strip_prefix(appdata)?.to_owned(), hash);
                rebase_profile_toml(&dst, &rebaser, &mut report, true)?;
                destinations
                    .insert(profile_toml.strip_prefix(appdata)?.to_owned(), hash_file(&dst)?);
            }
            let collection_db = profile_dir.join("collection.db");
            reject_link(&collection_db)?;
            if collection_db.is_file() {
                let dst = staged_profile.join("collection.db");
                hashes.extend(snapshot_sqlite_database(
                    appdata,
                    &collection_db,
                    &dst,
                    &layout.staging,
                )?);
                rebase_collection_db(&dst, &rebaser, &mut report, true)?;
                destinations
                    .insert(collection_db.strip_prefix(appdata)?.to_owned(), hash_file(&dst)?);
            }
        }
    }
    Ok(())
}

/// パスを付け替える設定ファイルを複製する。Windowsの`copy`は読み取り専用の属性も引き継ぐため、
/// 付け替えで書き込めるよう、複製側だけ属性を外す。元のファイルは変えない。
fn copy_small_file(src: &Path, dst: &Path) -> Result<String> {
    copy_small_file_with(src, dst, |src, dst| std::fs::copy(src, dst))
}

fn copy_small_file_with(
    src: &Path,
    dst: &Path,
    copy: impl FnOnce(&Path, &Path) -> std::io::Result<u64>,
) -> Result<String> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // The Windows byte count is derived from progress notifications, which
    // some implementations omit. Verify the contents before rebasing paths.
    let expected = hash_file(src)?;
    remove_staged_snapshot(dst)?;
    copy(src, dst)
        .with_context(|| format!("failed to copy {} to {}", src.display(), dst.display()))?;
    ensure!(hash_file(dst)? == expected, "copied settings differ from {}", src.display());
    make_copy_writable(dst)?;
    Ok(expected)
}

fn make_copy_writable(dst: &Path) -> Result<()> {
    let mut permissions = std::fs::metadata(dst)?.permissions();
    if permissions.readonly() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() | 0o200);
        }
        #[cfg(not(unix))]
        {
            // Windowsでは読み取り専用の属性を外すだけで、他のユーザーへの権限は変わらない。
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
        }
        std::fs::set_permissions(dst, permissions)
            .with_context(|| format!("failed to make {} writable", dst.display()))?;
    }
    Ok(())
}

/// On Windows, verify no other process (including older BMZ versions unaware of
/// `.bmz-data-migration.lock`) currently holds an open handle to the SQLite DB or its WAL/SHM.
fn probe_unopened_sqlite_files(db_path: &Path) -> Result<()> {
    reject_link(db_path)?;
    open_sqlite_source(db_path)?;
    for suffix in SQLITE_COMPANION_SUFFIXES {
        let companion = sqlite_companion_path(db_path, suffix);
        if companion.try_exists()? {
            reject_link(&companion)?;
            open_sqlite_source(&companion)?;
        }
    }
    Ok(())
}

/// 他のプロセスが開いていないことを、共有を許さずに開けるかで確かめる。
///
/// 読み取りだけで開くので、読み取り専用の属性があっても使用中とはみなさない。共有違反・ロック違反
/// だけを使用中として次回へ回し、それ以外のエラーは移行の失敗として扱う。
#[cfg(windows)]
fn open_sqlite_source(path: &Path) -> Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    match OpenOptions::new()
        .read(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => {
            let meta = file.metadata()?;
            ensure!(
                meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                "not a regular SQLite file: {}",
                path.display()
            );
            Ok(file)
        }
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(code) if code == ERROR_SHARING_VIOLATION as i32
                    || code == ERROR_LOCK_VIOLATION as i32
            ) =>
        {
            Err(SourceInUse(format!(
                "SQLite file {} is currently open in another process: {error}",
                path.display()
            ))
            .into())
        }
        Err(error) => Err(error)
            .with_context(|| format!("failed to check whether {} is open", path.display())),
    }
}

#[cfg(not(windows))]
fn open_sqlite_source(path: &Path) -> Result<File> {
    Ok(File::open(path)?)
}

fn snapshot_sqlite_database(
    appdata: &Path,
    src: &Path,
    dst: &Path,
    staging: &Path,
) -> Result<Vec<(PathBuf, String)>> {
    // Automatic migration runs only on Windows. On other platforms the
    // active-writer tests use SQLite to simulate a sharing violation.
    #[cfg(all(test, not(windows)))]
    if sqlite_companion_path(src, "-shm").try_exists()? {
        let conn = Connection::open_with_flags(src, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.pragma_update(None, "busy_timeout", 0)?;
        conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        if let Err(error) = conn.execute_batch("BEGIN IMMEDIATE; ROLLBACK;") {
            if matches!(
                error.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
            ) {
                return Err(SourceInUse(format!(
                    "SQLite database {} is locked: {error}",
                    src.display()
                ))
                .into());
            }
            return Err(error.into());
        }
    }
    snapshot::sqlite_database(appdata, src, dst, staging, || {})
}

#[cfg(test)]
mod tests {
    use super::super::normalize_library_path;
    use super::*;

    fn temporary_path_root(label: &str) -> (tempfile::TempDir, PathBuf) {
        let temp = crate::test_dir::canonical_tempdir(&format!("bmz-player-migration-{label}-"));
        let root = temp.path().join("root");
        (temp, root)
    }

    fn create_wal_sqlite_db(path: &Path, table: &str, rows: &[(&str, &str)]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let conn = Connection::open(path).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        // Keep WAL frames uncheckpointed by opening a second read snapshot before closing writer.
        conn.execute_batch(&format!("CREATE TABLE {table} (k TEXT PRIMARY KEY, v TEXT NOT NULL);"))
            .unwrap();
        for (k, v) in rows {
            conn.execute(&format!("INSERT INTO {table} (k, v) VALUES (?1, ?2)"), [k, v]).unwrap();
        }
        // Leave an uncheckpointed WAL transaction by disabling autocheckpoint and writing while
        // a second connection holds a snapshot, then closing both cleanly without TRUNCATE.
        conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        let reader = Connection::open(path).unwrap();
        reader.execute_batch("BEGIN DEFERRED;").unwrap();
        let _: i64 =
            reader.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap();
        conn.execute(&format!("INSERT INTO {table} (k, v) VALUES ('wal_only', 'from_wal')"), [])
            .unwrap();
        // Drop writer first while reader blocks auto-checkpoint, then drop reader.
        drop(conn);
        drop(reader);
    }

    #[test]
    fn migrate_appdata_snapshots_rebased_sqlite_and_moves_everything_else() {
        let (_temp, root) = temporary_path_root("sqlite-wal");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        let local_cache = root.join("local/cache");
        let local_logs = root.join("local/logs");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(appdata.join("profiles/default")).unwrap();
        std::fs::create_dir_all(&local_cache).unwrap();
        std::fs::create_dir_all(&local_logs).unwrap();

        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();
        create_wal_sqlite_db(&appdata.join("library.db"), "items", &[("a", "1"), ("b", "2")]);
        create_wal_sqlite_db(
            &appdata.join("profiles/default/score.db"),
            "scores",
            &[("chart1", "9999")],
        );
        std::fs::write(local_cache.join("cached.bin"), b"cache-data").unwrap();
        std::fs::write(local_logs.join("bmz.log"), b"log-line\n").unwrap();

        let migrated = migrate_appdata_to_adjacent_data(
            &install_root,
            &appdata,
            Some(&local_cache),
            Some(&local_logs),
        )
        .unwrap();
        assert!(migrated);

        // Migrated SQLite DBs must include WAL rows and have no copied -wal/-shm files.
        let lib_dst = install_root.join("data/library.db");
        assert!(lib_dst.is_file());
        assert!(!sqlite_companion_path(&lib_dst, "-wal").exists());
        assert!(!sqlite_companion_path(&lib_dst, "-shm").exists());
        let lib_conn =
            Connection::open_with_flags(&lib_dst, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let wal_val: String = lib_conn
            .query_row("SELECT v FROM items WHERE k = 'wal_only'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(wal_val, "from_wal");
        let count: i64 =
            lib_conn.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 3);
        drop(lib_conn);

        let score_dst = install_root.join("data/profiles/default/score.db");
        let score_conn =
            Connection::open_with_flags(&score_dst, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let score_val: String = score_conn
            .query_row("SELECT v FROM scores WHERE k = 'wal_only'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(score_val, "from_wal");
        drop(score_conn);

        assert!(!install_root.join("data").join(MIGRATION_LOCK_FILE).exists());
        assert_eq!(
            std::fs::read(install_root.join("data/cache/cached.bin")).unwrap(),
            b"cache-data"
        );
        assert_eq!(std::fs::read(install_root.join("data/logs/bmz.log")).unwrap(), b"log-line\n");
        // Moved data no longer remains in legacy AppData / LocalAppData.
        assert!(!appdata.exists(), "legacy AppData should be removed once empty");
        assert!(!local_cache.exists());
        assert!(!local_logs.exists());
        assert!(!install_root.join(transfer::STAGING_DIR_NAME).exists());

        // Second call does not overwrite or re-migrate when adjacent data already exists.
        std::fs::write(install_root.join("data/config.toml"), b"version = 2\n").unwrap();
        let second = migrate_appdata_to_adjacent_data(
            &install_root,
            &appdata,
            Some(&local_cache),
            Some(&local_logs),
        )
        .unwrap();
        assert!(!second);
        assert_eq!(std::fs::read(install_root.join("data/config.toml")).unwrap(), b"version = 2\n");
    }

    #[test]
    fn migrate_appdata_aborts_and_cleans_staging_when_sqlite_has_active_writer() {
        let (_temp, root) = temporary_path_root("sqlite-busy");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();
        create_wal_sqlite_db(&appdata.join("library.db"), "items", &[("a", "1")]);

        // Hold an active write lock simulating another running process (even an older version).
        let writer = Connection::open(appdata.join("library.db")).unwrap();
        writer.execute_batch("BEGIN EXCLUSIVE; INSERT INTO items VALUES ('live', '2');").unwrap();

        let err =
            migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None).unwrap_err();
        drop(writer);

        assert!(!install_root.join("data").exists(), "unexpected error detail: {err:#}");
        // Staging directory must be cleaned up on failure.
        let leftover: Vec<_> =
            std::fs::read_dir(&install_root).unwrap().filter_map(Result::ok).collect();
        assert!(leftover.is_empty(), "leftover staging entries: {leftover:?}");
        // Source AppData remains intact for fallback.
        assert!(appdata.join("library.db").is_file());
    }

    #[test]
    fn migrate_appdata_aborts_cleanly_under_concurrent_writer_thread() {
        let (_temp, root) = temporary_path_root("sqlite-concurrent-writer");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();
        let db_path = appdata.join("library.db");
        create_wal_sqlite_db(&db_path, "items", &[("a", "1")]);

        let started = std::sync::Arc::new(std::sync::Barrier::new(2));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_started = std::sync::Arc::clone(&started);
        let thread_stop = std::sync::Arc::clone(&stop);
        let thread_db = db_path.clone();

        let writer = std::thread::spawn(move || {
            let conn = Connection::open(&thread_db).unwrap();
            conn.pragma_update(None, "busy_timeout", 5000).unwrap();
            conn.execute_batch("BEGIN IMMEDIATE; INSERT INTO items VALUES ('t0', 'v0');").unwrap();
            thread_started.wait();
            while !thread_stop.load(std::sync::atomic::Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            conn.execute_batch("COMMIT;").unwrap();
        });

        started.wait();
        let result = migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None);
        stop.store(true, std::sync::atomic::Ordering::Release);
        writer.join().unwrap();

        assert!(
            result.is_err(),
            "migration must abort while concurrent writer transaction is active"
        );
        assert!(!install_root.join("data").exists());
        assert!(std::fs::read_dir(&install_root).unwrap().next().is_none());

        // Once the concurrent writer commits and exits, a subsequent migration succeeds with all rows.
        assert!(migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None).unwrap());
        let migrated = Connection::open_with_flags(
            install_root.join("data/library.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let committed: String =
            migrated.query_row("SELECT v FROM items WHERE k = 't0'", [], |r| r.get(0)).unwrap();
        assert_eq!(committed, "v0");
    }

    #[cfg(windows)]
    #[test]
    fn migrate_appdata_aborts_when_idle_connection_holds_sqlite_open() {
        let (_temp, root) = temporary_path_root("sqlite-idle-open");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();
        create_wal_sqlite_db(&appdata.join("library.db"), "items", &[("a", "1")]);

        // Simulates an idle older BMZ version keeping library.db open without an active write.
        let idle = Connection::open(appdata.join("library.db")).unwrap();
        let _: i64 = idle.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap();

        let err =
            migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None).unwrap_err();
        drop(idle);

        assert!(
            format!("{err:#}").contains("open in another process"),
            "unexpected error: {err:#}"
        );
        assert!(!install_root.join("data").exists());
        assert!(std::fs::read_dir(&install_root).unwrap().next().is_none());
    }

    #[test]
    fn migrate_appdata_fallback_leaves_installer_pointing_at_appdata() {
        let (_temp, root) = temporary_path_root("fallback");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();
        std::fs::write(appdata.join("library.db"), b"corrupt").unwrap();

        // Migration fails cleanly without creating adjacent data/.
        assert!(migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None).is_err());
        assert!(!install_root.join("data").exists());
        // With existing AppData and no adjacent data/, path resolution stays on AppData.
        assert!(has_existing_user_data(&appdata));
    }

    #[test]
    fn migrate_appdata_aborts_when_shared_appdata_lock_is_held() {
        let (_temp, root) = temporary_path_root("shared-lock");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();

        let guard = acquire_appdata_shared_lock(&appdata).unwrap();
        let err =
            migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None).unwrap_err();
        assert!(err.to_string().contains("in use"), "unexpected error: {err:#}");
        assert!(!install_root.join("data").exists());
        drop(guard);

        // Once the other process exits and releases the shared lock, migration succeeds.
        assert!(migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None).unwrap());
        assert!(install_root.join("data/config.toml").is_file());
    }

    #[test]
    fn migrate_appdata_aborts_on_corrupt_sqlite_database() {
        let (_temp, root) = temporary_path_root("corrupt-db");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();
        std::fs::write(appdata.join("library.db"), b"not a valid sqlite file").unwrap();

        assert!(migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None).is_err());
        assert!(!install_root.join("data").exists());
        assert!(std::fs::read_dir(&install_root).unwrap().next().is_none());
    }

    #[test]
    fn migrate_appdata_aborts_when_source_contains_link_or_junction() {
        let (_temp, root) = temporary_path_root("link-abort");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        let external_skin = root.join("external-skin");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(appdata.join("skins")).unwrap();
        std::fs::create_dir_all(&external_skin).unwrap();
        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();
        std::fs::write(external_skin.join("play.luaskin"), b"return {}").unwrap();

        let link_path = appdata.join("skins").join("linked-skin");
        create_dir_link_for_test(&external_skin, &link_path);

        let err =
            migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("reparse point") || message.contains("symlink"),
            "unexpected error: {message}"
        );
        assert!(!install_root.join("data").exists());
        assert!(std::fs::read_dir(&install_root).unwrap().next().is_none());
        // External target and source AppData remain completely untouched.
        assert!(external_skin.join("play.luaskin").is_file());
        assert!(appdata.join("config.toml").is_file());
    }

    #[test]
    fn migrate_appdata_aborts_when_appdata_root_itself_is_link_or_junction() {
        let (_temp, root) = temporary_path_root("root-link-abort");
        let install_root = root.join("installed");
        let real_appdata = root.join("real-appdata");
        let linked_appdata = root.join("appdata-link");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&real_appdata).unwrap();
        std::fs::write(real_appdata.join("config.toml"), b"version = 1\n").unwrap();
        create_dir_link_for_test(&real_appdata, &linked_appdata);

        let err = migrate_appdata_to_adjacent_data(&install_root, &linked_appdata, None, None)
            .unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("reparse point") || message.contains("symlink"),
            "unexpected error: {message}"
        );
        assert!(!install_root.join("data").exists());
    }

    fn create_dir_link_for_test(target: &Path, link_path: &Path) {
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
    fn migrate_appdata_pins_skin_grants_below_a_linked_install_parent() {
        let (_temp, root) = temporary_path_root("linked-parent");
        let physical = root.join("real");
        std::fs::create_dir_all(physical.join("installed")).unwrap();
        let alias = root.join("alias");
        create_dir_link_for_test(&physical, &alias);
        let install = alias.join("installed");
        let source = root.join("appdata");
        std::fs::create_dir_all(source.join("profiles/default")).unwrap();
        std::fs::create_dir_all(source.join("custom")).unwrap();
        std::fs::write(source.join("custom/play.lua"), "return {}").unwrap();
        let old = normalize_library_path(&source.to_string_lossy());
        std::fs::write(
            source.join("profiles/default/profile.toml"),
            format!(
                r#"
[skin]
select = "{old}/custom/play.lua"
[skin.external_access."{old}/custom/play.lua"]
entry = "{old}/custom/play.lua"
roots = ["{old}/custom"]
"#
            ),
        )
        .unwrap();

        assert!(migrate_appdata_to_adjacent_data(&install, &source, None, None).unwrap());
        let data = install.join("data");
        let paths = AppPaths::from_dirs(
            install.join("resources"),
            data.clone(),
            data.join("cache"),
            data.join("logs"),
        );
        let doc: toml::Table = toml::from_str(
            &std::fs::read_to_string(data.join("profiles/default/profile.toml")).unwrap(),
        )
        .unwrap();
        let entry = paths.resolve_path_ref(doc["skin"]["select"].as_str().unwrap()).unwrap();
        let access = doc["skin"]["external_access"].clone().try_into().unwrap();
        paths.skin_path_context_with_access(&access, &entry).unwrap();
        let grant = &access[&paths.skin_access_key(&entry).unwrap()];
        assert_eq!(
            grant.roots,
            [normalize_library_path(
                &physical.join("installed/data/custom").canonicalize().unwrap().to_string_lossy(),
            )]
        );
    }

    #[test]
    fn migrate_appdata_refuses_a_skin_grant_covering_the_future_data_directory() {
        let (_temp, root) = temporary_path_root("protected-skin-root");
        let install = root.join("installed");
        let source = root.join("appdata");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(source.join("profiles/default")).unwrap();
        let old = normalize_library_path(&source.to_string_lossy());
        let profile = source.join("profiles/default/profile.toml");
        std::fs::write(
            &profile,
            format!(
                r#"
[skin.external_access."{old}/play.lua"]
entry = "{old}/play.lua"
roots = ["{old}"]
"#
            ),
        )
        .unwrap();
        let result = migrate_appdata_to_adjacent_data(&install, &source, None, None);
        assert!(format!("{:#}", result.unwrap_err()).contains("skin access root is too broad"));
        assert!(profile.is_file());
        assert!(!install.join("data").exists());
    }

    #[test]
    fn migrate_appdata_rebases_only_appdata_internal_paths_and_preserves_external_paths() {
        let (_temp, root) = temporary_path_root("rebase-paths");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        let external_bms = root.join("external-bms");
        let sibling_appdata = root.join("appdata-backup");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(appdata.join("profiles/default")).unwrap();
        std::fs::create_dir_all(appdata.join("songs/http/pack")).unwrap();
        std::fs::create_dir_all(&external_bms).unwrap();
        std::fs::create_dir_all(&sibling_appdata).unwrap();

        let appdata_norm = normalize_library_path(&appdata.to_string_lossy());
        let expected_new = normalize_library_path(&install_root.join("data").to_string_lossy());
        let external_norm = normalize_library_path(&external_bms.to_string_lossy());
        let sibling_norm = normalize_library_path(&sibling_appdata.to_string_lossy());

        let config_toml = format!(
            r#"version = 1
active_profile = "default"

[songs]
roots = [
    {{ path = "{appdata_norm}/songs/http", enabled = true, recursive = true }},
    {{ path = "{external_norm}", enabled = true, recursive = true }},
    {{ path = "{sibling_norm}/songs", enabled = true, recursive = true }},
]

[screenshot]
dir = "{external_norm}/shots"

[downloads]
ipfs_save_dir = ""
http_save_dir = "{appdata_norm}/songs/custom-http"
merge_prefer_roots = ["{appdata_norm}/songs/http", "{external_norm}"]
"#
        );
        std::fs::write(appdata.join("config.toml"), &config_toml).unwrap();

        let profile_toml = format!(
            r#"version = 1
id = "default"

[system_sound]
bgm_dir = "data/bgm"
se_dir = "{appdata_norm}/se-custom"
default_sound_dir = "{external_norm}/defaultsound"

[skin]
select = "{appdata_norm}/skins/user-select/select.luaskin"
play7 = "{external_norm}/ext-skin/play7.luaskin"

[skin.history."select::{appdata_norm}/skins/user-select/select.luaskin"]
options = {{ Theme = "Dark" }}

[skin.external_access."{appdata_norm}/custom-skin/play.luaskin"]
entry = "{appdata_norm}/custom-skin/play.luaskin"
roots = ["{appdata_norm}/custom-skin"]

[skin.external_access."{external_norm}/ext-skin/play7.luaskin"]
entry = "{external_norm}/ext-skin/play7.luaskin"
roots = ["{external_norm}/ext-skin"]
"#
        );
        std::fs::write(appdata.join("profiles/default/profile.toml"), &profile_toml).unwrap();

        // Populate library.db with both AppData-downloaded songs and external songs.
        let lib_conn = Connection::open(appdata.join("library.db")).unwrap();
        lib_conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        lib_conn
            .execute_batch(
                "CREATE TABLE roots (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE);
                 CREATE TABLE chart_files (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE);
                 CREATE TABLE charts (id INTEGER PRIMARY KEY, folder_path TEXT NOT NULL);
                 CREATE TABLE song_archive_scans (path TEXT PRIMARY KEY);
                 CREATE TABLE song_archive_fingerprints (path TEXT PRIMARY KEY);",
            )
            .unwrap();
        lib_conn
            .execute(
                "INSERT INTO roots (id, path) VALUES (1, ?1), (2, ?2)",
                [format!("{appdata_norm}/songs/http"), external_norm.clone()],
            )
            .unwrap();
        lib_conn
            .execute(
                "INSERT INTO chart_files (id, path) VALUES (1, ?1), (2, ?2), (3, ?3)",
                [
                    format!("{appdata_norm}/songs/http/pack.zip!/song.bms"),
                    format!("{external_norm}/song.bms"),
                    format!("{sibling_norm}/song.bms"),
                ],
            )
            .unwrap();
        lib_conn
            .execute(
                "INSERT INTO charts (id, folder_path) VALUES (1, ?1), (2, ?2)",
                [format!("{appdata_norm}/songs/http/pack"), external_norm.clone()],
            )
            .unwrap();
        lib_conn
            .execute(
                "INSERT INTO song_archive_scans (path) VALUES (?1), (?2)",
                [format!("{appdata_norm}/songs/http/pack.zip"), format!("{external_norm}/ext.zip")],
            )
            .unwrap();
        drop(lib_conn);

        // Populate collection.db with both AppData and external favorites.
        let col_conn = Connection::open(appdata.join("profiles/default/collection.db")).unwrap();
        col_conn
            .execute_batch(
                "CREATE TABLE favorite_charts (chart_sha256 TEXT PRIMARY KEY, folder_hint TEXT NOT NULL, chart_path_hint TEXT NOT NULL);
                 CREATE TABLE favorite_songs (representative_sha256 TEXT PRIMARY KEY, origin_folder_hint TEXT NOT NULL, origin_chart_path_hint TEXT NOT NULL);",
            )
            .unwrap();
        col_conn
            .execute(
                "INSERT INTO favorite_charts VALUES ('h1', ?1, ?2), ('h2', ?3, ?4)",
                [
                    format!("{appdata_norm}/songs/http/pack"),
                    format!("{appdata_norm}/songs/http/pack/a.bms"),
                    external_norm.clone(),
                    format!("{external_norm}/b.bms"),
                ],
            )
            .unwrap();
        drop(col_conn);

        assert!(migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None).unwrap());

        // Verify config.toml rebasing.
        let migrated_cfg: toml::Table = toml::from_str(
            &std::fs::read_to_string(install_root.join("data/config.toml")).unwrap(),
        )
        .unwrap();
        let roots = migrated_cfg["songs"]["roots"].as_array().unwrap();
        assert_eq!(roots[0]["path"].as_str().unwrap(), format!("{expected_new}/songs/http"));
        assert_eq!(roots[1]["path"].as_str().unwrap(), external_norm);
        assert_eq!(roots[2]["path"].as_str().unwrap(), format!("{sibling_norm}/songs"));
        assert_eq!(
            migrated_cfg["screenshot"]["dir"].as_str().unwrap(),
            format!("{external_norm}/shots")
        );
        assert_eq!(
            migrated_cfg["downloads"]["http_save_dir"].as_str().unwrap(),
            format!("{expected_new}/songs/custom-http")
        );
        let prefer = migrated_cfg["downloads"]["merge_prefer_roots"].as_array().unwrap();
        assert_eq!(prefer[0].as_str().unwrap(), format!("{expected_new}/songs/http"));
        assert_eq!(prefer[1].as_str().unwrap(), external_norm);

        // Verify profile.toml rebasing.
        let migrated_prof: toml::Table = toml::from_str(
            &std::fs::read_to_string(install_root.join("data/profiles/default/profile.toml"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(migrated_prof["system_sound"]["bgm_dir"].as_str().unwrap(), "data/bgm");
        assert_eq!(
            migrated_prof["system_sound"]["se_dir"].as_str().unwrap(),
            format!("{expected_new}/se-custom")
        );
        assert_eq!(
            migrated_prof["system_sound"]["default_sound_dir"].as_str().unwrap(),
            format!("{external_norm}/defaultsound")
        );
        assert_eq!(
            migrated_prof["skin"]["select"].as_str().unwrap(),
            "data:skins/user-select/select.luaskin"
        );
        assert_eq!(
            migrated_prof["skin"]["play7"].as_str().unwrap(),
            format!("{external_norm}/ext-skin/play7.luaskin")
        );
        assert!(
            migrated_prof["skin"]["history"]
                .as_table()
                .unwrap()
                .contains_key("select::data:skins/user-select/select.luaskin")
        );
        let access = migrated_prof["skin"]["external_access"].as_table().unwrap();
        let migrated_grant =
            access.get(&format!("{expected_new}/custom-skin/play.luaskin")).unwrap();
        assert_eq!(
            migrated_grant["entry"].as_str().unwrap(),
            format!("{expected_new}/custom-skin/play.luaskin")
        );
        assert!(access.contains_key(&format!("{external_norm}/ext-skin/play7.luaskin")));

        // Verify library.db rebasing.
        let migrated_lib = Connection::open_with_flags(
            install_root.join("data/library.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let r1: String = migrated_lib
            .query_row("SELECT path FROM roots WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        let r2: String = migrated_lib
            .query_row("SELECT path FROM roots WHERE id = 2", [], |r| r.get(0))
            .unwrap();
        assert_eq!(r1, format!("{expected_new}/songs/http"));
        assert_eq!(r2, external_norm);
        let cf1: String = migrated_lib
            .query_row("SELECT path FROM chart_files WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        let cf2: String = migrated_lib
            .query_row("SELECT path FROM chart_files WHERE id = 2", [], |r| r.get(0))
            .unwrap();
        let cf3: String = migrated_lib
            .query_row("SELECT path FROM chart_files WHERE id = 3", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cf1, format!("{expected_new}/songs/http/pack.zip!/song.bms"));
        assert_eq!(cf2, format!("{external_norm}/song.bms"));
        assert_eq!(cf3, format!("{sibling_norm}/song.bms"));
        drop(migrated_lib);

        // Verify collection.db rebasing.
        let migrated_col = Connection::open_with_flags(
            install_root.join("data/profiles/default/collection.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let (f1, p1): (String, String) = migrated_col
            .query_row(
                "SELECT folder_hint, chart_path_hint FROM favorite_charts WHERE chart_sha256 = 'h1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let (f2, p2): (String, String) = migrated_col
            .query_row(
                "SELECT folder_hint, chart_path_hint FROM favorite_charts WHERE chart_sha256 = 'h2'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(f1, format!("{expected_new}/songs/http/pack"));
        assert_eq!(p1, format!("{expected_new}/songs/http/pack/a.bms"));
        assert_eq!(f2, external_norm);
        assert_eq!(p2, format!("{external_norm}/b.bms"));
        drop(migrated_col);

        // The original (non-rebased) settings are removed only after switching to data/.
        assert!(!appdata.join("config.toml").exists());
        assert!(!appdata.join("profiles/default/profile.toml").exists());
    }

    #[test]
    fn startup_aborts_without_opening_or_writing_config_or_db_when_appdata_is_exclusively_locked() {
        let (_temp, root) = temporary_path_root("startup-blocked-by-lock");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        let config_path = appdata.join("config.toml");
        std::fs::write(&config_path, b"version = 1\n").unwrap();
        let library_path = appdata.join("library.db");

        // Another process holds the exclusive migration lock on AppData.
        let exclusive_lock = acquire_appdata_migration_lock(&appdata).unwrap();
        let mut opened_startup_state = false;

        let startup_result = prepare_startup_app_paths_with(
            None,
            || {
                let _ = migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None);
                Ok(())
            },
            || {
                Ok(AppPaths::from_dirs(
                    install_root.join("resources"),
                    appdata.clone(),
                    root.join("local/cache"),
                    root.join("local/logs"),
                ))
            },
            Duration::from_millis(40),
        )
        .map(|(paths, guard)| {
            // Startup must never reach config loading, logging, or DB creation when lock fails.
            opened_startup_state = true;
            std::fs::write(&paths.config_toml, b"mutated").unwrap();
            let _ = Connection::open(&paths.library_db).unwrap();
            (paths, guard)
        });
        drop(exclusive_lock);

        let err = startup_result.unwrap_err();
        assert!(
            format!("{err:#}").contains("exclusively locked"),
            "unexpected startup error: {err:#}"
        );
        assert!(!opened_startup_state, "startup proceeded past failed AppData shared lock");
        assert_eq!(std::fs::read(&config_path).unwrap(), b"version = 1\n");
        assert!(!library_path.exists(), "library.db must not be opened or created on lock failure");
        assert!(!root.join("local/logs").exists(), "logs dir must not be created on lock failure");
    }

    #[test]
    fn startup_rechecks_the_data_dir_when_migration_finishes_before_locking() {
        let (_temp, root) = temporary_path_root("startup-migrated-before-lock");
        let appdata = root.join("appdata");
        let adjacent = root.join("installed/data");
        std::fs::create_dir_all(&appdata).unwrap();

        let (paths, guard) = prepare_startup_app_paths_with(
            None,
            || Ok(()),
            || {
                let dir = if adjacent.is_dir() {
                    &adjacent
                } else {
                    // Publish the new directory just after choosing the old one.
                    std::fs::create_dir_all(&adjacent)?;
                    &appdata
                };
                Ok(AppPaths::from_dirs(
                    root.join("resources"),
                    dir.clone(),
                    dir.join("cache"),
                    dir.join("logs"),
                ))
            },
            Duration::from_secs(2),
        )
        .unwrap();

        assert_eq!(paths.data_dir, adjacent);
        assert!(acquire_appdata_migration_lock(&appdata).is_ok());
        assert!(acquire_appdata_migration_lock(&adjacent).is_err());
        drop(guard);
    }

    #[test]
    fn startup_waits_for_concurrent_migration_and_resolves_to_new_adjacent_data() {
        let (_temp, root) = temporary_path_root("startup-waits-migration");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();

        let exclusive_lock = acquire_appdata_migration_lock(&appdata).unwrap();
        let install_for_thread = install_root.clone();
        let migrator = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            std::fs::create_dir_all(install_for_thread.join("data")).unwrap();
            std::fs::write(install_for_thread.join("data/config.toml"), b"version = 1\n").unwrap();
            drop(exclusive_lock);
        });

        let (paths, guard) = prepare_startup_app_paths_with(
            None,
            || {
                // First migration attempt sees WouldBlock and falls back to loop.
                let _ = migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None);
                Ok(())
            },
            || {
                let adjacent = install_root.join("data");
                if adjacent.is_dir() {
                    Ok(AppPaths::from_dirs(
                        install_root.join("resources"),
                        adjacent.clone(),
                        adjacent.join("cache"),
                        adjacent.join("logs"),
                    ))
                } else {
                    Ok(AppPaths::from_dirs(
                        install_root.join("resources"),
                        appdata.clone(),
                        root.join("local/cache"),
                        root.join("local/logs"),
                    ))
                }
            },
            Duration::from_secs(2),
        )
        .unwrap();
        migrator.join().unwrap();

        assert_eq!(paths.data_dir, install_root.join("data"));
        let guard = guard.expect("shared lock must be held on the resolved adjacent data/");
        // Legacy AppData is no longer locked, while the newly adopted adjacent data/ IS locked.
        assert!(acquire_appdata_migration_lock(&appdata).is_ok());
        assert!(acquire_appdata_migration_lock(&install_root.join("data")).is_err());
        drop(guard);
        assert!(acquire_appdata_migration_lock(&install_root.join("data")).is_ok());
    }

    #[test]
    fn first_launch_creates_missing_appdata_dir_and_retains_shared_lock() {
        let (_temp, root) = temporary_path_root("first-launch-shared-lock");
        let install_root = root.join("protected-install");
        let appdata = root.join("missing-appdata");
        assert!(!appdata.exists());

        let (paths, guard) = prepare_startup_app_paths_with(
            None,
            || Ok(()),
            || {
                Ok(AppPaths::from_dirs(
                    install_root.join("resources"),
                    appdata.clone(),
                    root.join("local/cache"),
                    root.join("local/logs"),
                ))
            },
            Duration::from_millis(50),
        )
        .unwrap();

        assert_eq!(paths.data_dir, appdata);
        assert!(appdata.is_dir(), "first launch must create missing legacy AppData dir");
        let guard = guard.expect("shared AppData lock must be held for first launch");
        // While held, no exclusive migration/cleanup lock can be acquired on AppData.
        assert!(acquire_appdata_migration_lock(&appdata).is_err());

        drop(guard);
        assert!(acquire_appdata_migration_lock(&appdata).is_ok());
    }

    #[test]
    fn adjacent_data_shared_lock_blocks_purge_installer_data_without_deleting_anything() {
        let (_temp, root) = temporary_path_root("adjacent-lock-blocks-purge");
        let install_root = root.join("installed");
        let adjacent = install_root.join("data");
        std::fs::create_dir_all(adjacent.join("profiles/default")).unwrap();
        std::fs::create_dir_all(adjacent.join("skins/custom")).unwrap();
        std::fs::create_dir_all(install_root.join("updater")).unwrap();
        std::fs::write(adjacent.join("config.toml"), b"version = 1\n").unwrap();
        std::fs::write(adjacent.join("library.db"), b"lib").unwrap();
        std::fs::write(adjacent.join("profiles/default/score.db"), b"score").unwrap();
        std::fs::write(adjacent.join("skins/custom/play.lua"), b"lua").unwrap();
        std::fs::write(install_root.join("updater/bmz-package.json"), b"{}").unwrap();
        std::fs::write(install_root.join("updater/instance.lock"), b"").unwrap();

        // Simulate a running player holding the shared lock on adjacent `data/` (even without
        // holding `updater/instance.lock`, e.g. when another install or dev build shares `data/`).
        let (paths, guard) = prepare_startup_app_paths_with(
            None,
            || Ok(()),
            || {
                Ok(AppPaths::from_dirs(
                    install_root.join("resources"),
                    adjacent.clone(),
                    adjacent.join("cache"),
                    adjacent.join("logs"),
                ))
            },
            Duration::from_millis(50),
        )
        .unwrap();
        assert_eq!(paths.data_dir, adjacent);
        let guard = guard.expect("player startup must hold shared lock on adjacent data/");

        let err = bmz_updater::installer::purge_installer_data(&install_root).unwrap_err();
        assert!(
            format!("{err:#}").contains("in use") || format!("{err:#}").contains("migrated"),
            "unexpected purge error: {err:#}"
        );
        // Every managed file under both data/ and updater/ must remain intact.
        assert_eq!(std::fs::read(adjacent.join("config.toml")).unwrap(), b"version = 1\n");
        assert_eq!(std::fs::read(adjacent.join("library.db")).unwrap(), b"lib");
        assert_eq!(std::fs::read(adjacent.join("profiles/default/score.db")).unwrap(), b"score");
        assert_eq!(std::fs::read(adjacent.join("skins/custom/play.lua")).unwrap(), b"lua");
        assert_eq!(std::fs::read(install_root.join("updater/bmz-package.json")).unwrap(), b"{}");

        // Also verify lock coordination when updater/instance.lock is held first (matching
        // main.rs startup order: updater/instance.lock -> data/.bmz-data-migration.lock).
        let instance_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(install_root.join("updater/instance.lock"))
            .unwrap();
        instance_lock.try_lock_shared().unwrap();
        let err = bmz_updater::installer::purge_installer_data(&install_root).unwrap_err();
        assert!(
            format!("{err:#}").contains("installation lock"),
            "expected updater instance.lock check first, got: {err:#}"
        );
        assert_eq!(std::fs::read(adjacent.join("config.toml")).unwrap(), b"version = 1\n");

        // Releasing both guards allows purge_installer_data to clean up completely.
        drop(guard);
        drop(instance_lock);
        bmz_updater::installer::purge_installer_data(&install_root).unwrap();
        assert!(!adjacent.exists());
        assert!(!install_root.join("updater").exists());
    }

    #[test]
    fn startup_aborts_without_opening_adjacent_data_when_purge_exclusive_lock_is_held() {
        let (_temp, root) = temporary_path_root("startup-blocked-by-adjacent-purge");
        let install_root = root.join("installed");
        let adjacent = install_root.join("data");
        std::fs::create_dir_all(&adjacent).unwrap();
        let config_path = adjacent.join("config.toml");
        std::fs::write(&config_path, b"version = 1\n").unwrap();

        // Simulate uninstaller holding the exclusive lock on adjacent `data/`.
        let exclusive_purge_lock = acquire_appdata_migration_lock(&adjacent).unwrap();
        let mut opened_startup_state = false;

        let startup_result = prepare_startup_app_paths_with(
            None,
            || Ok(()),
            || {
                Ok(AppPaths::from_dirs(
                    install_root.join("resources"),
                    adjacent.clone(),
                    adjacent.join("cache"),
                    adjacent.join("logs"),
                ))
            },
            Duration::from_millis(40),
        )
        .map(|(paths, guard)| {
            opened_startup_state = true;
            std::fs::write(&paths.config_toml, b"mutated").unwrap();
            let _ = Connection::open(&paths.library_db).unwrap();
            (paths, guard)
        });
        drop(exclusive_purge_lock);

        let err = startup_result.unwrap_err();
        assert!(
            format!("{err:#}").contains("exclusively locked"),
            "unexpected startup error: {err:#}"
        );
        assert!(!opened_startup_state, "startup proceeded past failed adjacent data/ shared lock");
        assert_eq!(std::fs::read(&config_path).unwrap(), b"version = 1\n");
        assert!(!adjacent.join("library.db").exists());
        assert!(!adjacent.join("logs").exists());
    }

    #[derive(Default)]
    struct RecordingSink {
        updates: Vec<ProgressUpdate>,
    }

    impl ProgressSink for RecordingSink {
        fn update(&mut self, update: ProgressUpdate) {
            self.updates.push(update);
        }
    }

    /// 曲・スキン・cacheなど、付け替えをしないデータの例を旧AppDataに作る。
    fn populate_bulk_appdata(appdata: &Path) {
        std::fs::create_dir_all(appdata.join("profiles/default/replay")).unwrap();
        std::fs::create_dir_all(appdata.join("songs/ipfs/pack")).unwrap();
        std::fs::create_dir_all(appdata.join("skins/custom")).unwrap();
        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();
        create_wal_sqlite_db(&appdata.join("library.db"), "items", &[("a", "1")]);
        create_wal_sqlite_db(&appdata.join("profiles/default/score.db"), "scores", &[("c", "1")]);
        std::fs::write(appdata.join("profiles/default/replay/r1.bin"), vec![7u8; 4096]).unwrap();
        std::fs::write(appdata.join("songs/ipfs/pack/song.bms"), b"#TITLE test\n").unwrap();
        std::fs::write(appdata.join("songs/ipfs/pack/big.ogg"), vec![1u8; 3 * 1024 * 1024 + 17])
            .unwrap();
        // 拡張子が.dbでもSQLiteではないファイル。普通のファイルとして移す。
        std::fs::write(appdata.join("songs/ipfs/pack/Thumbs.db"), b"not sqlite").unwrap();
        std::fs::write(appdata.join("skins/custom/play.lua"), b"return {}").unwrap();
        // 移行の一時ファイルと同じ接尾辞を持つだけのユーザーのファイル。消さずに移す。
        std::fs::write(appdata.join("songs/ipfs/pack/user.bmz-partial"), b"user").unwrap();
        std::fs::write(appdata.join("profiles/default/note.bmz-partial"), b"note").unwrap();
    }

    fn assert_bulk_data_in(data: &Path) {
        assert_eq!(std::fs::read(data.join("config.toml")).unwrap(), b"version = 1\n");
        assert_eq!(
            std::fs::read(data.join("profiles/default/replay/r1.bin")).unwrap(),
            vec![7u8; 4096]
        );
        assert_eq!(std::fs::read(data.join("songs/ipfs/pack/song.bms")).unwrap(), b"#TITLE test\n");
        assert_eq!(
            std::fs::read(data.join("songs/ipfs/pack/big.ogg")).unwrap().len(),
            3 * 1024 * 1024 + 17
        );
        assert_eq!(std::fs::read(data.join("songs/ipfs/pack/Thumbs.db")).unwrap(), b"not sqlite");
        assert_eq!(std::fs::read(data.join("skins/custom/play.lua")).unwrap(), b"return {}");
        assert_eq!(std::fs::read(data.join("songs/ipfs/pack/user.bmz-partial")).unwrap(), b"user");
        assert_eq!(std::fs::read(data.join("profiles/default/note.bmz-partial")).unwrap(), b"note");
        let score = Connection::open_with_flags(
            data.join("profiles/default/score.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let value: String =
            score.query_row("SELECT v FROM scores WHERE k = 'wal_only'", [], |r| r.get(0)).unwrap();
        assert_eq!(value, "from_wal");
        let library =
            Connection::open_with_flags(data.join("library.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let count: i64 = library.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 2);
    }

    fn assert_progress_completes(sink: &RecordingSink) {
        let moving: Vec<_> =
            sink.updates.iter().filter(|u| u.stage == ProgressStage::Moving).collect();
        assert!(!moving.is_empty(), "no moving progress was reported");
        let last = moving.last().unwrap();
        assert!(last.total_bytes > 0);
        assert_eq!(last.done_bytes, last.total_bytes);
        assert_eq!(last.done_files, last.total_files);
        assert!(moving.windows(2).all(|pair| pair[0].done_bytes <= pair[1].done_bytes));
    }

    #[test]
    fn migrate_appdata_moves_with_rename_and_reports_progress() {
        let (_temp, root) = temporary_path_root("move-rename");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);

        let mut sink = RecordingSink::default();
        let outcome = migrate_appdata_with(
            &install_root,
            &appdata,
            None,
            None,
            &mut sink,
            TransferOptions::default(),
        )
        .unwrap();
        assert_eq!(outcome, MigrationOutcome::Migrated);
        assert_bulk_data_in(&install_root.join("data"));
        assert_progress_completes(&sink);
        assert!(!appdata.exists());
        assert!(!install_root.join(transfer::STAGING_DIR_NAME).exists());
    }

    #[test]
    fn migrate_appdata_copies_then_deletes_when_rename_is_unavailable() {
        let (_temp, root) = temporary_path_root("move-copy");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        let local_cache = root.join("local/cache");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(local_cache.join("nested")).unwrap();
        std::fs::write(local_cache.join("nested/c.bin"), b"cache").unwrap();
        populate_bulk_appdata(&appdata);

        let mut sink = RecordingSink::default();
        let options = TransferOptions { force_copy: true, ..TransferOptions::default() };
        let outcome = migrate_appdata_with(
            &install_root,
            &appdata,
            Some(&local_cache),
            None,
            &mut sink,
            options,
        )
        .unwrap();
        assert_eq!(outcome, MigrationOutcome::Migrated);
        let data = install_root.join("data");
        assert_bulk_data_in(&data);
        assert_eq!(std::fs::read(data.join("cache/nested/c.bin")).unwrap(), b"cache");
        assert_progress_completes(&sink);
        // コピー後に元を消している。
        assert!(!appdata.exists());
        assert!(!local_cache.exists());
        assert!(!root.join("local").exists());
    }

    #[test]
    fn migrate_appdata_rolls_back_records_failure_and_does_not_retry_same_version() {
        let (_temp, root) = temporary_path_root("move-rollback");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        let local_logs = root.join("local/logs");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&local_logs).unwrap();
        std::fs::write(local_logs.join("bmz.log"), b"log").unwrap();
        populate_bulk_appdata(&appdata);

        for force_copy in [false, true] {
            let mut sink = RecordingSink::default();
            let options = TransferOptions {
                force_copy,
                fail_after_files: Some(2),
                ..TransferOptions::default()
            };
            let error = migrate_appdata_with(
                &install_root,
                &appdata,
                None,
                Some(&local_logs),
                &mut sink,
                options,
            )
            .unwrap_err();
            assert!(matches!(error, MigrationError::Failed(_)), "unexpected: {error:?}");
            assert!(sink.updates.iter().any(|u| u.stage == ProgressStage::RollingBack));

            // 移した物はすべて元へ戻り、作業用ディレクトリは残らない。
            assert!(!install_root.join("data").exists());
            assert!(std::fs::read_dir(&install_root).unwrap().next().is_none());
            assert_bulk_data_in(&appdata);
            assert_eq!(std::fs::read(local_logs.join("bmz.log")).unwrap(), b"log");
            assert!(appdata.join(FAILURE_RECORD_FILE).is_file());

            // 同じバージョンでは、次の起動でやり直さない。
            assert!(
                !migrate_appdata_to_adjacent_data(&install_root, &appdata, None, None).unwrap()
            );
            assert!(!install_root.join("data").exists());
            std::fs::remove_file(appdata.join(FAILURE_RECORD_FILE)).unwrap();
        }

        // 別のバージョンで記録された失敗はやり直す。
        std::fs::write(
            appdata.join(FAILURE_RECORD_FILE),
            "app_version = \"0.0.0-old\"\nfailed_at_unix = 0\nerror = \"old\"\n",
        )
        .unwrap();
        assert!(
            migrate_appdata_to_adjacent_data(&install_root, &appdata, None, Some(&local_logs))
                .unwrap()
        );
        assert_bulk_data_in(&install_root.join("data"));
        assert_eq!(std::fs::read(install_root.join("data/logs/bmz.log")).unwrap(), b"log");
        assert!(!install_root.join("data").join(FAILURE_RECORD_FILE).exists());
        assert!(!appdata.exists());
    }

    #[test]
    fn migrate_appdata_resumes_after_interruption() {
        for force_copy in [false, true] {
            let (_temp, root) = temporary_path_root("move-resume");
            let install_root = root.join("installed");
            let appdata = root.join("appdata");
            std::fs::create_dir_all(&install_root).unwrap();
            populate_bulk_appdata(&appdata);

            let options = TransferOptions {
                force_copy,
                fail_after_files: Some(2),
                simulate_interruption: true,
                ..TransferOptions::default()
            };
            let error = migrate_appdata_with(&install_root, &appdata, None, None, &mut (), options)
                .unwrap_err();
            assert!(matches!(error, MigrationError::Incomplete(_)), "unexpected: {error:?}");
            let staging = install_root.join(transfer::STAGING_DIR_NAME);
            assert!(staging.join("state.toml").is_file());
            assert!(!install_root.join("data").exists());

            // コピーの途中で止まったファイルと、コピー後に元を消す前に止まったファイルを作る。
            let staged_songs = staging.join("data/songs/ipfs/pack");
            std::fs::create_dir_all(&staged_songs).unwrap();
            let state = Layout::new(&install_root).read_state().unwrap();
            let own_partial = state.partial_name();
            std::fs::write(staged_songs.join(&own_partial), b"half").unwrap();
            std::fs::copy(appdata.join("songs/ipfs/pack/song.bms"), staged_songs.join("song.bms"))
                .unwrap();

            let mut sink = RecordingSink::default();
            let outcome = migrate_appdata_with(
                &install_root,
                &appdata,
                None,
                None,
                &mut sink,
                TransferOptions { force_copy, ..TransferOptions::default() },
            )
            .unwrap();
            assert_eq!(outcome, MigrationOutcome::Migrated);
            let data = install_root.join("data");
            assert_bulk_data_in(&data);
            assert!(!data.join("songs/ipfs/pack").join(&own_partial).exists());
            assert!(!staging.exists());
            assert!(!appdata.exists());
        }
    }

    #[test]
    fn migrate_appdata_finishes_interrupted_rollback() {
        let (_temp, root) = temporary_path_root("move-resume-rollback");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);

        let options = TransferOptions {
            fail_after_files: Some(3),
            simulate_interruption: true,
            ..Default::default()
        };
        migrate_appdata_with(&install_root, &appdata, None, None, &mut (), options).unwrap_err();
        let state_path = install_root.join(transfer::STAGING_DIR_NAME).join("state.toml");
        let state = std::fs::read_to_string(&state_path).unwrap();
        std::fs::write(&state_path, state.replace("\"moving\"", "\"rolling_back\"")).unwrap();

        let error = migrate_appdata_with(
            &install_root,
            &appdata,
            None,
            None,
            &mut (),
            TransferOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(error, MigrationError::Failed(_)), "unexpected: {error:?}");
        assert!(std::fs::read_dir(&install_root).unwrap().next().is_none());
        assert_bulk_data_in(&appdata);
        assert!(appdata.join(FAILURE_RECORD_FILE).is_file());
    }

    fn interrupt_before_switch(install_root: &Path, appdata: &Path) {
        let options =
            TransferOptions { interrupt_before_switch: true, ..TransferOptions::default() };
        let error =
            migrate_appdata_with(install_root, appdata, None, None, &mut (), options).unwrap_err();
        assert!(matches!(error, MigrationError::Incomplete(_)), "unexpected: {error:?}");
        let state = Layout::new(install_root).read_state().unwrap();
        assert_eq!(state.phase, Phase::Committing);
    }

    fn resume(
        install_root: &Path,
        appdata: &Path,
    ) -> std::result::Result<MigrationOutcome, MigrationError> {
        migrate_appdata_with(install_root, appdata, None, None, &mut (), TransferOptions::default())
    }

    #[test]
    fn resumed_snapshots_release_the_interrupted_database_before_copying_again() {
        let (_temp, root) = temporary_path_root("snapshot-space");
        let layout = Layout::new(&root.join("installed"));
        let appdata = root.join("appdata");
        let mut state = MigrationState::new(&appdata, None, None);
        let scratch = layout.staging.join("sqlite-snapshot");
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(scratch.join("library.db"), b"old copy").unwrap();
        std::fs::write(scratch.join("output.db"), b"interrupted vacuum").unwrap();
        std::fs::create_dir_all(&layout.staging_data).unwrap();
        let unrelated = layout.staging_data.join("sqlite-snapshot");
        std::fs::write(&unrelated, b"user file").unwrap();
        create_wal_sqlite_db(&appdata.join("library.db"), "items", &[("a", "current")]);
        prepare_snapshots(&layout, &mut state, &mut ()).unwrap();
        assert!(!scratch.exists());
        assert_eq!(item_value(&layout.staging_data.join("library.db")), "current");
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"user file");
    }

    #[test]
    fn a_failed_database_copy_never_publishes_a_partial_vacuum() {
        let (_temp, root) = temporary_path_root("snapshot-output");
        let appdata = root.join("appdata");
        let src = appdata.join("library.db");
        let dst = root.join("data/library.db");
        create_wal_sqlite_db(&src, "items", &[("a", "original")]);
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::write(&dst, b"previous snapshot").unwrap();
        let result = snapshot::sqlite_database(&appdata, &src, &dst, &root, || {
            assert!(!dst.exists(), "previous copy still consumes space");
        });
        result.unwrap();
        assert_eq!(item_value(&dst), "original");
        std::fs::write(&src, b"invalid database").unwrap();
        assert!(snapshot::sqlite_database(&appdata, &src, &dst, &root, || {}).is_err());
        assert!(!dst.exists());
    }

    #[test]
    fn settings_copy_accepts_missing_progress_only_for_identical_contents() {
        let (_temp, root) = temporary_path_root("config-copy");
        let src = root.join("config.toml");
        let dst = root.join("data/config.toml");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&src, b"version = 1").unwrap();
        copy_small_file_with(&src, &dst, |from, to| {
            std::fs::copy(from, to)?;
            Ok(0)
        })
        .unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"version = 1");
        for reported in [0, 11] {
            let copied = copy_small_file_with(&src, &dst, |_, to| {
                std::fs::write(to, b"version = 2")?;
                Ok(reported)
            });
            assert!(copied.is_err());
        }
    }

    #[test]
    fn resumed_commit_keeps_new_profiles_and_changed_snapshot_sources() {
        let (_temp, root) = temporary_path_root("resume-changed-sources");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);
        let existing = appdata.join("profiles/default/collection.db");
        create_wal_sqlite_db(&existing, "favorites", &[("old", "1")]);
        interrupt_before_switch(&install_root, &appdata);

        let changed = b"version = 2\n";
        std::fs::write(appdata.join("config.toml"), changed).unwrap();
        let restored = appdata.join("profiles/restored");
        std::fs::create_dir_all(&restored).unwrap();
        let profile = b"display_name = \"Restored\"\n";
        std::fs::write(restored.join("profile.toml"), profile).unwrap();
        let collection = restored.join("collection.db");
        create_wal_sqlite_db(&collection, "favorites", &[("track", "1")]);
        let restored_bytes = std::fs::read(&collection).unwrap();
        Connection::open(&existing)
            .unwrap()
            .execute("INSERT INTO favorites VALUES ('new', '2')", [])
            .unwrap();

        assert_eq!(resume(&install_root, &appdata).unwrap(), MigrationOutcome::Migrated);
        assert_eq!(std::fs::read(appdata.join("config.toml")).unwrap(), changed);
        assert_eq!(std::fs::read(restored.join("profile.toml")).unwrap(), profile);
        assert_eq!(std::fs::read(collection).unwrap(), restored_bytes);
        let count = |db: &Path| {
            Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap()
                .query_row("SELECT count(*) FROM favorites", [], |row| row.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(count(&existing), 3);
        assert_eq!(count(&install_root.join("data/profiles/default/collection.db")), 2);
        assert_bulk_data_in(&install_root.join("data"));
        assert!(!appdata.join("library.db").exists());
        assert!(!appdata.join(MARKER_FILE).exists());
    }

    fn item_value(path: &Path) -> String {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap()
            .query_row("SELECT v FROM items WHERE k='a'", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn cleanup_keeps_a_same_size_restore_during_sqlite_snapshot() {
        use std::io::Write;

        let (_temp, root) = temporary_path_root("snapshot-sync");
        let appdata = root.join("appdata");
        let db = appdata.join("library.db");
        let backup = root.join("backup.db");
        let snapshot = root.join("snapshot.db");
        create_wal_sqlite_db(&db, "items", &[("a", "1")]);
        create_wal_sqlite_db(&backup, "items", &[("a", "2")]);
        let restored = std::fs::read(backup).unwrap();
        let mut state = MigrationState::new(&appdata, None, None);
        let hashes = snapshot::sqlite_database(&appdata, &db, &snapshot, &root, || {
            // A sync tool writes directly to the file, ignoring SQLite's logical locks.
            let mut file = OpenOptions::new().write(true).open(&db).unwrap();
            assert_eq!(file.metadata().unwrap().len(), restored.len() as u64);
            file.write_all(&restored).unwrap();
            file.sync_all().unwrap();
        })
        .unwrap();
        state.snapshot_hashes.extend(hashes);
        remove_unchanged_source(&state, &db).unwrap();

        assert_eq!(item_value(&snapshot), "1");
        assert_eq!(item_value(&db), "2");
    }

    #[test]
    fn cleanup_keeps_a_committed_wal_restored_during_sqlite_snapshot() {
        let (_temp, root) = temporary_path_root("snapshot-sync-wal");
        let appdata = root.join("appdata");
        let db = appdata.join("library.db");
        let live = root.join("live.db");
        let snapshot = root.join("snapshot.db");
        create_wal_sqlite_db(&db, "items", &[("a", "1")]);
        std::fs::copy(&db, &live).unwrap();
        let writer = Connection::open(&live).unwrap();
        writer
            .execute_batch("PRAGMA wal_autocheckpoint=0; UPDATE items SET v='2' WHERE k='a';")
            .unwrap();
        let restored = std::fs::read(sqlite_companion_path(&live, "-wal")).unwrap();
        assert!(!restored.is_empty());
        drop(writer);
        let wal = sqlite_companion_path(&db, "-wal");
        let mut state = MigrationState::new(&appdata, None, None);
        let hashes = snapshot::sqlite_database(&appdata, &db, &snapshot, &root, || {
            std::fs::write(&wal, &restored).unwrap();
        })
        .unwrap();
        state.snapshot_hashes.extend(hashes);
        remove_unchanged_source(&state, &db).unwrap();
        assert_eq!(std::fs::read(wal).unwrap(), restored);
        assert_eq!(item_value(&snapshot), "1");
        assert_eq!(item_value(&db), "2");
    }

    #[test]
    fn sqlite_snapshot_keeps_a_later_commit_appended_to_an_existing_wal() {
        use std::io::Write;

        let (_temp, root) = temporary_path_root("snapshot-appended-wal");
        let appdata = root.join("appdata");
        let db = appdata.join("library.db");
        let live = root.join("open.db");
        let snapshot = root.join("snapshot.db");
        create_wal_sqlite_db(&db, "items", &[("a", "0")]);
        std::fs::write(&live, std::fs::read(&db).unwrap()).unwrap();
        let writer = Connection::open(&live).unwrap();
        writer
            .execute_batch("PRAGMA wal_autocheckpoint=0; UPDATE items SET v='1' WHERE k='a';")
            .unwrap();
        let wal = sqlite_companion_path(&db, "-wal");
        let first = std::fs::read(sqlite_companion_path(&live, "-wal")).unwrap();
        std::fs::write(&wal, &first).unwrap();
        writer.execute_batch("UPDATE items SET v='2' WHERE k='a';").unwrap();
        let second = std::fs::read(sqlite_companion_path(&live, "-wal")).unwrap();
        assert!(second.starts_with(&first) && second.len() > first.len());
        drop(writer);
        let hashes = snapshot::sqlite_database(&appdata, &db, &snapshot, &root, || {
            let mut file = OpenOptions::new().append(true).open(&wal).unwrap();
            file.write_all(&second[first.len()..]).unwrap();
            file.sync_all().unwrap();
        })
        .unwrap();
        let mut state = MigrationState::new(&appdata, None, None);
        state.snapshot_hashes.extend(hashes);
        remove_unchanged_source(&state, &db).unwrap();
        assert_eq!(item_value(&snapshot), "1");
        assert_eq!(std::fs::read(&wal).unwrap(), second);
        assert_eq!(item_value(&db), "2");
    }

    #[test]
    fn resumed_snapshots_never_apply_a_previous_rebase_journal_to_the_new_copy() {
        for relative in ["library.db", "profiles/default/collection.db"] {
            let (_temp, root) = temporary_path_root("snapshot-stale-journal");
            let appdata = root.join("appdata");
            let layout = Layout::new(&root.join("installed"));
            let src = appdata.join(relative);
            let dst = layout.staging_data.join(relative);
            std::fs::create_dir_all(src.parent().unwrap()).unwrap();
            std::fs::create_dir_all(&layout.staging_data).unwrap();
            let mut state = MigrationState::new(&appdata, None, None);
            Connection::open(&src)
                .unwrap()
                .execute_batch(
                    "CREATE TABLE items(v INTEGER, padding BLOB);
                 WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<300)
                 INSERT INTO items SELECT 2, zeroblob(512) FROM n;",
                )
                .unwrap();
            prepare_snapshots(&layout, &mut state, &mut ()).unwrap();
            // Simulate a crash during the transaction that rebases paths.
            let writer = Connection::open(&dst).unwrap();
            writer
                .execute_batch(
                    "PRAGMA journal_mode=DELETE; PRAGMA cache_size=1;
                 BEGIN IMMEDIATE; UPDATE items SET v=3;",
                )
                .unwrap();
            let sidecar = sqlite_companion_path(&dst, "-journal");
            let dirty = std::fs::read(&dst).unwrap();
            let journal = std::fs::read(&sidecar).unwrap();
            assert!(journal.len() > 512);
            drop(writer);
            std::fs::write(&dst, dirty).unwrap();
            std::fs::write(&sidecar, journal).unwrap();
            // The original changes before the next launch. A hot journal from
            // the old copy must not roll back these freshly captured pages.
            Connection::open(&src).unwrap().execute("UPDATE items SET v=4", []).unwrap();
            prepare_snapshots(&layout, &mut state, &mut ()).unwrap();
            let count: i64 = Connection::open(&dst)
                .unwrap()
                .query_row("SELECT count(*) FROM items WHERE v=4", [], |row| row.get(0))
                .unwrap();
            assert_eq!(count, 300, "{relative}");
            assert!(!sidecar.exists());
        }
    }

    #[test]
    fn stale_wal_and_index_are_discarded_before_creating_a_new_snapshot() {
        let (_temp, root) = temporary_path_root("snapshot-stale-wal");
        let appdata = root.join("appdata");
        let src = appdata.join("library.db");
        let dst = root.join("library.db");
        create_wal_sqlite_db(&src, "items", &[("a", "latest")]);
        for suffix in ["-wal", "-shm"] {
            std::fs::write(sqlite_companion_path(&dst, suffix), b"previous attempt").unwrap();
        }
        snapshot::sqlite_database(&appdata, &src, &dst, &root, || {
            for suffix in ["-wal", "-shm"] {
                assert!(!sqlite_companion_path(&dst, suffix).exists(), "{suffix}");
            }
        })
        .unwrap();
        assert_eq!(item_value(&dst), "latest");
    }

    #[test]
    fn sqlite_snapshot_recovers_a_restored_hot_journal_only_on_the_copy() {
        let (_temp, root) = temporary_path_root("snapshot-hot-journal");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&appdata).unwrap();
        let db = appdata.join("library.db");
        let live = root.join("open.db");
        let snapshot = root.join("snapshot.db");
        let writer = Connection::open(&live).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode=DELETE; PRAGMA cache_size=1;
             CREATE TABLE items(v INTEGER, padding BLOB);
             WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<300)
             INSERT INTO items SELECT 0, zeroblob(512) FROM n;",
            )
            .unwrap();
        let committed = std::fs::read(&live).unwrap();
        std::fs::write(&db, &committed).unwrap();
        probe_unopened_sqlite_files(&db).unwrap();
        writer.execute_batch("BEGIN; UPDATE items SET v=1;").unwrap();
        let dirty = std::fs::read(&live).unwrap();
        let journal = std::fs::read(sqlite_companion_path(&live, "-journal")).unwrap();
        assert_eq!(dirty.len(), committed.len());
        assert_ne!(dirty, committed);
        assert!(journal.len() > 512);
        drop(writer);
        std::fs::write(&db, &dirty).unwrap();
        let sidecar = sqlite_companion_path(&db, "-journal");
        std::fs::write(&sidecar, &journal).unwrap();
        let hashes = snapshot_sqlite_database(&appdata, &db, &snapshot, &root).unwrap();
        let uncommitted: i64 = Connection::open(&snapshot)
            .unwrap()
            .query_row("SELECT count(*) FROM items WHERE v=1", [], |row| row.get(0))
            .unwrap();
        assert_eq!(uncommitted, 0);
        assert_eq!(std::fs::read(&db).unwrap(), dirty);
        assert_eq!(std::fs::read(sidecar).unwrap(), journal);
        let mut state = MigrationState::new(&appdata, None, None);
        state.snapshot_hashes.extend(hashes);
        remove_unchanged_source(&state, &db).unwrap();
        assert!(!db.exists());
    }

    #[test]
    fn snapshot_uses_the_restored_schema_if_a_sync_precedes_fingerprinting() {
        use std::io::Write;

        for mode in ["WAL", "DELETE"] {
            let (_temp, root) = temporary_path_root("snapshot-sync-schema");
            let appdata = root.join("appdata");
            std::fs::create_dir_all(&appdata).unwrap();
            let db = appdata.join("library.db");
            let backup = root.join("backup.db");
            let snapshot = root.join("snapshot.db");
            for (path, column, value) in [(&db, "", ""), (&backup, ", note TEXT", ", 'important'")]
            {
                Connection::open(path)
                    .unwrap()
                    .execute_batch(&format!(
                        "PRAGMA journal_mode={mode};
                         CREATE TABLE items(k TEXT PRIMARY KEY, v TEXT{column});
                         INSERT INTO items VALUES('a', '1'{value});"
                    ))
                    .unwrap();
            }
            probe_unopened_sqlite_files(&db).unwrap();
            let restored = std::fs::read(&backup).unwrap();
            assert_eq!(std::fs::metadata(&db).unwrap().len(), restored.len() as u64);
            OpenOptions::new().write(true).open(&db).unwrap().write_all(&restored).unwrap();
            let mut state = MigrationState::new(&appdata, None, None);
            let hashes = snapshot_sqlite_database(&appdata, &db, &snapshot, &root).unwrap();
            state.snapshot_hashes.extend(hashes);
            remove_unchanged_source(&state, &db).unwrap();
            let note: String = Connection::open(&snapshot)
                .unwrap()
                .query_row("SELECT note FROM items WHERE k='a'", [], |row| row.get(0))
                .unwrap();
            assert_eq!(note, "important", "{mode}");
        }
    }

    #[test]
    fn cleanup_never_loses_a_legacy_write_after_verification() {
        let (_temp, root) = temporary_path_root("cleanup-write");
        let appdata = root.join("appdata");
        let db = appdata.join("library.db");
        create_wal_sqlite_db(&db, "items", &[("a", "1")]);
        let snapshot = root.join("snapshot.db");
        let mut state = MigrationState::new(&appdata, None, None);
        state
            .snapshot_hashes
            .extend(snapshot_sqlite_database(&appdata, &db, &snapshot, &root).unwrap());

        // A legacy writer knows nothing about the migration lock. Finish and close it
        // before cleanup gets a chance to probe for open handles.
        let mut attempted = false;
        let mut committed = false;
        remove_unchanged_source_with(&state, &db, None, || {
            attempted = true;
            if let Ok(writer) = Connection::open(&db) {
                writer.execute("UPDATE items SET v='2' WHERE k='a'", []).unwrap();
                committed = true;
            }
        })
        .unwrap();
        assert!(attempted);
        assert_eq!(item_value(&snapshot), "1");
        if committed {
            assert_eq!(item_value(&db), "2");
        } else {
            assert!(!db.exists());
        }
        #[cfg(windows)]
        assert!(!committed);
    }

    #[test]
    fn cleanup_keeps_legacy_database_when_a_published_sidecar_appears_late() {
        for suffix in SQLITE_COMPANION_SUFFIXES {
            let (_temp, root) = temporary_path_root("published-sidecar");
            let install = root.join("installed");
            let appdata = root.join("appdata");
            std::fs::create_dir_all(&install).unwrap();
            populate_bulk_appdata(&appdata);
            interrupt_before_switch(&install, &appdata);
            let layout = Layout::new(&install);
            let state = layout.read_state().unwrap();
            std::fs::rename(&layout.staging_data, &layout.adjacent).unwrap();
            let db = appdata.join("library.db");
            let original = std::fs::read(&db).unwrap();
            let companion = sqlite_companion_path(&layout.adjacent.join("library.db"), suffix);
            let guard = snapshot::lock_published_copy(&state, &layout.adjacent, &db)
                .unwrap()
                .expect("unchanged destination");
            // A sync client can restore a separate file even while the
            // destination database itself is locked against writes.
            remove_unchanged_source_with(&state, &db, Some(&guard), || {
                std::fs::write(&companion, b"synced during source verification").unwrap();
            })
            .unwrap();
            drop(guard);
            assert!(db.is_file(), "deleted original despite new {suffix}");
            assert_eq!(std::fs::read(&db).unwrap(), original);
            assert_eq!(std::fs::read(companion).unwrap(), b"synced during source verification");
        }
    }

    #[test]
    fn cleanup_keeps_the_entire_group_when_a_sidecar_appears_during_verification() {
        let (_temp, root) = temporary_path_root("new-sidecar");
        let appdata = root.join("appdata");
        let db = appdata.join("library.db");
        create_wal_sqlite_db(&db, "items", &[("a", "1")]);
        let mut state = MigrationState::new(&appdata, None, None);
        state.snapshot_hashes.extend(
            snapshot_sqlite_database(&appdata, &db, &root.join("snapshot.db"), &root).unwrap(),
        );
        let original = std::fs::read(&db).unwrap();
        let journal = sqlite_companion_path(&db, "-journal");
        remove_unchanged_source_with(&state, &db, None, || {
            std::fs::write(&journal, b"restored during migration").unwrap();
        })
        .unwrap();
        assert_eq!(std::fs::read(&db).unwrap(), original);
        assert_eq!(std::fs::read(journal).unwrap(), b"restored during migration");
    }

    #[cfg(windows)]
    #[test]
    fn sqlite_snapshot_can_hash_across_the_windows_lock_page() {
        let (_temp, root) = temporary_path_root("lock-page");
        let appdata = root.join("appdata");
        let db = appdata.join("library.db");
        create_wal_sqlite_db(&db, "items", &[("a", "1")]);
        // Extend the file beyond PENDING_BYTE without inserting a GiB of rows.
        let size = (1 << 30) + 8192;
        OpenOptions::new().write(true).open(&db).unwrap().set_len(size).unwrap();
        let snapshot = root.join("snapshot.db");
        let mut state = MigrationState::new(&appdata, None, None);
        state
            .snapshot_hashes
            .extend(snapshot_sqlite_database(&appdata, &db, &snapshot, &root).unwrap());
        assert_eq!(std::fs::metadata(&db).unwrap().len(), size);
        remove_unchanged_source(&state, &db).unwrap();
        assert!(!db.exists());
        let count: i64 = Connection::open(snapshot)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn cleanup_keeps_the_source_if_a_snapshotted_sidecar_disappears() {
        let (_temp, root) = temporary_path_root("missing-sidecar");
        let appdata = root.join("appdata");
        let db = appdata.join("library.db");
        create_wal_sqlite_db(&db, "items", &[("a", "1")]);
        let wal = sqlite_companion_path(&db, "-wal");
        std::fs::write(&wal, []).unwrap();
        let mut state = MigrationState::new(&appdata, None, None);
        let snapshot = root.join("snapshot.db");
        state
            .snapshot_hashes
            .extend(snapshot_sqlite_database(&appdata, &db, &snapshot, &root).unwrap());
        std::fs::remove_file(wal).unwrap();
        remove_unchanged_source(&state, &db).unwrap();
        assert!(db.is_file());
        assert_eq!(item_value(&snapshot), "1");
    }

    #[test]
    fn cleanup_of_an_offline_wal_snapshot_does_not_keep_the_old_database() {
        let (_temp, root) = temporary_path_root("offline-wal");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&appdata).unwrap();
        let db = appdata.join("library.db");
        let live = root.join("open.db");
        let writer = Connection::open(&live).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
             CREATE TABLE items(v INTEGER); INSERT INTO items VALUES(42);",
            )
            .unwrap();
        // Copy while the last writer is open to model an unclean shutdown.
        for suffix in ["", "-wal"] {
            std::fs::copy(sqlite_companion_path(&live, suffix), sqlite_companion_path(&db, suffix))
                .unwrap();
        }
        drop(writer);
        let snapshot = root.join("snapshot.db");
        let mut state = MigrationState::new(&appdata, None, None);
        state
            .snapshot_hashes
            .extend(snapshot_sqlite_database(&appdata, &db, &snapshot, &root).unwrap());
        remove_unchanged_source(&state, &db).unwrap();
        assert_eq!(
            Connection::open(snapshot)
                .unwrap()
                .query_row("SELECT v FROM items", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            42
        );
        assert!(!db.exists());
        for suffix in SQLITE_COMPANION_SUFFIXES {
            assert!(!sqlite_companion_path(&db, suffix).exists());
        }
    }

    #[test]
    fn resumed_cleanup_keeps_originals_when_the_published_snapshots_are_missing_or_changed() {
        for switched in [true, false] {
            let (_temp, root) = temporary_path_root("resume-changed-destination");
            let install = root.join("installed");
            let appdata = root.join("appdata");
            std::fs::create_dir_all(&install).unwrap();
            populate_bulk_appdata(&appdata);
            let profile = "profiles/default/profile.toml";
            let collection = "profiles/default/collection.db";
            std::fs::write(appdata.join(profile), b"version = 1\n").unwrap();
            create_wal_sqlite_db(&appdata.join(collection), "favorites", &[("old", "1")]);
            interrupt_before_switch(&install, &appdata);
            let layout = Layout::new(&install);
            let target = if switched {
                std::fs::rename(&layout.staging_data, &layout.adjacent).unwrap();
                &layout.adjacent
            } else {
                &layout.staging_data
            };
            let originals = [collection, profile, "library.db"].map(|name| {
                let path = appdata.join(name);
                let bytes = std::fs::read(&path).unwrap();
                (path, bytes)
            });
            std::fs::remove_file(target.join(collection)).unwrap();
            std::fs::write(target.join(profile), b"version = 2\n").unwrap();
            let wal = sqlite_companion_path(&target.join("library.db"), "-wal");
            std::fs::write(&wal, b"new journal").unwrap();
            assert_eq!(resume(&install, &appdata).unwrap(), MigrationOutcome::Migrated);
            for (path, bytes) in &originals {
                assert!(path.is_file(), "lost {} (switched={switched})", path.display());
                assert_eq!(std::fs::read(path).unwrap(), *bytes);
            }
            assert!(!appdata.join("config.toml").exists());
            assert!(!appdata.join(MARKER_FILE).exists());
            assert_eq!(std::fs::read(layout.adjacent.join(profile)).unwrap(), b"version = 2\n");
            assert_eq!(
                std::fs::read(layout.adjacent.join("library.db-wal")).unwrap(),
                b"new journal"
            );
        }
    }

    #[test]
    fn moving_does_not_publish_stale_copies_after_a_settings_or_profile_rename() {
        let (_temp, root) = temporary_path_root("resume-renamed-sources");
        let install = root.join("installed");
        let appdata = root.join("appdata");
        let layout = Layout::new(&install);
        let state = MigrationState::new(&appdata, None, None);
        std::fs::create_dir_all(appdata.join("profiles/old")).unwrap();
        std::fs::write(appdata.join("config.toml.bak"), b"version = 1\n").unwrap();
        std::fs::write(appdata.join("profiles/old/profile.toml"), b"version = 1\n").unwrap();
        create_wal_sqlite_db(
            &appdata.join("profiles/old/collection.db"),
            "favorites",
            &[("old", "1")],
        );
        std::fs::rename(appdata.join("profiles/old"), appdata.join("profiles/renamed")).unwrap();
        std::fs::create_dir_all(layout.staging_data.join("profiles/old")).unwrap();
        let stale = [
            "config.toml",
            "library.db",
            "library.db-shm",
            "profiles/old/profile.toml",
            "profiles/old/collection.db",
            "profiles/old/collection.db-journal",
            "profiles/old/collection.db-wal",
        ];
        for name in stale {
            std::fs::write(layout.staging_data.join(name), format!("incomplete {name}")).unwrap();
        }
        std::fs::write(layout.staging_data.join("profiles/old/score.db"), b"already moved")
            .unwrap();
        layout.write_state(&state).unwrap();
        write_marker(&appdata, &marker_for(&layout, &state)).unwrap();
        assert_eq!(resume(&install, &appdata).unwrap(), MigrationOutcome::Migrated);
        for name in stale {
            assert!(!layout.adjacent.join(name).exists(), "published stale {name}");
        }
        let recovered = std::fs::read_dir(&install)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name().unwrap().to_string_lossy().starts_with("bmz-recovered-snapshots-")
            })
            .unwrap();
        for name in stale {
            assert_eq!(
                std::fs::read_to_string(recovered.join(name)).unwrap(),
                format!("incomplete {name}")
            );
        }
        assert_eq!(
            std::fs::read(layout.adjacent.join("config.toml.bak")).unwrap(),
            b"version = 1\n"
        );
        assert_eq!(
            std::fs::read(layout.adjacent.join("profiles/old/score.db")).unwrap(),
            b"already moved"
        );
        assert!(layout.adjacent.join("profiles/renamed/collection.db").is_file());
        assert!(layout.adjacent.join("profiles/renamed/profile.toml").is_file());
    }

    #[test]
    fn resumed_cleanup_keeps_a_database_with_new_wal_frames() {
        let (_temp, root) = temporary_path_root("resume-changed-wal");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);
        interrupt_before_switch(&install_root, &appdata);
        let layout = Layout::new(&install_root);
        std::fs::rename(&layout.staging_data, &layout.adjacent).unwrap();

        let db = appdata.join("library.db");
        let original = std::fs::read(&db).unwrap();
        let writer = Connection::open(&db).unwrap();
        writer.execute("INSERT INTO items VALUES ('new', '2')", []).unwrap();
        assert_eq!(std::fs::read(&db).unwrap(), original);
        let wal = sqlite_companion_path(&db, "-wal");
        let wal_bytes = std::fs::read(&wal).unwrap();
        assert!(!wal_bytes.is_empty());

        assert_eq!(resume(&install_root, &appdata).unwrap(), MigrationOutcome::Migrated);
        assert_eq!(std::fs::read(&db).unwrap(), original);
        assert_eq!(std::fs::read(wal).unwrap(), wal_bytes);
        assert!(sqlite_companion_path(&db, "-shm").is_file());
        drop(writer);
        let count: i64 = Connection::open(&db)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 3);
        assert_bulk_data_in(&layout.adjacent);
    }

    #[test]
    fn legacy_commit_without_snapshot_hashes_never_removes_unverified_sources() {
        for missing_destination in [false, true] {
            let (_temp, root) = temporary_path_root("resume-legacy-state");
            let install_root = root.join("installed");
            let appdata = root.join("appdata");
            std::fs::create_dir_all(&install_root).unwrap();
            populate_bulk_appdata(&appdata);
            interrupt_before_switch(&install_root, &appdata);
            let layout = Layout::new(&install_root);
            let mut state = layout.read_state().unwrap();
            if missing_destination {
                state.destination_hashes.clear();
            } else {
                state.snapshot_hashes.clear();
            }
            layout.write_state(&state).unwrap();

            assert_eq!(resume(&install_root, &appdata).unwrap(), MigrationOutcome::Migrated);
            assert_eq!(std::fs::read(appdata.join("config.toml")).unwrap(), b"version = 1\n");
            assert!(appdata.join("library.db").is_file());
            assert!(!appdata.join(MARKER_FILE).exists());
            assert_bulk_data_in(&layout.adjacent);
        }
    }

    #[test]
    fn migrate_appdata_finishes_switch_interrupted_before_rename() {
        let (_temp, root) = temporary_path_root("resume-before-switch");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);

        interrupt_before_switch(&install_root, &appdata);
        assert!(!install_root.join("data").exists());
        assert!(appdata.join(MARKER_FILE).is_file());

        assert_eq!(resume(&install_root, &appdata).unwrap(), MigrationOutcome::Migrated);
        let data = install_root.join("data");
        assert_bulk_data_in(&data);
        assert!(!data.join(MIGRATION_ID_FILE).exists());
        assert!(!install_root.join(transfer::STAGING_DIR_NAME).exists());
        assert!(!appdata.exists());
    }

    #[test]
    fn migrate_appdata_finishes_cleanup_after_interrupted_commit() {
        let (_temp, root) = temporary_path_root("resume-after-switch");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);

        // `data`へ切り替えた直後、元の設定・DBと印を消す前に止まった状態を作る。
        interrupt_before_switch(&install_root, &appdata);
        let layout = Layout::new(&install_root);
        std::fs::rename(&layout.staging_data, &layout.adjacent).unwrap();

        assert_eq!(resume(&install_root, &appdata).unwrap(), MigrationOutcome::Migrated);
        assert!(!layout.staging.exists());
        assert!(!appdata.exists());
        assert_bulk_data_in(&layout.adjacent);
    }

    #[test]
    fn migrate_appdata_keeps_both_when_unrelated_data_dir_appears_before_switch() {
        let (_temp, root) = temporary_path_root("conflict-before-switch");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);

        interrupt_before_switch(&install_root, &appdata);
        let layout = Layout::new(&install_root);
        // 別のバージョンやユーザーの操作で`data`が作られた。
        std::fs::create_dir_all(&layout.adjacent).unwrap();
        std::fs::write(layout.adjacent.join("config.toml"), b"other").unwrap();

        let error = resume(&install_root, &appdata).unwrap_err();
        assert!(matches!(error, MigrationError::Incomplete(_)), "unexpected: {error:?}");
        // どちらも消さない。
        assert_eq!(std::fs::read(layout.adjacent.join("config.toml")).unwrap(), b"other");
        assert!(layout.staging_data.join("songs/ipfs/pack/big.ogg").is_file());
        assert!(layout.staging_data.join("profiles/default/score.db").is_file());
        assert_eq!(std::fs::read(appdata.join("config.toml")).unwrap(), b"version = 1\n");
        assert!(appdata.join(MARKER_FILE).is_file());
    }

    #[test]
    fn migrate_appdata_keeps_everything_when_data_dir_was_not_switched_by_this_migration() {
        let (_temp, root) = temporary_path_root("conflict-foreign-data");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);

        interrupt_before_switch(&install_root, &appdata);
        let layout = Layout::new(&install_root);
        // ステージングは無く、移行IDの合わない`data`だけがある。
        let elsewhere = root.join("moved-away");
        std::fs::rename(&layout.staging_data, &elsewhere).unwrap();
        std::fs::create_dir_all(&layout.adjacent).unwrap();
        std::fs::write(layout.adjacent.join(MIGRATION_ID_FILE), "another-id").unwrap();
        std::fs::write(layout.adjacent.join("config.toml"), b"other").unwrap();

        let error = resume(&install_root, &appdata).unwrap_err();
        assert!(matches!(error, MigrationError::Incomplete(_)), "unexpected: {error:?}");
        assert_eq!(std::fs::read(layout.adjacent.join("config.toml")).unwrap(), b"other");
        assert!(layout.staging.join("state.toml").is_file());
        assert_eq!(std::fs::read(appdata.join("config.toml")).unwrap(), b"version = 1\n");
        assert!(appdata.join("library.db").is_file());
        assert!(appdata.join(MARKER_FILE).is_file());
    }

    #[test]
    fn interrupted_migration_blocks_other_installations_and_appdata_users() {
        let (_temp, root) = temporary_path_root("block-other-install");
        let install_a = root.join("installed-a");
        let install_b = root.join("installed-b");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_a).unwrap();
        std::fs::create_dir_all(&install_b).unwrap();
        populate_bulk_appdata(&appdata);

        let options = TransferOptions {
            fail_after_files: Some(2),
            simulate_interruption: true,
            ..TransferOptions::default()
        };
        migrate_appdata_with(&install_a, &appdata, None, None, &mut (), options).unwrap_err();
        let marker = appdata.join(MARKER_FILE);
        assert!(marker.is_file());

        // 別のインストールBは移行を始めず、AppDataも使わない。
        let error = migrate_appdata_with(
            &install_b,
            &appdata,
            None,
            None,
            &mut (),
            TransferOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(error, MigrationError::Deferred(_)), "unexpected: {error:?}");
        assert!(std::fs::read_dir(&install_b).unwrap().next().is_none());

        // BのGUI・CLIの起動、BMZ_DATA_DIRでAppDataを指す起動は、共有ロックの後で止まる。
        let library_mtime =
            std::fs::metadata(appdata.join("library.db")).unwrap().modified().unwrap();
        let mut reached = false;
        let error = prepare_startup_app_paths_with(
            None,
            || {
                let _ = migrate_appdata_to_adjacent_data(&install_b, &appdata, None, None);
                Ok(())
            },
            || {
                Ok(AppPaths::from_dirs(
                    install_b.join("resources"),
                    appdata.clone(),
                    root.join("local/cache"),
                    root.join("local/logs"),
                ))
            },
            Duration::from_millis(40),
        )
        .map(|_| reached = true)
        .unwrap_err();
        assert!(!reached);
        let unfinished = error
            .chain()
            .find_map(|cause| cause.downcast_ref::<UnfinishedMigration>())
            .unwrap_or_else(|| panic!("unexpected startup error: {error:#}"));
        assert_eq!(unfinished.install_root.as_deref(), Some(install_a.as_path()));
        assert!(
            hold_data_dir_shared_lock(&AppPaths::from_dirs(
                install_b.join("resources"),
                appdata.clone(),
                root.join("local/cache"),
                root.join("local/logs"),
            ))
            .is_err()
        );
        assert_eq!(
            std::fs::metadata(appdata.join("library.db")).unwrap().modified().unwrap(),
            library_mtime
        );
        assert!(!root.join("local/logs").exists());

        // アンインストーラーの旧AppData削除も止まる。
        let error = bmz_updater::installer::purge_legacy_appdata(&appdata, &root.join("local"))
            .unwrap_err();
        assert!(format!("{error:#}").contains("unfinished"), "unexpected: {error:#}");
        assert!(appdata.join("config.toml").is_file());

        // Aが移行を終えると印は消え、Bの起動を止める物は無くなる。
        assert_eq!(resume(&install_a, &appdata).unwrap(), MigrationOutcome::Migrated);
        assert_bulk_data_in(&install_a.join("data"));
        assert!(unfinished_migration(&appdata).is_none());
    }

    #[test]
    fn stale_marker_is_ignored_but_unreachable_destination_blocks() {
        let (_temp, root) = temporary_path_root("stale-marker");
        let install_a = root.join("installed-a");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_a).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();

        // 作業用ディレクトリの無いインストール先を指す印は、切り替えか巻き戻しの後の残り。
        write_marker(
            &appdata,
            &MigrationMarker {
                id: "old".to_string(),
                install_root: install_a.clone(),
                started_at_unix: 0,
            },
        )
        .unwrap();
        assert!(unfinished_migration(&appdata).is_none());
        assert!(acquire_appdata_shared_lock(&appdata).is_ok());
        assert!(lock_data_dir_exclusively(&appdata).is_ok());

        // 確かめられないインストール先（外したドライブなど）を指す印は止める。
        write_marker(
            &appdata,
            &MigrationMarker {
                id: "gone".to_string(),
                install_root: root.join("unplugged-drive/BMZ Player"),
                started_at_unix: 0,
            },
        )
        .unwrap();
        assert!(unfinished_migration(&appdata).is_some());
        assert!(acquire_appdata_shared_lock(&appdata).is_err());
        assert!(lock_data_dir_exclusively(&appdata).is_err());
        let install_c = root.join("installed-c");
        std::fs::create_dir_all(&install_c).unwrap();
        assert!(matches!(resume(&install_c, &appdata).unwrap_err(), MigrationError::Deferred(_)));

        // 残っただけの印は、次の移行がロックを取ってから消す。
        write_marker(
            &appdata,
            &MigrationMarker {
                id: "old".to_string(),
                install_root: install_a.clone(),
                started_at_unix: 0,
            },
        )
        .unwrap();
        assert_eq!(resume(&install_c, &appdata).unwrap(), MigrationOutcome::Migrated);
        assert!(install_c.join("data/config.toml").is_file());
        assert!(!appdata.exists());
    }

    #[test]
    fn migrate_appdata_keeps_both_files_when_same_size_contents_differ() {
        for force_copy in [false, true] {
            let (_temp, root) = temporary_path_root("same-size-conflict");
            let install_root = root.join("installed");
            let appdata = root.join("appdata");
            std::fs::create_dir_all(&install_root).unwrap();
            populate_bulk_appdata(&appdata);

            let options = TransferOptions {
                force_copy,
                fail_after_files: Some(2),
                simulate_interruption: true,
                ..TransferOptions::default()
            };
            migrate_appdata_with(&install_root, &appdata, None, None, &mut (), options)
                .unwrap_err();
            let layout = Layout::new(&install_root);
            let staged = layout.staging_data.join("songs/ipfs/pack");
            std::fs::create_dir_all(&staged).unwrap();
            // 移動元と同じ12バイトで内容が違うファイル。
            std::fs::write(staged.join("song.bms"), b"#TITLE XXXX\n").unwrap();

            let error = migrate_appdata_with(
                &install_root,
                &appdata,
                None,
                None,
                &mut (),
                TransferOptions { force_copy, ..TransferOptions::default() },
            )
            .unwrap_err();
            assert!(matches!(error, MigrationError::Incomplete(_)), "unexpected: {error:?}");
            assert!(format!("{:#}", error.into_inner()).contains("differs"));
            assert_eq!(
                std::fs::read(appdata.join("songs/ipfs/pack/song.bms")).unwrap(),
                b"#TITLE test\n"
            );
            assert_eq!(std::fs::read(staged.join("song.bms")).unwrap(), b"#TITLE XXXX\n");
        }
    }

    #[test]
    fn migrate_appdata_keeps_marker_until_cleanup_finishes() {
        let (_temp, root) = temporary_path_root("marker-until-cleanup");
        let install_a = root.join("installed-a");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_a).unwrap();
        populate_bulk_appdata(&appdata);
        let layout = Layout::new(&install_a);

        // 切り替え後の後片付けで、元の設定・DBを消した後、作業用ディレクトリを消す前に失敗した。
        interrupt_before_switch(&install_a, &appdata);
        let options = TransferOptions { fail_cleanup: true, ..TransferOptions::default() };
        assert_eq!(
            migrate_appdata_with(&install_a, &appdata, None, None, &mut (), options).unwrap(),
            MigrationOutcome::Migrated
        );
        assert!(!appdata.join("config.toml").exists());
        assert!(layout.staging.join("state.toml").is_file());
        // 印は残り、他のインストールやBMZ_DATA_DIRで旧AppDataを使えない。
        assert!(appdata.join(MARKER_FILE).is_file());
        assert!(unfinished_migration(&appdata).is_some());
        assert!(acquire_appdata_shared_lock(&appdata).is_err());

        // 再開すると後片付けを終え、最後に印を消す。
        assert_eq!(resume(&install_a, &appdata).unwrap(), MigrationOutcome::Migrated);
        assert!(!layout.staging.exists());
        assert!(!appdata.exists());
        assert_bulk_data_in(&layout.adjacent);
    }

    #[test]
    fn leftover_marker_after_cleanup_never_deletes_new_appdata_files() {
        let (_temp, root) = temporary_path_root("marker-after-cleanup");
        let install_a = root.join("installed-a");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_a).unwrap();
        populate_bulk_appdata(&appdata);
        assert!(migrate_appdata_to_adjacent_data(&install_a, &appdata, None, None).unwrap());

        // 作業用ディレクトリを消した後、印を消す前に止まった。印は残っただけなので、
        // 別のインストールは旧AppDataを使い、新しい設定・DBを作れる。
        std::fs::create_dir_all(&appdata).unwrap();
        write_marker(
            &appdata,
            &MigrationMarker {
                id: "done".to_string(),
                install_root: install_a.clone(),
                started_at_unix: 0,
            },
        )
        .unwrap();
        assert!(unfinished_migration(&appdata).is_none());
        let guard = acquire_appdata_shared_lock(&appdata).unwrap();
        std::fs::write(appdata.join("config.toml"), b"from-b").unwrap();
        create_wal_sqlite_db(&appdata.join("library.db"), "items", &[("b", "1")]);
        drop(guard);

        // 元のインストールをもう一度起動しても、旧AppDataの新しいファイルは消さない。
        assert!(!migrate_appdata_to_adjacent_data(&install_a, &appdata, None, None).unwrap());
        assert_eq!(std::fs::read(appdata.join("config.toml")).unwrap(), b"from-b");
        assert!(appdata.join("library.db").is_file());
        assert_bulk_data_in(&install_a.join("data"));
    }

    #[test]
    fn empty_leftover_staging_is_not_an_unfinished_migration() {
        let (_temp, root) = temporary_path_root("leftover-staging");
        let install_a = root.join("installed-a");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_a).unwrap();
        populate_bulk_appdata(&appdata);
        let layout = Layout::new(&install_a);
        // 状態を書く前に止まった跡。ファイルは何も入っていない。
        std::fs::create_dir_all(&layout.staging_data).unwrap();
        write_marker(
            &appdata,
            &MigrationMarker {
                id: "old".to_string(),
                install_root: install_a.clone(),
                started_at_unix: 0,
            },
        )
        .unwrap();
        assert!(unfinished_migration(&appdata).is_none());

        assert!(migrate_appdata_to_adjacent_data(&install_a, &appdata, None, None).unwrap());
        assert_bulk_data_in(&layout.adjacent);
        assert!(!layout.staging.exists());
        assert!(!appdata.exists());
    }

    /// 日本語・韓国語・中国語の名前で、ASCIIの接尾辞と比べる位置が文字の途中になるファイル。
    fn populate_cjk_names(appdata: &Path) {
        let songs = appdata.join("songs/日本語の曲");
        std::fs::create_dir_all(&songs).unwrap();
        create_wal_sqlite_db(&songs.join("日本語.db"), "t", &[("a", "1")]);
        std::fs::write(songs.join("日本語"), b"plain").unwrap();
        std::fs::write(songs.join("日本語-wal"), b"not a wal").unwrap();
        std::fs::write(songs.join("한국어"), b"korean").unwrap();
        std::fs::write(songs.join("한국어.sqlite"), b"not sqlite").unwrap();
        std::fs::write(songs.join("中文字"), b"chinese").unwrap();
        std::fs::write(songs.join("中文字-journal"), b"j").unwrap();
        // `library.db-wal`・`collection.db-wal`と同じバイト数で、その位置が文字の途中になる名前。
        std::fs::write(appdata.join("あいうえab"), b"root").unwrap();
        std::fs::create_dir_all(appdata.join("profiles/default")).unwrap();
        std::fs::write(appdata.join("profiles/default/あいうえおab"), b"profile").unwrap();
    }

    fn assert_cjk_names_in(data: &Path) {
        let songs = data.join("songs/日本語の曲");
        let db =
            Connection::open_with_flags(songs.join("日本語.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let value: String =
            db.query_row("SELECT v FROM t WHERE k = 'wal_only'", [], |r| r.get(0)).unwrap();
        assert_eq!(value, "from_wal");
        assert_eq!(std::fs::read(songs.join("日本語")).unwrap(), b"plain");
        assert_eq!(std::fs::read(songs.join("日本語-wal")).unwrap(), b"not a wal");
        assert_eq!(std::fs::read(songs.join("한국어")).unwrap(), b"korean");
        assert_eq!(std::fs::read(songs.join("한국어.sqlite")).unwrap(), b"not sqlite");
        assert_eq!(std::fs::read(songs.join("中文字")).unwrap(), b"chinese");
        assert_eq!(std::fs::read(songs.join("中文字-journal")).unwrap(), b"j");
        assert_eq!(std::fs::read(data.join("あいうえab")).unwrap(), b"root");
        assert_eq!(std::fs::read(data.join("profiles/default/あいうえおab")).unwrap(), b"profile");
    }

    #[test]
    fn migrate_appdata_handles_cjk_file_names_without_panicking() {
        let (_temp, root) = temporary_path_root("cjk-scan");
        let appdata = root.join("appdata");
        populate_cjk_names(&appdata);
        let layout = Layout::new(&root.join("installed"));
        let state = MigrationState::new(&appdata, None, None);
        let scan = scan_roots(&layout.roots(&state), true).unwrap();
        assert_eq!(scan.sqlite_databases, vec![appdata.join("songs/日本語の曲/日本語.db")]);

        for force_copy in [false, true] {
            let (_temp, root) = temporary_path_root("cjk-move");
            let install_root = root.join("installed");
            let appdata = root.join("appdata");
            std::fs::create_dir_all(&install_root).unwrap();
            std::fs::create_dir_all(&appdata).unwrap();
            std::fs::write(appdata.join("config.toml"), b"version = 1\n").unwrap();
            populate_cjk_names(&appdata);

            // 途中で失敗して巻き戻し、記録を消してからもう一度移す。
            let failing = TransferOptions {
                force_copy,
                fail_after_files: Some(3),
                ..TransferOptions::default()
            };
            let error = migrate_appdata_with(&install_root, &appdata, None, None, &mut (), failing)
                .unwrap_err();
            assert!(matches!(error, MigrationError::Failed(_)), "unexpected: {error:?}");
            assert_cjk_names_in(&appdata);
            std::fs::remove_file(appdata.join(FAILURE_RECORD_FILE)).unwrap();

            let options = TransferOptions { force_copy, ..TransferOptions::default() };
            assert_eq!(
                migrate_appdata_with(&install_root, &appdata, None, None, &mut (), options)
                    .unwrap(),
                MigrationOutcome::Migrated
            );
            assert_cjk_names_in(&install_root.join("data"));
        }
    }

    #[test]
    fn migrate_appdata_skips_sqlite_handling_for_non_sqlite_db_files() {
        let (_temp, root) = temporary_path_root("thumbs-db");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(appdata.join("skins/s")).unwrap();
        std::fs::write(appdata.join("skins/s/Thumbs.db"), b"thumbs").unwrap();
        create_wal_sqlite_db(&appdata.join("skins/s/cache.sqlite"), "t", &[("a", "1")]);
        std::fs::write(appdata.join("skins/s/notes.db-wal"), b"orphan").unwrap();

        let layout = Layout::new(&root.join("installed"));
        let state = MigrationState::new(&appdata, None, None);
        let scan = scan_roots(&layout.roots(&state), true).unwrap();
        assert_eq!(scan.sqlite_databases, vec![appdata.join("skins/s/cache.sqlite")]);
    }

    #[test]
    fn leftover_staging_that_gains_state_under_lock_is_resumed_not_deleted() {
        let (_temp, root) = temporary_path_root("leftover-race");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);
        let layout = Layout::new(&install_root);
        // 状態を書く前に止まった跡に見える、空の作業用ディレクトリ。
        std::fs::create_dir_all(&layout.staging_data).unwrap();

        // 確かめてからロックを取るまでの間に、別の起動が同じAppDataの移行を始め、少し移して止まった。
        fn start_other_migration(layout: &Layout, appdata: &Path) {
            layout.write_state(&MigrationState::new(appdata, None, None)).unwrap();
            std::fs::create_dir_all(layout.staging_data.join("songs")).unwrap();
            std::fs::write(layout.staging_data.join("songs/moved.bms"), b"moved").unwrap();
        }
        let options = TransferOptions {
            after_leftover_staging_lock: Some(start_other_migration),
            ..TransferOptions::default()
        };
        let outcome =
            migrate_appdata_with(&install_root, &appdata, None, None, &mut (), options).unwrap();

        // 作業用ディレクトリを消さず、新しい移行も始めずに、その移行の続きとして移し終える。
        assert_eq!(outcome, MigrationOutcome::Migrated);
        assert_eq!(std::fs::read(layout.adjacent.join("songs/moved.bms")).unwrap(), b"moved");
        assert_bulk_data_in(&layout.adjacent);
        assert!(!layout.staging.exists());
        assert!(!appdata.exists());
    }

    #[test]
    fn path_overrides_skip_migration_but_protect_adjacent_data_creation() {
        use super::super::PathOverrides;

        let (_temp, root) = temporary_path_root("shared-overrides");
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let skip = || panic!("overrides must not start a migration");
        for overrides in [
            PathOverrides { cache: Some(root.join("cache")), ..Default::default() },
            PathOverrides { logs: Some(root.join("logs")), ..Default::default() },
            PathOverrides { data: Some(install.join("data")), ..Default::default() },
            PathOverrides { data: Some(install.join("data/user")), ..Default::default() },
        ] {
            let owner = prepare_installation(&install, &overrides, skip).unwrap().unwrap();
            assert!(claim_installation(&install).is_err());
            assert!(prepare_installation(&install, &overrides, skip).is_err());
            let other = PathOverrides { data: Some(root.join("data")), ..Default::default() };
            assert!(prepare_installation(&install, &other, skip).unwrap().is_none());
            drop(owner);
        }
        assert!(!install.join("data").exists());
    }

    #[test]
    fn overrides_cannot_create_data_after_an_interrupted_switch() {
        use super::super::PathOverrides;

        let (_temp, root) = temporary_path_root("shared-interrupted");
        let install = root.join("install");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install).unwrap();
        populate_bulk_appdata(&appdata);
        interrupt_before_switch(&install, &appdata);

        for overrides in [
            PathOverrides { cache: Some(root.join("cache")), ..Default::default() },
            PathOverrides { logs: Some(root.join("logs")), ..Default::default() },
            PathOverrides { data: Some(install.join("data")), ..Default::default() },
        ] {
            let result =
                prepare_installation(&install, &overrides, || panic!("migration disabled"));
            assert!(result.is_err());
            assert!(!install.join("data").exists());
        }
        let owner = prepare_installation(&install, &PathOverrides::default(), || {
            assert_eq!(resume(&install, &appdata).unwrap(), MigrationOutcome::Migrated);
            Ok(())
        })
        .unwrap();
        assert!(owner.is_some());
        assert_bulk_data_in(&install.join("data"));
    }

    #[test]
    fn first_startup_keeps_the_installation_until_the_data_directory_is_locked() {
        let (_temp, install) = temporary_path_root("first-start");
        std::fs::create_dir_all(&install).unwrap();
        let data = install.join("data");
        let (_, guard) = prepare_startup_app_paths_with(
            None,
            || claim_installation(&install),
            || {
                if !data.exists() {
                    assert!(claim_installation(&install).is_err());
                }
                Ok(AppPaths::from_dirs(
                    install.join("resources"),
                    data.clone(),
                    data.join("cache"),
                    data.join("logs"),
                ))
            },
            Duration::ZERO,
        )
        .unwrap();
        assert!(guard.is_some() && data.is_dir());
        assert!(!install.join(MIGRATION_LOCK_FILE).exists());
        assert!(claim_installation(&install).unwrap().is_none());
    }

    #[test]
    fn concurrent_users_cannot_prune_staging_before_the_first_state_write() {
        fn try_other_users(layout: &Layout, _: &Path) {
            // Reproduce the interval between create_dir and write_state while
            // the first startup still owns its migration locks.
            let other = layout.install_root.parent().unwrap().join("other-appdata");
            for (staged, populated) in [(false, false), (true, false), (true, true)] {
                if staged {
                    std::fs::create_dir_all(&layout.staging).unwrap();
                }
                if populated {
                    populate_bulk_appdata(&other);
                }
                let result = prepare_startup_app_paths_with(
                    None,
                    || {
                        let owner = claim_installation(&layout.install_root)?;
                        let _ = migrate_appdata_with(
                            &layout.install_root,
                            &other,
                            None,
                            None,
                            &mut (),
                            TransferOptions::default(),
                        );
                        Ok(owner)
                    },
                    || panic!("another user's startup could create an empty data directory"),
                    Duration::ZERO,
                );
                assert!(result.is_err());
                assert_eq!(layout.staging.is_dir(), staged);
                assert!(!layout.adjacent.exists());
                assert!(!other.join(FAILURE_RECORD_FILE).exists());
            }
            std::fs::remove_dir(&layout.staging).unwrap();
        }
        let (_temp, root) = temporary_path_root("shared-staging");
        let install = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install).unwrap();
        populate_bulk_appdata(&appdata);
        let options =
            TransferOptions { before_create_staging: Some(try_other_users), ..Default::default() };
        let owner = claim_installation(&install).unwrap().unwrap();
        let outcome =
            migrate_appdata_with(&install, &appdata, None, None, &mut (), options).unwrap();
        drop(owner);
        assert!(!install.join(MIGRATION_LOCK_FILE).exists());
        assert_eq!(outcome, MigrationOutcome::Migrated);
        assert_bulk_data_in(&install.join("data"));
        assert_bulk_data_in(&root.join("other-appdata"));
    }

    #[test]
    fn staging_created_by_another_start_is_never_deleted() {
        let (_temp, root) = temporary_path_root("staging-exists");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);
        let layout = Layout::new(&install_root);

        // 確かめた後、作る直前に、別のユーザーのAppDataから同じインストール先へ移し始めた。
        fn start_other_user_migration(layout: &Layout, _appdata: &Path) {
            let other = layout.install_root.parent().unwrap().join("other-appdata");
            std::fs::create_dir_all(layout.staging_data.join("songs")).unwrap();
            layout.write_state(&MigrationState::new(&other, None, None)).unwrap();
            std::fs::write(layout.staging_data.join("songs/other.bms"), b"other").unwrap();
        }
        let options = TransferOptions {
            before_create_staging: Some(start_other_user_migration),
            ..TransferOptions::default()
        };
        let error = migrate_appdata_with(&install_root, &appdata, None, None, &mut (), options)
            .unwrap_err();

        // 他の起動の作業用ディレクトリは消さず、失敗としても記録せずに次回へ回す。
        assert!(matches!(error, MigrationError::Deferred(_)), "unexpected: {error:?}");
        assert_eq!(std::fs::read(layout.staging_data.join("songs/other.bms")).unwrap(), b"other");
        assert!(layout.staging.join("state.toml").is_file());
        assert!(!appdata.join(FAILURE_RECORD_FILE).exists());
        assert!(!appdata.join(MARKER_FILE).exists());
        assert_bulk_data_in(&appdata);
    }

    #[test]
    fn new_staging_marker_is_removed_only_after_staging() {
        let (_temp, root) = temporary_path_root("discard-staging");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        std::fs::create_dir_all(&appdata).unwrap();
        let layout = Layout::new(&install_root);
        let state = MigrationState::new(&appdata, None, None);
        write_marker(&appdata, &marker_for(&layout, &state)).unwrap();

        // 作業用ディレクトリを消せないときは、印を残す。
        std::fs::write(&layout.staging, b"not a directory").unwrap();
        assert!(discard_new_staging(&layout, &state).is_err());
        assert!(appdata.join(MARKER_FILE).is_file());

        std::fs::remove_file(&layout.staging).unwrap();
        std::fs::create_dir_all(&layout.staging_data).unwrap();
        layout.write_state(&state).unwrap();
        discard_new_staging(&layout, &state).unwrap();
        assert!(!layout.staging.exists());
        assert!(!appdata.join(MARKER_FILE).exists());
    }

    #[test]
    fn failed_snapshot_removes_new_staging_and_marker() {
        let (_temp, root) = temporary_path_root("snapshot-failure");
        let install_root = root.join("installed");
        let appdata = root.join("appdata");
        std::fs::create_dir_all(&install_root).unwrap();
        populate_bulk_appdata(&appdata);
        // 付け替えで読めない設定。複製を作る段階で失敗する。
        std::fs::write(appdata.join("config.toml"), b"[broken").unwrap();

        let error = migrate_appdata_with(
            &install_root,
            &appdata,
            None,
            None,
            &mut (),
            TransferOptions::default(),
        )
        .unwrap_err();
        assert!(matches!(error, MigrationError::Failed(_)), "unexpected: {error:?}");
        assert!(std::fs::read_dir(&install_root).unwrap().next().is_none());
        assert!(!appdata.join(MARKER_FILE).exists());
        assert!(appdata.join(FAILURE_RECORD_FILE).is_file());
        assert_eq!(std::fs::read(appdata.join("config.toml")).unwrap(), b"[broken");
    }

    fn set_read_only(path: &Path, read_only: bool) {
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(read_only);
        std::fs::set_permissions(path, permissions).unwrap();
    }

    #[test]
    fn migrating_a_read_only_library_finishes_cleanup_even_if_the_original_must_be_kept() {
        let (_temp, root) = temporary_path_root("read-only-library");
        let install = root.join("installed");
        let appdata = root.join("appdata");
        let library = appdata.join("library.db");
        std::fs::create_dir_all(&install).unwrap();
        create_wal_sqlite_db(&library, "items", &[("a", "library")]);
        set_read_only(&library, true);

        let outcome = migrate_appdata_with(
            &install,
            &appdata,
            None,
            None,
            &mut (),
            TransferOptions::default(),
        )
        .unwrap();
        assert_eq!(outcome, MigrationOutcome::Migrated);
        assert_eq!(item_value(&install.join("data/library.db")), "library");
        assert!(!install.join(transfer::STAGING_DIR_NAME).exists());
        assert!(!appdata.join(MARKER_FILE).exists());
        if library.exists() {
            assert!(std::fs::metadata(&library).unwrap().permissions().readonly());
            assert_eq!(item_value(&library), "library");
            set_read_only(&library, false);
        }
    }

    #[test]
    fn refreshing_a_staged_hard_link_keeps_the_source_read_only() {
        let (_temp, root) = temporary_path_root("settings-hard-link");
        let src = root.join("config.toml");
        let dst = root.join("data/config.toml");
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::write(&src, b"version = 1").unwrap();
        std::fs::hard_link(&src, &dst).unwrap();
        set_read_only(&src, true);
        // Some Windows filesystems cannot unlink a read-only hard link.
        if copy_small_file(&src, &dst).is_ok() {
            std::fs::write(&dst, b"version = 2").unwrap();
        }
        assert_eq!(std::fs::read(&src).unwrap(), b"version = 1");
        assert!(std::fs::metadata(&src).unwrap().permissions().readonly());
        set_read_only(&src, false);
    }

    #[test]
    fn moving_replaces_interrupted_read_only_setting_copies() {
        check_interrupted_read_only_settings(Phase::Moving);
    }

    #[test]
    fn rolling_back_discards_only_the_read_only_setting_copies() {
        check_interrupted_read_only_settings(Phase::RollingBack);
    }

    fn check_interrupted_read_only_settings(phase: Phase) {
        let (_temp, root) = temporary_path_root("interrupted-read-only-settings");
        let install = root.join("installed");
        let appdata = root.join("appdata");
        let layout = Layout::new(&install);
        let mut state = MigrationState::new(&appdata, None, None);
        state.phase = phase;
        let settings = ["config.toml", "profiles/default/profile.toml"];
        // The previous run stopped between CopyFile and making the copies writable.
        for dir in [&appdata, &layout.staging_data] {
            std::fs::create_dir_all(dir.join("profiles/default")).unwrap();
            for name in settings {
                let path = dir.join(name);
                let bytes = if dir == &appdata { "version = 1\n" } else { "partial" };
                std::fs::write(&path, bytes).unwrap();
                set_read_only(&path, true);
            }
        }
        layout.write_state(&state).unwrap();
        write_marker(&appdata, &marker_for(&layout, &state)).unwrap();
        let outcome = resume(&install, &appdata);
        if phase == Phase::Moving {
            assert_eq!(outcome.unwrap(), MigrationOutcome::Migrated);
            for name in settings {
                let path = layout.adjacent.join(name);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), "version = 1\n");
                assert!(!std::fs::metadata(&path).unwrap().permissions().readonly());
            }
        } else {
            assert!(matches!(outcome, Err(MigrationError::Failed(_))), "{outcome:?}");
            assert!(!layout.adjacent.exists());
        }
        assert!(!layout.staging.exists());
        for name in settings {
            let source = appdata.join(name);
            if phase == Phase::RollingBack || source.exists() {
                assert_eq!(std::fs::read_to_string(&source).unwrap(), "version = 1\n");
                assert!(std::fs::metadata(&source).unwrap().permissions().readonly());
                set_read_only(&source, false);
            }
        }
    }

    #[test]
    fn migrate_appdata_moves_read_only_settings_and_databases() {
        for force_copy in [false, true] {
            let (_temp, root) = temporary_path_root("read-only");
            let install_root = root.join("installed");
            let appdata = root.join("appdata");
            std::fs::create_dir_all(&install_root).unwrap();
            populate_bulk_appdata(&appdata);
            // 付け替えで書き直す設定。読み取り専用でも複製側には書ける。
            let appdata_norm = normalize_library_path(&appdata.to_string_lossy());
            let expected_root = format!(
                "{}/songs/ipfs",
                normalize_library_path(&install_root.join("data").to_string_lossy())
            );
            std::fs::write(
                appdata.join("config.toml"),
                format!(
                    "version = 1\n\n[songs]\nroots = [{{ path = \"{appdata_norm}/songs/ipfs\" }}]\n"
                ),
            )
            .unwrap();
            std::fs::write(
                appdata.join("profiles/default/profile.toml"),
                format!("version = 1\n\n[system_sound]\nse_dir = \"{appdata_norm}/se\"\n"),
            )
            .unwrap();
            for path in
                ["config.toml", "profiles/default/profile.toml", "profiles/default/score.db"]
            {
                set_read_only(&appdata.join(path), true);
            }

            let options = TransferOptions { force_copy, ..TransferOptions::default() };
            let outcome =
                migrate_appdata_with(&install_root, &appdata, None, None, &mut (), options)
                    .unwrap_or_else(|error| panic!("force_copy={force_copy}: {error:?}"));
            assert_eq!(outcome, MigrationOutcome::Migrated);
            let data = install_root.join("data");
            let config = std::fs::read_to_string(data.join("config.toml")).unwrap();
            assert!(config.contains(&expected_root), "{config}");
            let profile =
                std::fs::read_to_string(data.join("profiles/default/profile.toml")).unwrap();
            assert!(!profile.contains(&appdata_norm), "{profile}");
            let score = Connection::open_with_flags(
                data.join("profiles/default/score.db"),
                OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            let value: String = score
                .query_row("SELECT v FROM scores WHERE k = 'wal_only'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(value, "from_wal");
            drop(score);
            assert!(!appdata.join(MARKER_FILE).exists());
            assert!(!install_root.join(transfer::STAGING_DIR_NAME).exists());
            for original in ["config.toml", "profiles/default/profile.toml"] {
                let path = appdata.join(original);
                if cfg!(windows) && path.exists() {
                    assert!(std::fs::metadata(&path).unwrap().permissions().readonly());
                    set_read_only(&path, false);
                } else {
                    assert!(!path.exists());
                }
            }
            assert!(!appdata.join("profiles/default/score.db").exists());
            if data.join("profiles/default/score.db").exists() {
                set_read_only(&data.join("profiles/default/score.db"), false);
            }
        }
    }

    #[test]
    fn migrate_appdata_moves_files_whose_names_leave_no_room_for_a_suffix() {
        // 240文字は多くのファイルシステムで使えるが、後ろに一時ファイルの接尾辞を付けると上限を超える。
        let long_name = format!("{}.ogg", "a".repeat(236));
        for force_copy in [false, true] {
            let (_temp, root) = temporary_path_root("long-name");
            let install_root = root.join("installed");
            let appdata = root.join("appdata");
            std::fs::create_dir_all(&install_root).unwrap();
            populate_bulk_appdata(&appdata);
            // `profiles/<id>/`はファイル単位で移すので、同じドライブでも一時ファイルを扱う。
            std::fs::write(appdata.join("profiles/default").join(&long_name), b"profile").unwrap();
            std::fs::write(appdata.join("songs/ipfs/pack").join(&long_name), b"song").unwrap();

            // 途中で失敗して巻き戻し、記録を消してからもう一度移す。
            let failing = TransferOptions {
                force_copy,
                fail_after_files: Some(4),
                ..TransferOptions::default()
            };
            let error = migrate_appdata_with(&install_root, &appdata, None, None, &mut (), failing)
                .unwrap_err();
            assert!(matches!(error, MigrationError::Failed(_)), "unexpected: {error:?}");
            assert!(std::fs::read_dir(&install_root).unwrap().next().is_none());
            assert_bulk_data_in(&appdata);
            std::fs::remove_file(appdata.join(FAILURE_RECORD_FILE)).unwrap();

            let options = TransferOptions { force_copy, ..TransferOptions::default() };
            assert_eq!(
                migrate_appdata_with(&install_root, &appdata, None, None, &mut (), options)
                    .unwrap_or_else(|error| panic!("force_copy={force_copy}: {error:?}")),
                MigrationOutcome::Migrated
            );
            let data = install_root.join("data");
            assert_bulk_data_in(&data);
            assert_eq!(
                std::fs::read(data.join("profiles/default").join(&long_name)).unwrap(),
                b"profile"
            );
            assert_eq!(
                std::fs::read(data.join("songs/ipfs/pack").join(&long_name)).unwrap(),
                b"song"
            );
            assert!(!appdata.exists());
        }
    }
}
