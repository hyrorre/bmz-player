use std::collections::HashSet;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use bmz_updater::manifest::reject_link;
use rusqlite::{Connection, OpenFlags};

use super::{
    AppPaths, DATA_PATH_PREFIX, has_existing_user_data, is_writable_install_root,
    normalize_library_path, normalize_path_lexically, platform_data_dir, same_path,
};

const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";
pub const APPDATA_MIGRATION_LOCK_FILE: &str = bmz_updater::installer::APPDATA_MIGRATION_LOCK_FILE;
const MIGRATION_LOCK_FILE: &str = APPDATA_MIGRATION_LOCK_FILE;
const SHARED_LOCK_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
const SHARED_LOCK_POLL_INTERVAL: Duration = Duration::from_millis(25);
const SQLITE_COMPANION_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];
const SKIN_SLOT_KEYS: [&str; 14] = [
    "select",
    "decide",
    "play4",
    "play5",
    "play6",
    "play7",
    "play8",
    "play9",
    "play10",
    "play14",
    "battle5",
    "battle7",
    "result",
    "course_result",
];

/// Holds a shared OS file lock on the active data directory (`data/` or legacy AppData) while
/// this process is running, coordinating with concurrent AppData migration and installer data
/// purge (`bmz-updater --purge-installer-data` / `--purge-legacy-appdata`).
///
/// Startup lock order is always:
/// 1. `updater/instance.lock` (shared, via `bmz_player::update::startup_guard()`) for packaged
///    binaries and updater state;
/// 2. `<data_dir>/.bmz-data-migration.lock` (shared, held by this guard) for user data.
///
/// `bmz_updater::installer::purge_installer_data()` acquires exclusive locks in the same order
/// using non-blocking `try_lock()`, preventing deadlocks while blocking deletion whenever any
/// BMZ Player process is starting or running against either the installation or its data dir.
#[derive(Debug)]
pub struct AppDataUseGuard {
    _file: File,
}

/// For writable Windows installer installations without env overrides, migrate existing
/// legacy AppData (`%APPDATA%\BMZ Player` + `%LOCALAPPDATA%\BMZ Player\{cache,logs}`) into
/// an adjacent `data/` directory before opening any database.
///
/// The migration acquires an exclusive AppData migration lock, rejects symlinks and Windows
/// reparse points, snapshots SQLite databases consistently via `VACUUM INTO` + integrity check,
/// rebases only AppData-internal absolute paths inside the staged copies, and atomically
/// renames the staging directory to `data/`. Source AppData directories are preserved intact.
pub fn migrate_installer_appdata_if_needed() {
    #[cfg(windows)]
    {
        use bmz_updater::manifest::PackageKind;

        if super::env_path("BMZ_DATA_DIR").is_some()
            || super::env_path("BMZ_CACHE_DIR").is_some()
            || super::env_path("BMZ_LOGS_DIR").is_some()
        {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        let Some(root) = exe.parent() else { return };
        let Ok(Some(manifest)) = bmz_updater::manifest::PackageManifest::read_optional(root) else {
            return;
        };
        if manifest.kind != PackageKind::Installer {
            return;
        }
        let Some(appdata) = platform_data_dir() else { return };
        let cache = super::platform_cache_dir();
        let logs = super::platform_logs_dir();
        if let Err(error) =
            migrate_appdata_to_adjacent_data(root, &appdata, cache.as_deref(), logs.as_deref())
        {
            crate::stdio::stderr_line(format_args!(
                "Warning: could not migrate legacy AppData into adjacent data/: {error:#}; continuing with AppData"
            ));
        }
    }
}

/// Resolve startup `AppPaths`, running automatic legacy AppData migration when applicable,
/// and acquire a shared lock (`.bmz-data-migration.lock`) on the resolved `data_dir`
/// (whether adjacent `data/`, legacy AppData, or an env-overridden directory).
///
/// If another process currently holds an exclusive lock (e.g. an ongoing migration or
/// uninstaller data purge), waits briefly for it to finish and re-resolves `AppPaths` so a
/// newly created adjacent `data/` directory is picked up cleanly. If the shared lock still
/// cannot be acquired, returns `Err` so startup aborts *before* opening any config, log, or DB.
pub fn prepare_startup_app_paths(
    restart_paths: Option<AppPaths>,
) -> Result<(AppPaths, Option<AppDataUseGuard>)> {
    prepare_startup_app_paths_with(
        restart_paths,
        migrate_installer_appdata_if_needed,
        super::resolve_app_paths,
        SHARED_LOCK_WAIT_TIMEOUT,
    )
}

fn prepare_startup_app_paths_with(
    restart_paths: Option<AppPaths>,
    mut run_migration: impl FnMut(),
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

    run_migration();
    loop {
        let paths = resolve_paths()?;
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
        Ok(()) => Ok(AppDataUseGuard { _file: file }),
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
    let lock_path = appdata_dir.join(MIGRATION_LOCK_FILE);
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
        Err(TryLockError::WouldBlock) => {
            bail!(
                "legacy AppData {} is in use by another process or migration",
                appdata_dir.display()
            )
        }
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("failed to lock {}", lock_path.display()))
        }
    }
}

pub(crate) fn migrate_appdata_to_adjacent_data(
    install_root: &Path,
    appdata_dir: &Path,
    legacy_cache_dir: Option<&Path>,
    legacy_logs_dir: Option<&Path>,
) -> Result<bool> {
    reject_link(install_root)?;
    let adjacent = install_root.join("data");
    reject_link(&adjacent)?;
    if adjacent.try_exists()? {
        // Never overwrite or auto-merge into an existing adjacent data directory.
        return Ok(false);
    }
    if !appdata_dir.try_exists()? {
        return Ok(false);
    }
    reject_link(appdata_dir)?;
    if !has_existing_user_data(appdata_dir) {
        return Ok(false);
    }
    if !is_writable_install_root(install_root) {
        return Ok(false);
    }

    let _migration_lock = acquire_appdata_migration_lock(appdata_dir)?;

    let cache_dir = legacy_cache_dir.filter(|dir| *dir != appdata_dir.join("cache"));
    let logs_dir = legacy_logs_dir.filter(|dir| *dir != appdata_dir.join("logs"));
    if let Some(cache) = cache_dir
        && cache.try_exists()?
    {
        reject_link(cache)?;
    }
    if let Some(logs) = logs_dir
        && logs.try_exists()?
    {
        reject_link(logs)?;
    }

    // Fail fast before copying large assets if any link/reparse point or open SQLite DB is found.
    preflight_source_dir(appdata_dir)?;
    if let Some(cache) = cache_dir
        && cache.is_dir()
    {
        preflight_source_dir(cache)?;
    }
    if let Some(logs) = logs_dir
        && logs.is_dir()
    {
        preflight_source_dir(logs)?;
    }

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let staging = install_root.join(format!(".bmz-data-migration-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&staging)
        .with_context(|| format!("failed to create migration staging dir {}", staging.display()))?;

    let migration_result = (|| -> Result<()> {
        copy_dir_recursive_verified(appdata_dir, &staging, true)?;
        if let Some(cache) = cache_dir
            && cache.is_dir()
        {
            copy_dir_recursive_verified(cache, &staging.join("cache"), false)?;
        }
        if let Some(logs) = logs_dir
            && logs.is_dir()
        {
            copy_dir_recursive_verified(logs, &staging.join("logs"), false)?;
        }
        rebase_staged_appdata_paths(&staging, appdata_dir, &adjacent)?;
        std::fs::rename(&staging, &adjacent).with_context(|| {
            format!("failed to move staging dir {} to {}", staging.display(), adjacent.display())
        })?;
        Ok(())
    })();

    if let Err(error) = migration_result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    Ok(true)
}

fn preflight_source_dir(source: &Path) -> Result<()> {
    reject_link(source)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        if is_ignored_migration_file(&path) {
            continue;
        }
        reject_link(&path)?;
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            preflight_source_dir(&path)?;
        } else if meta.is_file() {
            if is_sqlite_companion_file(&path)? {
                continue;
            }
            if is_sqlite_database_file(&path)? {
                probe_unopened_sqlite_files(&path)?;
            }
        } else {
            bail!("unsupported special filesystem entry in migration source: {}", path.display());
        }
    }
    Ok(())
}

fn copy_dir_recursive_verified(source: &Path, dest: &Path, overwrite: bool) -> Result<()> {
    reject_link(source)?;
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let src_path = entry.path();
        if is_ignored_migration_file(&src_path) {
            continue;
        }
        reject_link(&src_path)?;
        let meta = std::fs::symlink_metadata(&src_path)?;
        let dst_path = dest.join(entry.file_name());
        if meta.is_dir() {
            copy_dir_recursive_verified(&src_path, &dst_path, overwrite)?;
        } else if meta.is_file() {
            if is_sqlite_companion_file(&src_path)? {
                continue;
            }
            if !overwrite && dst_path.exists() {
                continue;
            }
            if is_sqlite_database_file(&src_path)? {
                snapshot_sqlite_database(&src_path, &dst_path)?;
                continue;
            }
            let copied = std::fs::copy(&src_path, &dst_path).with_context(|| {
                format!("failed to copy {} to {}", src_path.display(), dst_path.display())
            })?;
            let expected = meta.len();
            ensure!(
                copied == expected && std::fs::metadata(&dst_path)?.len() == expected,
                "copied file size mismatch for {}",
                src_path.display()
            );
        } else {
            bail!(
                "unsupported special filesystem entry in migration source: {}",
                src_path.display()
            );
        }
    }
    Ok(())
}

fn is_ignored_migration_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(MIGRATION_LOCK_FILE))
}

fn is_sqlite_companion_file(path: &Path) -> Result<bool> {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(false);
    };
    let lower = name.to_ascii_lowercase();
    for suffix in SQLITE_COMPANION_SUFFIXES {
        if let Some(base_lower) = lower.strip_suffix(suffix) {
            let base_len = name.len() - suffix.len();
            let base_path = path.with_file_name(&name[..base_len]);
            if base_lower.ends_with(".db")
                || (base_path.is_file() && is_sqlite_database_file(&base_path)?)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn is_sqlite_database_file(path: &Path) -> Result<bool> {
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("db"))
    {
        return Ok(true);
    }
    let mut file = File::open(path)?;
    let mut header = [0u8; 16];
    let mut read = 0usize;
    while read < header.len() {
        let n = file.read(&mut header[read..])?;
        if n == 0 {
            return Ok(false);
        }
        read += n;
    }
    Ok(&header == SQLITE_HEADER)
}

fn sqlite_companion_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// On Windows, verify no other process (including older BMZ versions unaware of
/// `.bmz-data-migration.lock`) currently holds an open handle to the SQLite DB or its WAL/SHM.
fn probe_unopened_sqlite_files(db_path: &Path) -> Result<()> {
    reject_link(db_path)?;
    probe_file_exclusive_access(db_path)?;
    for suffix in SQLITE_COMPANION_SUFFIXES {
        let companion = sqlite_companion_path(db_path, suffix);
        if companion.try_exists()? {
            reject_link(&companion)?;
            probe_file_exclusive_access(&companion)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn probe_file_exclusive_access(path: &Path) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;

    OpenOptions::new().read(true).write(true).share_mode(0).open(path).with_context(|| {
        format!("SQLite file {} is currently open in another process", path.display())
    })?;
    Ok(())
}

#[cfg(not(windows))]
fn probe_file_exclusive_access(_path: &Path) -> Result<()> {
    Ok(())
}

fn snapshot_sqlite_database(src: &Path, dst: &Path) -> Result<()> {
    probe_unopened_sqlite_files(src)?;
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if dst.try_exists()? {
        std::fs::remove_file(dst)?;
    }

    let conn = Connection::open_with_flags(
        src,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("failed to open SQLite database {}", src.display()))?;
    conn.pragma_update(None, "busy_timeout", 0)?;
    conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    conn.execute_batch("BEGIN EXCLUSIVE; COMMIT;").with_context(|| {
        format!("SQLite database {} is locked by another process", src.display())
    })?;
    let dst_str = dst
        .to_str()
        .with_context(|| format!("non-UTF-8 migration destination path: {}", dst.display()))?;
    let vacuum_result = conn.execute("VACUUM INTO ?1", [dst_str]).with_context(|| {
        format!("failed to snapshot SQLite database {} to {}", src.display(), dst.display())
    });
    let _ = conn.pragma_update(None, "locking_mode", "NORMAL");
    let _ = conn.execute_batch("SELECT 1;");
    drop(conn);
    vacuum_result?;

    verify_sqlite_snapshot(dst)?;
    Ok(())
}

fn verify_sqlite_snapshot(path: &Path) -> Result<()> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("failed to reopen migrated SQLite database {}", path.display()))?;
    let status: String = conn
        .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))
        .with_context(|| format!("SQLite integrity check failed for {}", path.display()))?;
    ensure!(
        status.eq_ignore_ascii_case("ok"),
        "migrated SQLite database {} failed integrity check: {status}",
        path.display()
    );
    Ok(())
}

struct PathRebaser {
    old_prefixes: Vec<Vec<String>>,
    new_root: String,
}

impl PathRebaser {
    fn new(old_root: &Path, new_root: &Path) -> Self {
        let mut old_prefixes = Vec::new();
        for candidate in
            [Some(old_root.to_path_buf()), old_root.canonicalize().ok()].into_iter().flatten()
        {
            let segments = normalized_abs_segments(&candidate.to_string_lossy());
            if !segments.is_empty() && !old_prefixes.contains(&segments) {
                old_prefixes.push(segments);
            }
        }
        let new_root =
            normalize_library_path(&normalize_path_lexically(new_root).to_string_lossy())
                .trim_end_matches('/')
                .to_string();
        Self { old_prefixes, new_root }
    }

    fn relative_under_old(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let segments = normalized_abs_segments(trimmed);
        if segments.is_empty() {
            return None;
        }
        for prefix in &self.old_prefixes {
            if segments.len() < prefix.len() {
                continue;
            }
            if segments.iter().zip(prefix.iter()).all(|(left, right)| segment_matches(left, right))
            {
                let rest = &segments[prefix.len()..];
                if rest.iter().any(|part| part == "..") {
                    return None;
                }
                return Some(rest.join("/"));
            }
        }
        None
    }

    fn rebase_absolute(&self, raw: &str) -> Option<String> {
        let relative = self.relative_under_old(raw)?;
        if relative.is_empty() {
            Some(self.new_root.clone())
        } else {
            Some(format!("{}/{relative}", self.new_root))
        }
    }

    fn rebase_skin_ref(&self, raw: &str) -> Option<String> {
        let relative = self.relative_under_old(raw)?;
        if relative.is_empty() {
            return None;
        }
        Some(format!("{DATA_PATH_PREFIX}{relative}"))
    }
}

fn normalized_abs_segments(raw: &str) -> Vec<String> {
    let normalized = normalize_library_path(raw);
    let unc = normalized.starts_with("//");
    let drive_abs = normalized.as_bytes().get(1) == Some(&b':')
        && normalized.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && normalized.as_bytes().get(2).is_none_or(|b| *b == b'/');
    let posix_abs = normalized.starts_with('/') && !unc;
    if !unc && !drive_abs && !posix_abs {
        return Vec::new();
    }

    let mut stack: Vec<String> = Vec::new();
    let (prefix_len, body) = if unc {
        stack.push("//".to_string());
        (1, &normalized[2..])
    } else if posix_abs {
        stack.push("/".to_string());
        (1, &normalized[1..])
    } else {
        stack.push(normalized[..2].to_string());
        (1, normalized.get(2..).unwrap_or(""))
    };

    for part in body.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if stack.len() > prefix_len {
                stack.pop();
            } else {
                return Vec::new();
            }
        } else {
            stack.push(part.to_string());
        }
    }
    stack
}

fn segment_matches(left: &str, right: &str) -> bool {
    #[cfg(windows)]
    {
        left.to_lowercase() == right.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn rebase_staged_appdata_paths(
    staging: &Path,
    old_appdata: &Path,
    new_adjacent: &Path,
) -> Result<()> {
    let rebaser = PathRebaser::new(old_appdata, new_adjacent);

    let config_toml = staging.join("config.toml");
    if config_toml.is_file() {
        rebase_config_toml(&config_toml, &rebaser)?;
    }

    let library_db = staging.join("library.db");
    if library_db.is_file() {
        rebase_library_db(&library_db, &rebaser)?;
    }

    let profiles_dir = staging.join("profiles");
    if profiles_dir.is_dir() {
        for entry in std::fs::read_dir(&profiles_dir)? {
            let entry = entry?;
            let profile_dir = entry.path();
            if !profile_dir.is_dir() {
                continue;
            }
            let profile_toml = profile_dir.join("profile.toml");
            if profile_toml.is_file() {
                rebase_profile_toml(&profile_toml, &rebaser)?;
            }
            let collection_db = profile_dir.join("collection.db");
            if collection_db.is_file() {
                rebase_collection_db(&collection_db, &rebaser)?;
            }
        }
    }
    Ok(())
}

fn rebase_toml_string_field(
    table: &mut toml::map::Map<String, toml::Value>,
    key: &str,
    convert: impl Fn(&str) -> Option<String>,
) -> bool {
    let Some(toml::Value::String(value)) = table.get_mut(key) else {
        return false;
    };
    let Some(updated) = convert(value) else {
        return false;
    };
    if *value == updated {
        return false;
    }
    *value = updated;
    true
}

fn rebase_config_toml(path: &Path, rebaser: &PathRebaser) -> Result<()> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let mut doc: toml::Table =
        toml::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))?;
    let mut changed = false;

    if let Some(toml::Value::Table(songs)) = doc.get_mut("songs")
        && let Some(toml::Value::Array(roots)) = songs.get_mut("roots")
    {
        for entry in roots {
            if let toml::Value::Table(table) = entry {
                changed |= rebase_toml_string_field(table, "path", |v| rebaser.rebase_absolute(v));
            }
        }
    }

    if let Some(toml::Value::Table(screenshot)) = doc.get_mut("screenshot") {
        changed |= rebase_toml_string_field(screenshot, "dir", |v| rebaser.rebase_absolute(v));
    }

    if let Some(toml::Value::Table(downloads)) = doc.get_mut("downloads") {
        for key in ["ipfs_save_dir", "http_save_dir", "save_dir"] {
            changed |= rebase_toml_string_field(downloads, key, |v| rebaser.rebase_absolute(v));
        }
        if let Some(toml::Value::Array(prefer_roots)) = downloads.get_mut("merge_prefer_roots") {
            for entry in prefer_roots {
                if let toml::Value::String(value) = entry
                    && let Some(updated) = rebaser.rebase_absolute(value)
                    && *value != updated
                {
                    *value = updated;
                    changed = true;
                }
            }
        }
    }

    if changed {
        let serialized = toml::to_string_pretty(&doc)
            .with_context(|| format!("failed to serialize {}", path.display()))?;
        std::fs::write(path, serialized)
            .with_context(|| format!("failed to write {}", path.display()))?;
    }
    Ok(())
}

fn rebase_profile_toml(path: &Path, rebaser: &PathRebaser) -> Result<()> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let mut doc: toml::Table =
        toml::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))?;
    let mut changed = false;

    if let Some(toml::Value::Table(system_sound)) = doc.get_mut("system_sound") {
        for key in ["bgm_dir", "se_dir", "default_sound_dir"] {
            changed |= rebase_toml_string_field(system_sound, key, |v| rebaser.rebase_absolute(v));
        }
    }

    if let Some(toml::Value::Table(rival)) = doc.get_mut("rival")
        && let Some(toml::Value::Array(entries)) = rival.get_mut("entries")
    {
        for entry in entries {
            if let toml::Value::Table(table) = entry {
                changed |= rebase_toml_string_field(table, "path", |v| rebaser.rebase_absolute(v));
            }
        }
    }

    if let Some(toml::Value::Table(skin)) = doc.get_mut("skin") {
        for key in SKIN_SLOT_KEYS {
            changed |= rebase_toml_string_field(skin, key, |v| rebaser.rebase_skin_ref(v));
        }

        if let Some(toml::Value::Table(history)) = skin.get_mut("history") {
            let rewrites: Vec<(String, String)> = history
                .keys()
                .filter_map(|key| {
                    let rewritten = rebase_skin_history_key(key, rebaser)?;
                    (rewritten != *key).then(|| (key.clone(), rewritten))
                })
                .collect();
            for (old_key, new_key) in rewrites {
                if let Some(value) = history.remove(&old_key) {
                    history.entry(new_key).or_insert(value);
                    changed = true;
                }
            }
        }

        if let Some(toml::Value::Table(access)) = skin.get_mut("external_access") {
            let mut key_rewrites = Vec::new();
            for (key, value) in access.iter_mut() {
                if let toml::Value::Table(grant) = value {
                    changed |=
                        rebase_toml_string_field(grant, "entry", |v| rebaser.rebase_absolute(v));
                    if let Some(toml::Value::Array(roots)) = grant.get_mut("roots") {
                        for root in roots {
                            if let toml::Value::String(root_str) = root
                                && let Some(updated) = rebaser.rebase_absolute(root_str)
                                && *root_str != updated
                            {
                                *root_str = updated;
                                changed = true;
                            }
                        }
                    }
                }
                if let Some(new_key) = rebaser.rebase_absolute(key)
                    && new_key != *key
                {
                    key_rewrites.push((key.clone(), new_key));
                }
            }
            for (old_key, new_key) in key_rewrites {
                if let Some(value) = access.remove(&old_key) {
                    access.entry(new_key).or_insert(value);
                    changed = true;
                }
            }
        }
    }

    if changed {
        let serialized = toml::to_string_pretty(&doc)
            .with_context(|| format!("failed to serialize {}", path.display()))?;
        std::fs::write(path, serialized)
            .with_context(|| format!("failed to write {}", path.display()))?;
    }
    Ok(())
}

fn rebase_skin_history_key(key: &str, rebaser: &PathRebaser) -> Option<String> {
    if let Some((slot, path)) = key.split_once("::") {
        let rewritten = rebaser.rebase_skin_ref(path)?;
        Some(format!("{slot}::{rewritten}"))
    } else {
        rebaser.rebase_skin_ref(key)
    }
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(false);
    }
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for col in cols {
        if col?.eq_ignore_ascii_case(column) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn rebase_sqlite_id_column(
    conn: &Connection,
    table: &str,
    id_col: &str,
    path_col: &str,
    unique: bool,
    rebaser: &PathRebaser,
) -> Result<bool> {
    if !table_has_column(conn, table, id_col)? || !table_has_column(conn, table, path_col)? {
        return Ok(false);
    }
    let mut stmt = conn.prepare(&format!("SELECT {id_col}, {path_col} FROM {table}"))?;
    let rows: Vec<(rusqlite::types::Value, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    drop(stmt);

    let mut existing: HashSet<String> =
        if unique { rows.iter().map(|(_, path)| path.clone()).collect() } else { HashSet::new() };
    let mut updates: Vec<(rusqlite::types::Value, String)> = Vec::new();
    for (id, path) in rows {
        let Some(updated) = rebaser.rebase_absolute(&path) else {
            continue;
        };
        if updated == path {
            continue;
        }
        if unique && !existing.insert(updated.clone()) {
            continue;
        }
        updates.push((id, updated));
    }
    if updates.is_empty() {
        return Ok(false);
    }
    let mut update_stmt =
        conn.prepare(&format!("UPDATE {table} SET {path_col} = ?1 WHERE {id_col} = ?2"))?;
    for (id, updated) in updates {
        update_stmt.execute(rusqlite::params![updated, id])?;
    }
    Ok(true)
}

fn rebase_sqlite_pk_path_table(
    conn: &Connection,
    table: &str,
    path_col: &str,
    rebaser: &PathRebaser,
) -> Result<bool> {
    if !table_has_column(conn, table, path_col)? {
        return Ok(false);
    }
    let mut stmt = conn.prepare(&format!("SELECT {path_col} FROM {table}"))?;
    let paths: Vec<String> =
        stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    drop(stmt);

    let mut existing: HashSet<String> = paths.iter().cloned().collect();
    let mut updates: Vec<(String, String)> = Vec::new();
    for path in paths {
        let Some(updated) = rebaser.rebase_absolute(&path) else {
            continue;
        };
        if updated == path || !existing.insert(updated.clone()) {
            continue;
        }
        updates.push((path, updated));
    }
    if updates.is_empty() {
        return Ok(false);
    }
    let mut update_stmt =
        conn.prepare(&format!("UPDATE {table} SET {path_col} = ?1 WHERE {path_col} = ?2"))?;
    for (old, updated) in updates {
        update_stmt.execute(rusqlite::params![updated, old])?;
    }
    Ok(true)
}

fn rebase_library_db(path: &Path, rebaser: &PathRebaser) -> Result<()> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("failed to open staged library DB {}", path.display()))?;
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let result = (|| -> Result<bool> {
        let mut changed = false;
        changed |= rebase_sqlite_id_column(&conn, "roots", "id", "path", true, rebaser)?;
        changed |= rebase_sqlite_id_column(&conn, "chart_files", "id", "path", true, rebaser)?;
        changed |= rebase_sqlite_id_column(&conn, "charts", "id", "folder_path", false, rebaser)?;
        changed |= rebase_sqlite_pk_path_table(&conn, "song_archive_scans", "path", rebaser)?;
        changed |=
            rebase_sqlite_pk_path_table(&conn, "song_archive_fingerprints", "path", rebaser)?;
        Ok(changed)
    })();
    match result {
        Ok(changed) => {
            if changed {
                conn.execute_batch("COMMIT;")?;
                drop(conn);
                verify_sqlite_snapshot(path)?;
            } else {
                let _ = conn.execute_batch("ROLLBACK;");
            }
            Ok(())
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(error)
        }
    }
}

fn rebase_collection_db(path: &Path, rebaser: &PathRebaser) -> Result<()> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("failed to open staged collection DB {}", path.display()))?;
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let result = (|| -> Result<bool> {
        let mut changed = false;
        changed |= rebase_sqlite_id_column(
            &conn,
            "favorite_charts",
            "chart_sha256",
            "folder_hint",
            false,
            rebaser,
        )?;
        changed |= rebase_sqlite_id_column(
            &conn,
            "favorite_charts",
            "chart_sha256",
            "chart_path_hint",
            false,
            rebaser,
        )?;
        changed |= rebase_sqlite_id_column(
            &conn,
            "favorite_songs",
            "representative_sha256",
            "origin_folder_hint",
            false,
            rebaser,
        )?;
        changed |= rebase_sqlite_id_column(
            &conn,
            "favorite_songs",
            "representative_sha256",
            "origin_chart_path_hint",
            false,
            rebaser,
        )?;
        Ok(changed)
    })();
    match result {
        Ok(changed) => {
            if changed {
                conn.execute_batch("COMMIT;")?;
                drop(conn);
                verify_sqlite_snapshot(path)?;
            } else {
                let _ = conn.execute_batch("ROLLBACK;");
            }
            Ok(())
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_path_root(label: &str) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::Builder::new()
            .prefix(&format!("bmz-player-migration-{label}-"))
            .tempdir()
            .unwrap();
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
    fn migrate_appdata_snapshots_sqlite_wal_without_copying_wal_files_and_preserves_source() {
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
        // Source AppData is preserved intact.
        assert!(appdata.join("config.toml").exists());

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

        // Source AppData files were never mutated.
        assert_eq!(std::fs::read_to_string(appdata.join("config.toml")).unwrap(), config_toml);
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
            || {},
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
            || {},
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
            || {},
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
}
