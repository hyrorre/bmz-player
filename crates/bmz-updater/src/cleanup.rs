//! Safe, idempotent cleanup of completed updater jobs and backups.
//!
//! Only verified, unmodified old package files matching an old manifest are removed.
//! User-modified files, unknown files, active/incomplete jobs, and recovery inputs are preserved.

use crate::{
    manifest::{PackageKind, PackageManifest, checked_path, reject_link, version},
    transaction::{self, Journal},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    path::Path,
};

/// Number of completed log-only job directories to retain for diagnostics.
pub const MAX_RETAINED_COMPLETED_JOB_LOGS: usize = 5;
/// Per-download lock file held while an update archive is downloading or awaiting install.
pub const UPDATE_CACHE_LOCK_FILE: &str = ".bmz-download.lock";

const PRESERVED_MANIFEST: &str = "preserved-manifest.json";
const INSTALLER_DLL_BACKUP: &str = "updater/installer-dll-backup";
const INSTALLER_PREVIOUS_MANIFEST: &str = "updater/installer-dll-backup/previous-package.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct PreservedBackupEntry {
    backup: String,
    original_path: String,
}

/// Acquire an exclusive OS file lock inside a download nonce directory so concurrent
/// installations sharing the same update cache never prune files in active use.
pub fn acquire_update_cache_lease(nonce_dir: &Path) -> Result<File> {
    reject_link(nonce_dir)?;
    let lock_path = nonce_dir.join(UPDATE_CACHE_LOCK_FILE);
    reject_link(&lock_path)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("open update cache lock {}", lock_path.display()))?;
    file.try_lock()
        .with_context(|| format!("lock update cache directory {}", nonce_dir.display()))?;
    Ok(file)
}

/// Prune completed `updater/job-*`, `updater/legacy-backups/job-*`, and `updater/installer-dll-backup/`
/// once no update is pending.
pub fn prune_completed_artifacts(root: &Path) -> Result<()> {
    if transaction::pending_update(root)?.is_some() {
        return Ok(());
    }
    let work_root = checked_path(root, crate::WORK_DIR)?;
    if !work_root.try_exists()? {
        return Ok(());
    }
    prune_job_collection(&work_root, MAX_RETAINED_COMPLETED_JOB_LOGS)?;

    let legacy_backups = work_root.join("legacy-backups");
    if legacy_backups.try_exists()? && reject_link(&legacy_backups).is_ok() {
        prune_job_collection(&legacy_backups, MAX_RETAINED_COMPLETED_JOB_LOGS)?;
        let _ = fs::remove_dir(&legacy_backups);
    }

    prune_installer_dll_backups(root)?;
    Ok(())
}

fn prune_job_collection(parent: &Path, retain_logs: usize) -> Result<()> {
    let mut job_dirs = Vec::new();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else { continue };
        if !name_str.starts_with("job-") {
            continue;
        }
        let path = entry.path();
        if reject_link(&path).is_err() || !fs::symlink_metadata(&path)?.is_dir() {
            continue;
        }
        job_dirs.push((name_str.to_string(), path));
    }
    // `job-{nanos}-{pid}` sorts chronologically by name.
    job_dirs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut log_only_jobs = Vec::new();
    for (_, job_dir) in job_dirs {
        match prune_completed_job_dir(&job_dir) {
            Ok(JobPruneOutcome::LogOnly) => log_only_jobs.push(job_dir),
            Ok(JobPruneOutcome::Skipped | JobPruneOutcome::RetainedWithBackup) => {}
            Err(_) => {}
        }
    }

    if log_only_jobs.len() > retain_logs {
        let excess = log_only_jobs.len() - retain_logs;
        for old_job in log_only_jobs.into_iter().take(excess) {
            let _ = remove_log_only_job_dir(&old_job);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobPruneOutcome {
    Skipped,
    RetainedWithBackup,
    LogOnly,
}

fn prune_completed_job_dir(job_dir: &Path) -> Result<JobPruneOutcome> {
    if job_dir.join("active.json").try_exists()? {
        return Ok(JobPruneOutcome::Skipped);
    }
    let result_path = job_dir.join("result.json");
    if !result_path.try_exists()? || reject_link(&result_path).is_err() {
        return Ok(JobPruneOutcome::Skipped);
    }
    let journal: Journal = match serde_json::from_slice(&fs::read(&result_path)?) {
        Ok(journal) => journal,
        Err(_) => return Ok(JobPruneOutcome::Skipped),
    };
    if !journal.complete {
        return Ok(JobPruneOutcome::Skipped);
    }

    // Remove transient stage/helper/request files; ignore busy errors so cleanup is retryable.
    let stage = job_dir.join("stage");
    if stage.try_exists()? && reject_link(&stage).is_ok() {
        let _ = fs::remove_dir_all(&stage);
    }
    for transient in ["request.json", "startup-version.txt", "write-probe", "helper.exe"] {
        let path = job_dir.join(transient);
        if path.try_exists().unwrap_or(false) && reject_link(&path).is_ok() {
            let _ = fs::remove_file(&path);
        }
    }

    let backup_dir = job_dir.join("backup");
    if !backup_dir.try_exists()? {
        return Ok(JobPruneOutcome::LogOnly);
    }
    if reject_link(&backup_dir).is_err() {
        return Ok(JobPruneOutcome::RetainedWithBackup);
    }

    let old_manifest = load_old_manifest_from_backup(&backup_dir, &journal);
    let old_entries: HashMap<&str, &crate::manifest::PackageFile> = old_manifest
        .as_ref()
        .map(|manifest| manifest.files.iter().map(|e| (e.path.as_str(), e)).collect())
        .unwrap_or_default();

    let preserved_manifest_path = backup_dir.join(PRESERVED_MANIFEST);
    let existing_preserved = read_preserved_manifest(&preserved_manifest_path);
    let mut preserved_by_backup: BTreeMap<String, PreservedBackupEntry> = BTreeMap::new();
    let mut kept_any = false;
    let mut any_unmodified_remove_failed = false;
    let mut deferred_manifest_files = Vec::new();

    for entry in fs::read_dir(&backup_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            kept_any = true;
            continue;
        };
        if name_str == PRESERVED_MANIFEST {
            continue;
        }
        let path = entry.path();
        if reject_link(&path).is_err() || !fs::symlink_metadata(&path)?.is_file() {
            kept_any = true;
            continue;
        }
        let Some(index) = name_str.parse::<usize>().ok() else {
            kept_any = true;
            continue;
        };
        let Some(op) = journal.operations.get(index) else {
            kept_any = true;
            continue;
        };
        if op.path == crate::MANIFEST || op.path == crate::LEGACY_MANIFEST {
            // Keep the backed-up manifest until we finish checking all other files in this backup.
            if old_manifest.is_some() {
                deferred_manifest_files.push((name_str.to_string(), op.path.clone(), path));
            } else {
                kept_any = true;
                preserved_by_backup.insert(
                    name_str.to_string(),
                    PreservedBackupEntry {
                        backup: name_str.to_string(),
                        original_path: op.path.clone(),
                    },
                );
            }
            continue;
        }
        match old_entries.get(op.path.as_str()) {
            Some(file_entry) => match file_entry.matches(&path, &mut || Ok(())) {
                Ok(true) => {
                    if fs::remove_file(&path).is_err() {
                        kept_any = true;
                        any_unmodified_remove_failed = true;
                    }
                }
                Ok(false) => {
                    kept_any = true;
                    preserved_by_backup.insert(
                        name_str.to_string(),
                        PreservedBackupEntry {
                            backup: name_str.to_string(),
                            original_path: op.path.clone(),
                        },
                    );
                }
                Err(_) => {
                    // Could not read the backup (e.g. transiently locked without share-read);
                    // keep both the file and the old manifest so the next startup can retry.
                    kept_any = true;
                    any_unmodified_remove_failed = true;
                }
            },
            None => {
                kept_any = true;
                preserved_by_backup.insert(
                    name_str.to_string(),
                    PreservedBackupEntry {
                        backup: name_str.to_string(),
                        original_path: op.path.clone(),
                    },
                );
            }
        }
    }

    // Retain any prior preserved-manifest mappings for backup files that still exist on disk so
    // repeated cleanup runs never drop original-path metadata.
    for prior in existing_preserved {
        if backup_dir.join(&prior.backup).try_exists().unwrap_or(false) {
            preserved_by_backup.entry(prior.backup.clone()).or_insert(prior);
        }
    }

    let mut preserved: Vec<PreservedBackupEntry> = preserved_by_backup.into_values().collect();
    preserved.sort_by(|a, b| a.original_path.cmp(&b.original_path).then(a.backup.cmp(&b.backup)));

    let mut preserved_manifest_write_failed = false;
    if !preserved.is_empty()
        && transaction::atomic_json(&preserved_manifest_path, &preserved).is_err()
    {
        preserved_manifest_write_failed = true;
        kept_any = true;
    }

    // Remove the backed-up old manifest ONLY when every verified unmodified file was actually
    // removed and preserved-manifest persistence succeeded. Otherwise keep the old manifest so
    // the next startup can retry cleanup once locks clear.
    if !any_unmodified_remove_failed && !preserved_manifest_write_failed {
        for (_, _, path) in deferred_manifest_files {
            if fs::remove_file(&path).is_err() {
                kept_any = true;
            }
        }
    } else if !deferred_manifest_files.is_empty() {
        kept_any = true;
    }

    if !preserved.is_empty() || kept_any {
        return Ok(JobPruneOutcome::RetainedWithBackup);
    }

    if preserved_manifest_path.try_exists().unwrap_or(false) {
        let _ = fs::remove_file(&preserved_manifest_path);
    }
    if fs::remove_dir(&backup_dir).is_ok() {
        Ok(JobPruneOutcome::LogOnly)
    } else {
        Ok(JobPruneOutcome::RetainedWithBackup)
    }
}

fn read_preserved_manifest(path: &Path) -> Vec<PreservedBackupEntry> {
    if !path.try_exists().unwrap_or(false) || reject_link(path).is_err() {
        return Vec::new();
    }
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<PreservedBackupEntry>>(&bytes).ok())
        .unwrap_or_default()
}

fn load_old_manifest_from_backup(backup_dir: &Path, journal: &Journal) -> Option<PackageManifest> {
    for (index, op) in journal.operations.iter().enumerate() {
        if op.path == crate::MANIFEST || op.path == crate::LEGACY_MANIFEST {
            let candidate = backup_dir.join(index.to_string());
            if let Ok(Some(manifest)) = PackageManifest::read_file(&candidate) {
                return Some(manifest);
            }
        }
    }
    None
}

fn remove_log_only_job_dir(job_dir: &Path) -> Result<()> {
    for name in ["result.json", "update.log"] {
        let path = job_dir.join(name);
        if path.try_exists()? && reject_link(&path).is_ok() {
            let _ = fs::remove_file(&path);
        }
    }
    // Only remove if completely empty; never recursively delete unknown files.
    let _ = fs::remove_dir(job_dir);
    Ok(())
}

fn prune_installer_dll_backups(root: &Path) -> Result<()> {
    let backup_root = checked_path(root, INSTALLER_DLL_BACKUP)?;
    if !backup_root.try_exists()? || reject_link(&backup_root).is_err() {
        return Ok(());
    }
    let previous_path = checked_path(root, INSTALLER_PREVIOUS_MANIFEST)?;
    let Some(old) = PackageManifest::read_file(&previous_path)? else {
        return Ok(());
    };
    if old.kind != PackageKind::Installer {
        return Ok(());
    }
    let Some(new) = PackageManifest::read_optional(root)? else {
        return Ok(());
    };
    if new.kind != PackageKind::Installer || !new.uses_sxs() || new.target != old.target {
        return Ok(());
    }
    // Verify the active SxS installation before removing any retired DLL backup.
    for entry in new
        .files
        .iter()
        .filter(|entry| entry.path == "bmz-player.exe" || entry.path.starts_with("dll/"))
    {
        if !entry.matches(&checked_path(root, &entry.path)?, &mut || Ok(()))? {
            return Ok(());
        }
    }

    let old_root_dlls: HashMap<&str, &crate::manifest::PackageFile> = old
        .files
        .iter()
        .filter(|e| !e.path.contains('/') && e.path.to_ascii_lowercase().ends_with(".dll"))
        .map(|e| (e.path.as_str(), e))
        .collect();

    let mut subdirs_remaining = false;
    for entry in fs::read_dir(&backup_root)? {
        let entry = entry?;
        let path = entry.path();
        if path == previous_path {
            continue;
        }
        if reject_link(&path).is_err() || !fs::symlink_metadata(&path)?.is_dir() {
            subdirs_remaining = true;
            continue;
        }
        let mut dir_kept_any = false;
        for dll_entry in fs::read_dir(&path)? {
            let dll_entry = dll_entry?;
            let dll_path = dll_entry.path();
            let Some(name) = dll_entry.file_name().to_str().map(str::to_string) else {
                dir_kept_any = true;
                continue;
            };
            let verified_unmodified = reject_link(&dll_path).is_ok()
                && old_root_dlls
                    .get(name.as_str())
                    .is_some_and(|e| e.matches(&dll_path, &mut || Ok(())).unwrap_or(false));
            if verified_unmodified {
                if fs::remove_file(&dll_path).is_err() {
                    dir_kept_any = true;
                }
            } else {
                dir_kept_any = true;
            }
        }
        if dir_kept_any || fs::remove_dir(&path).is_err() {
            subdirs_remaining = true;
        }
    }

    // Keep previous-package.json if any old managed root DLL still sits in the install root
    // (so a future Setup rerun can still retire it).
    let root_still_has_old_dll = old_root_dlls.iter().any(|(name, entry)| {
        checked_path(root, name)
            .ok()
            .is_some_and(|p| entry.matches(&p, &mut || Ok(())).unwrap_or(false))
    });
    if !subdirs_remaining && !root_still_has_old_dll {
        let _ = fs::remove_file(&previous_path);
        let _ = fs::remove_dir(&backup_root);
    }
    Ok(())
}

const STALE_PARTIAL_DOWNLOAD_AGE: std::time::Duration =
    std::time::Duration::from_secs(24 * 60 * 60);
/// Conservative retention window for legacy pre-lock nonce directories (without
/// `.bmz-download.lock`) so older BMZ clients (e.g. v0.5.5) holding a completed
/// `.exe` / `.zip` update package waiting for install are not disrupted by a newer
/// installation sharing the same cache directory.
const LEGACY_UNLEASED_RETENTION: std::time::Duration =
    std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// Remove stale download caches in `{cache_dir}/updates/` for versions `<= current_version`
/// and abandoned `.download` files older than 24 hours.
///
/// Respects per-nonce `.bmz-download.lock` leases held by other running processes, restricts
/// deletion to recognized 32-hex nonce directories and known files (`.zip`, `.exe`, `.download`,
/// and the Linux runtime tarball for that version), and preserves unknown entries. Legacy unleased nonce
/// directories (created by older clients without `.bmz-download.lock`) are conservatively
/// preserved for 7 days (for both completed `.exe`/`.zip` packages and `.download` files) and
/// while any file inside them is open in another process on Windows.
pub fn prune_update_cache_dir(cache_dir: &Path, current_version: &str) -> Result<()> {
    prune_update_cache_dir_at(cache_dir, current_version, std::time::SystemTime::now())
}

fn prune_update_cache_dir_at(
    cache_dir: &Path,
    current_version: &str,
    now: std::time::SystemTime,
) -> Result<()> {
    let updates_dir = cache_dir.join("updates");
    if !updates_dir.try_exists()? || reject_link(&updates_dir).is_err() {
        return Ok(());
    }
    let current = version(current_version).ok();
    let stale_cutoff = now.checked_sub(STALE_PARTIAL_DOWNLOAD_AGE);
    let legacy_unleased_cutoff = now.checked_sub(LEGACY_UNLEASED_RETENTION);

    for entry in fs::read_dir(&updates_dir)? {
        let entry = entry?;
        let version_dir = entry.path();
        if reject_link(&version_dir).is_err() || !fs::symlink_metadata(&version_dir)?.is_dir() {
            continue;
        }
        let version_name = entry.file_name();
        let Some(version_str) = version_name.to_str() else { continue };
        let Some(dir_ver) = version(version_str).ok() else {
            // Preserve unknown non-SemVer subdirectories.
            continue;
        };
        let is_obsolete_version = current.as_ref().is_some_and(|cur| dir_ver <= *cur);
        if is_obsolete_version {
            prune_cache_version_dir(&version_dir, stale_cutoff, legacy_unleased_cutoff, true);
        } else if let Some(cutoff) = stale_cutoff {
            prune_cache_version_dir(&version_dir, Some(cutoff), legacy_unleased_cutoff, false);
        }
    }
    let _ = fs::remove_dir(&updates_dir);
    Ok(())
}

fn is_known_nonce_dir_name(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_known_cache_package_file(path: &Path) -> bool {
    // updates/<version>/<nonce>/bmz-player-v<version>-linux-x64.tar.gz
    // Never match arbitrary gzip files or the separately distributed source archive.
    if let Some(version) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("bmz-player-v"))
        .and_then(|name| name.strip_suffix("-linux-x64.tar.gz"))
    {
        return path
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .is_some_and(|dir| dir == version);
    }
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip") || ext.eq_ignore_ascii_case("exe"))
}

fn is_partial_download_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("download"))
}

fn is_older_than_cutoff(path: &Path, cutoff: Option<std::time::SystemTime>) -> bool {
    let Some(cutoff) = cutoff else { return false };
    fs::symlink_metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .is_some_and(|modified| modified <= cutoff)
}

#[cfg(windows)]
fn is_file_unopened_by_other_process(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;

    OpenOptions::new().read(true).write(true).share_mode(0).open(path).is_ok()
}

#[cfg(not(windows))]
fn is_file_unopened_by_other_process(_path: &Path) -> bool {
    true
}

fn prune_cache_version_dir(
    version_dir: &Path,
    stale_cutoff: Option<std::time::SystemTime>,
    legacy_unleased_cutoff: Option<std::time::SystemTime>,
    obsolete_version: bool,
) {
    let Ok(entries) = fs::read_dir(version_dir) else { return };
    for entry in entries.flatten() {
        let nonce_dir = entry.path();
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else { continue };
        if !is_known_nonce_dir_name(name_str)
            || reject_link(&nonce_dir).is_err()
            || !fs::symlink_metadata(&nonce_dir).is_ok_and(|m| m.is_dir())
        {
            continue;
        }
        prune_cache_nonce_dir(&nonce_dir, stale_cutoff, legacy_unleased_cutoff, obsolete_version);
    }
    let _ = fs::remove_dir(version_dir);
}

fn prune_cache_nonce_dir(
    nonce_dir: &Path,
    stale_cutoff: Option<std::time::SystemTime>,
    legacy_unleased_cutoff: Option<std::time::SystemTime>,
    obsolete_version: bool,
) {
    let lock_path = nonce_dir.join(UPDATE_CACHE_LOCK_FILE);
    let has_lock_file = lock_path.try_exists().unwrap_or(false);
    let held_lock = if has_lock_file {
        if reject_link(&lock_path).is_err() {
            return;
        }
        let Ok(file) = OpenOptions::new().read(true).write(true).open(&lock_path) else {
            return;
        };
        if file.try_lock().is_err() {
            // Another process is actively downloading or holding this package for install.
            return;
        }
        Some(file)
    } else {
        // Legacy pre-lock client (no `.bmz-download.lock`): do not touch recently created
        // directories while an older client may still be downloading or waiting to install.
        if !is_older_than_cutoff(nonce_dir, legacy_unleased_cutoff) {
            return;
        }
        None
    };

    let Ok(entries) = fs::read_dir(nonce_dir) else { return };
    let mut files = Vec::new();
    let mut has_unknown = false;
    let mut has_protected_legacy_file = false;

    for entry in entries.flatten() {
        let file_path = entry.path();
        let name = entry.file_name();
        if name.to_str() == Some(UPDATE_CACHE_LOCK_FILE) {
            continue;
        }
        if reject_link(&file_path).is_err()
            || !fs::symlink_metadata(&file_path).is_ok_and(|m| m.is_file())
        {
            has_unknown = true;
            continue;
        }
        let is_partial = is_partial_download_file(&file_path);
        let is_pkg = is_known_cache_package_file(&file_path);
        if !is_partial && !is_pkg {
            has_unknown = true;
            continue;
        }
        if !has_lock_file {
            // Protect both completed `.exe`/`.zip` packages and `.download` files from legacy
            // clients until the conservative retention window elapses and no handle is open.
            if !is_older_than_cutoff(&file_path, legacy_unleased_cutoff)
                || !is_file_unopened_by_other_process(&file_path)
            {
                has_protected_legacy_file = true;
            }
        }
        files.push((file_path, is_partial, is_pkg));
    }

    if has_protected_legacy_file {
        return;
    }

    let mut kept_any = has_unknown;
    for (file_path, is_partial, is_pkg) in files {
        let should_remove = if obsolete_version {
            is_pkg || is_partial
        } else {
            is_partial && is_older_than_cutoff(&file_path, stale_cutoff)
        };
        if should_remove {
            if fs::remove_file(&file_path).is_err() {
                kept_any = true;
            }
        } else {
            kept_any = true;
        }
    }

    // Release the OS lock before removing the lock file (required on Windows).
    drop(held_lock);
    if !kept_any && has_lock_file {
        let _ = fs::remove_file(&lock_path);
    }
    if !kept_any {
        let _ = fs::remove_dir(nonce_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{PackageFile, PackageManifest};
    use crate::transaction::Operation;
    use sha2::{Digest, Sha256};
    use std::path::PathBuf;

    fn sha256_hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn temp_dir(label: &str) -> PathBuf {
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir()
            .join(format!("bmz-cleanup-{label}-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_manifest(
        kind: PackageKind,
        version: &str,
        files: Vec<(&str, &[u8])>,
    ) -> PackageManifest {
        PackageManifest {
            schema: 1,
            min_updater_protocol: crate::PROTOCOL,
            kind,
            version: version.into(),
            target: "windows-x64".into(),
            files: files
                .into_iter()
                .map(|(path, bytes)| PackageFile {
                    path: path.into(),
                    sha256: sha256_hex(bytes),
                    size: bytes.len() as u64,
                })
                .collect(),
        }
    }

    #[test]
    fn prunes_unmodified_backups_preserves_user_edits_and_keeps_recent_logs() {
        let root = temp_dir("jobs");
        let work_root = root.join("updater");
        fs::create_dir_all(&work_root).unwrap();

        // 1. Completed job with 1 unmodified file + 1 user-edited file -> keep edited file & map.
        let job_user = work_root.join("job-0001-1");
        fs::create_dir_all(job_user.join("backup")).unwrap();
        fs::create_dir_all(job_user.join("stage")).unwrap();
        fs::write(job_user.join("helper.exe"), b"helper").unwrap();
        fs::write(job_user.join("request.json"), b"{}").unwrap();
        fs::write(job_user.join("update.log"), b"ok").unwrap();

        let unmodified_bytes = b"original-exe";
        let original_skin_bytes = b"original-skin";
        let edited_skin_bytes = b"user-edited-skin";
        let helper_bytes = b"helper";
        let old_manifest = make_manifest(
            PackageKind::Portable,
            "0.5.3",
            vec![
                ("bmz-player.exe", unmodified_bytes),
                (crate::HELPER, helper_bytes),
                ("resources/skins/default/skin.json", original_skin_bytes),
            ],
        );
        fs::write(job_user.join("backup/0"), unmodified_bytes).unwrap();
        fs::write(job_user.join("backup/1"), edited_skin_bytes).unwrap();
        transaction::atomic_json(&job_user.join("backup/2"), &old_manifest).unwrap();
        let journal = Journal {
            schema: 1,
            directory: "updater/job-0001-1".into(),
            operations: vec![
                Operation { path: "bmz-player.exe".into(), existed: true, install: true },
                Operation {
                    path: "resources/skins/default/skin.json".into(),
                    existed: true,
                    install: true,
                },
                Operation { path: crate::MANIFEST.into(), existed: true, install: true },
            ],
            complete: true,
        };
        transaction::atomic_json(&job_user.join("result.json"), &journal).unwrap();

        // 2. Incomplete job (no result.json) must never be touched.
        let job_incomplete = work_root.join("job-0002-1");
        fs::create_dir_all(job_incomplete.join("stage")).unwrap();
        fs::write(job_incomplete.join("stage/new.bin"), b"staged").unwrap();

        // 3. 7 log-only completed jobs -> oldest 2 pruned, newest 5 retained.
        for i in 10..17 {
            let dir = work_root.join(format!("job-00{i}-1"));
            fs::create_dir_all(&dir).unwrap();
            let j = Journal {
                schema: 1,
                directory: format!("updater/job-00{i}-1"),
                operations: vec![],
                complete: true,
            };
            transaction::atomic_json(&dir.join("result.json"), &j).unwrap();
            fs::write(dir.join("update.log"), b"done").unwrap();
        }

        prune_completed_artifacts(&root).unwrap();

        assert!(!job_user.join("backup/0").exists(), "unmodified backup must be removed");
        assert!(job_user.join("backup/1").exists(), "user-edited backup must be preserved");
        assert!(!job_user.join("backup/2").exists(), "old manifest backup cleaned after check");
        assert!(job_user.join("backup").join(PRESERVED_MANIFEST).exists());
        assert!(!job_user.join("stage").exists());
        assert!(!job_user.join("helper.exe").exists());
        assert!(job_incomplete.join("stage/new.bin").exists(), "incomplete job untouched");
        assert!(!work_root.join("job-0010-1").exists());
        assert!(!work_root.join("job-0011-1").exists());
        for i in 12..17 {
            assert!(work_root.join(format!("job-00{i}-1")).exists());
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prunes_obsolete_update_cache_versions_and_keeps_newer_versions() {
        let cache = temp_dir("cache");
        let n1 = "0123456789abcdef0123456789abcdef";
        let n2 = "fedcba9876543210fedcba9876543210";
        let n3 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let old_dir = cache.join("updates/0.5.4").join(n1);
        let cur_dir = cache.join("updates/0.5.5").join(n2);
        let new_dir = cache.join("updates/0.6.0").join(n3);
        fs::create_dir_all(&old_dir).unwrap();
        fs::create_dir_all(&cur_dir).unwrap();
        fs::create_dir_all(&new_dir).unwrap();
        // Mark as lock-aware client caches (released after download/install completed).
        drop(acquire_update_cache_lease(&old_dir).unwrap());
        drop(acquire_update_cache_lease(&cur_dir).unwrap());
        drop(acquire_update_cache_lease(&new_dir).unwrap());
        fs::write(old_dir.join("old.zip"), b"old").unwrap();
        fs::write(cur_dir.join("cur.exe"), b"cur").unwrap();
        fs::write(new_dir.join("new.zip"), b"new").unwrap();

        prune_update_cache_dir(&cache, "0.5.5").unwrap();

        assert!(!cache.join("updates/0.5.4").exists());
        assert!(!cache.join("updates/0.5.5").exists());
        assert!(new_dir.join("new.zip").exists());

        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn linux_update_cleanup_preserves_leases_other_archives_and_newer_releases() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path();
        let nonce = "0123456789abcdef0123456789abcdef";
        let prepare = |version: &str| {
            let dir = cache.join("updates").join(version).join(nonce);
            fs::create_dir_all(&dir).unwrap();
            let lease = acquire_update_cache_lease(&dir).unwrap();
            let file = dir.join(format!("bmz-player-v{version}-linux-x64.tar.gz"));
            fs::write(&file, b"runtime").unwrap();
            (file, lease)
        };
        let (old, active) = prepare("0.5.5");
        let (current, released) = prepare("0.5.6");
        let (newer, future) = prepare("0.5.7");
        drop((released, future));
        let keep = [
            old.with_file_name("notes.gz"),
            old.with_file_name("other.tar.gz"),
            old.with_file_name("bmz-player-v0.5.5-linux-x64-sources.tar.gz"),
            old.with_file_name("bmz-player-v0.5.4-linux-x64.tar.gz"),
        ];
        for path in &keep {
            fs::write(path, b"keep").unwrap();
        }

        prune_update_cache_dir(cache, "0.5.6").unwrap();
        assert!(old.exists());
        assert!(!current.parent().unwrap().exists());
        drop(active);
        prune_update_cache_dir(cache, "0.5.6").unwrap();
        assert!(!old.exists());
        assert!(newer.exists());
        for path in keep {
            assert_eq!(fs::read(path).unwrap(), b"keep");
        }
    }

    #[test]
    fn semver_prerelease_numeric_identifiers_and_stable_releases_order_correctly() {
        let cache = temp_dir("semver");
        let nonce = "0123456789abcdef0123456789abcdef";
        for ver in ["0.5.6-rc.1", "0.5.6-rc.2", "0.5.6-rc.10", "0.5.6", "0.5.7-rc.1"] {
            let dir = cache.join("updates").join(ver).join(nonce);
            fs::create_dir_all(&dir).unwrap();
            drop(acquire_update_cache_lease(&dir).unwrap());
            fs::write(dir.join("pkg.zip"), b"data").unwrap();
        }

        // Under 0.5.6-rc.2: rc.1 and rc.2 are obsolete; rc.10, 0.5.6, and 0.5.7-rc.1 are newer.
        prune_update_cache_dir(&cache, "0.5.6-rc.2").unwrap();
        assert!(!cache.join("updates/0.5.6-rc.1").exists());
        assert!(!cache.join("updates/0.5.6-rc.2").exists());
        assert!(cache.join("updates/0.5.6-rc.10").join(nonce).join("pkg.zip").exists());
        assert!(cache.join("updates/0.5.6").join(nonce).join("pkg.zip").exists());
        assert!(cache.join("updates/0.5.7-rc.1").join(nonce).join("pkg.zip").exists());

        // Under stable 0.5.6: rc.10 and 0.5.6 are obsolete; 0.5.7-rc.1 stays.
        prune_update_cache_dir(&cache, "0.5.6").unwrap();
        assert!(!cache.join("updates/0.5.6-rc.10").exists());
        assert!(!cache.join("updates/0.5.6").exists());
        assert!(cache.join("updates/0.5.7-rc.1").join(nonce).join("pkg.zip").exists());

        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn shared_update_cache_respects_active_lease_and_preserves_unknown_entries() {
        let cache = temp_dir("shared-cache");
        let leased_nonce = "11111111111111111111111111111111";
        let unknown_file_nonce = "22222222222222222222222222222222";
        let leased_dir = cache.join("updates/0.5.4").join(leased_nonce);
        let unknown_file_dir = cache.join("updates/0.5.4").join(unknown_file_nonce);
        let unknown_subdir = cache.join("updates/0.5.4/not-a-nonce");
        fs::create_dir_all(&leased_dir).unwrap();
        fs::create_dir_all(&unknown_file_dir).unwrap();
        fs::create_dir_all(&unknown_subdir).unwrap();
        drop(acquire_update_cache_lease(&unknown_file_dir).unwrap());
        fs::write(leased_dir.join("bmz.zip"), b"active").unwrap();
        fs::write(unknown_file_dir.join("bmz.zip"), b"old").unwrap();
        fs::write(unknown_file_dir.join("user-notes.txt"), b"keep me").unwrap();
        fs::write(unknown_subdir.join("custom.zip"), b"keep me").unwrap();

        let lease = acquire_update_cache_lease(&leased_dir).unwrap();

        prune_update_cache_dir(&cache, "0.5.5").unwrap();

        // Active leased nonce directory is completely untouched.
        assert!(leased_dir.join("bmz.zip").exists());
        // Known zip in unlocked nonce is removed, but unknown file and directory survive.
        assert!(!unknown_file_dir.join("bmz.zip").exists());
        assert!(unknown_file_dir.join("user-notes.txt").exists());
        assert!(unknown_subdir.join("custom.zip").exists());

        // Once the lease is released, the obsolete download is cleaned up cleanly.
        drop(lease);
        prune_update_cache_dir(&cache, "0.5.5").unwrap();
        assert!(!leased_dir.exists());
        assert!(unknown_file_dir.join("user-notes.txt").exists());
        assert!(unknown_subdir.join("custom.zip").exists());

        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn legacy_unleased_completed_packages_are_preserved_until_retention_expires() {
        let cache = temp_dir("legacy-unleased");
        let setup_nonce = "33333333333333333333333333333333";
        let zip_nonce = "44444444444444444444444444444444";
        let setup_dir = cache.join("updates/0.5.6").join(setup_nonce);
        let zip_dir = cache.join("updates/0.5.6").join(zip_nonce);
        fs::create_dir_all(&setup_dir).unwrap();
        fs::create_dir_all(&zip_dir).unwrap();
        // Legacy v0.5.5 client writes completed .exe / .zip without `.bmz-download.lock`.
        let setup_exe = setup_dir.join("bmz-player-0.5.6-windows-x64-setup.exe");
        let portable_zip = zip_dir.join("bmz-player-0.5.6-windows-x64-portable.zip");
        fs::write(&setup_exe, b"completed-setup").unwrap();
        fs::write(&portable_zip, b"completed-zip").unwrap();

        // Another v0.5.6 installation starting right now must preserve both legacy packages.
        prune_update_cache_dir(&cache, "0.5.6").unwrap();
        assert!(setup_exe.exists(), "recent legacy completed .exe must be preserved");
        assert!(portable_zip.exists(), "recent legacy completed .zip must be preserved");

        // Still preserved before the 7-day retention window elapses.
        let six_days_later =
            std::time::SystemTime::now() + std::time::Duration::from_secs(6 * 24 * 60 * 60);
        prune_update_cache_dir_at(&cache, "0.5.6", six_days_later).unwrap();
        assert!(setup_exe.exists(), "legacy .exe within retention window must stay");
        assert!(portable_zip.exists(), "legacy .zip within retention window must stay");

        // Once the retention window has elapsed and no process holds them open, prune cleanly.
        let eight_days_later =
            std::time::SystemTime::now() + std::time::Duration::from_secs(8 * 24 * 60 * 60);
        prune_update_cache_dir_at(&cache, "0.5.6", eight_days_later).unwrap();
        assert!(!cache.join("updates/0.5.6").exists());

        let _ = fs::remove_dir_all(&cache);
    }

    #[cfg(windows)]
    #[test]
    fn legacy_unleased_open_completed_package_stays_preserved_even_after_retention() {
        use std::os::windows::fs::OpenOptionsExt;

        let cache = temp_dir("legacy-unleased-open");
        let nonce = "55555555555555555555555555555555";
        let dir = cache.join("updates/0.5.6").join(nonce);
        fs::create_dir_all(&dir).unwrap();
        let setup_exe = dir.join("bmz-player-0.5.6-windows-x64-setup.exe");
        fs::write(&setup_exe, b"running-setup").unwrap();

        // Simulate an older client or running Setup holding a read handle to the .exe.
        const FILE_SHARE_READ: u32 = 1;
        let open_handle =
            OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&setup_exe).unwrap();

        let eight_days_later =
            std::time::SystemTime::now() + std::time::Duration::from_secs(8 * 24 * 60 * 60);
        prune_update_cache_dir_at(&cache, "0.5.6", eight_days_later).unwrap();
        assert!(setup_exe.exists(), "open legacy .exe must remain preserved");

        drop(open_handle);
        prune_update_cache_dir_at(&cache, "0.5.6", eight_days_later).unwrap();
        assert!(!cache.join("updates/0.5.6").exists());

        let _ = fs::remove_dir_all(&cache);
    }

    #[cfg(windows)]
    #[test]
    fn locked_unmodified_backup_retains_old_manifest_until_unlock_and_cleans_on_retry() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = temp_dir("locked-backup");
        let job = root.join("updater/job-0001-1");
        fs::create_dir_all(job.join("backup")).unwrap();

        let unmodified_dll = b"original-dll-bytes";
        let edited_skin = b"user-edited-skin";
        let old_manifest = make_manifest(
            PackageKind::Portable,
            "0.5.3",
            vec![
                ("bmz-player.exe", b"exe"),
                (crate::HELPER, b"helper"),
                ("sample.dll", unmodified_dll),
                ("resources/skins/default/skin.json", b"original-skin"),
            ],
        );
        let dll_backup = job.join("backup/0");
        let skin_backup = job.join("backup/1");
        let manifest_backup = job.join("backup/2");
        fs::write(&dll_backup, unmodified_dll).unwrap();
        fs::write(&skin_backup, edited_skin).unwrap();
        transaction::atomic_json(&manifest_backup, &old_manifest).unwrap();
        let journal = Journal {
            schema: 1,
            directory: "updater/job-0001-1".into(),
            operations: vec![
                Operation { path: "sample.dll".into(), existed: true, install: true },
                Operation {
                    path: "resources/skins/default/skin.json".into(),
                    existed: true,
                    install: true,
                },
                Operation { path: crate::MANIFEST.into(), existed: true, install: true },
            ],
            complete: true,
        };
        transaction::atomic_json(&job.join("result.json"), &journal).unwrap();

        // 1. Hold a share-read handle (no FILE_SHARE_DELETE) so hash verification succeeds
        //    but `remove_file` fails on Windows.
        const FILE_SHARE_READ: u32 = 1;
        let delete_lock =
            OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&dll_backup).unwrap();

        prune_completed_artifacts(&root).unwrap();

        assert!(dll_backup.exists(), "delete-locked backup remains");
        assert!(manifest_backup.exists(), "old manifest must remain while remove_file failed");
        assert!(skin_backup.exists(), "user-edited backup preserved");
        assert!(job.join("backup").join(PRESERVED_MANIFEST).exists());
        drop(delete_lock);

        // 2. Also verify exclusive lock (share_mode=0, unreadable during verification) keeps
        //    both the backup and the old manifest rather than misclassifying it as user-edited.
        let exclusive_lock = OpenOptions::new().read(true).share_mode(0).open(&dll_backup).unwrap();

        prune_completed_artifacts(&root).unwrap();

        assert!(dll_backup.exists(), "exclusively locked backup remains");
        assert!(manifest_backup.exists(), "old manifest must remain while read failed");

        // 3. Release lock and retry cleanup: now unmodified backup and old manifest are removed,
        //    while the user-edited backup and its preserved-manifest entry stay intact.
        drop(exclusive_lock);
        prune_completed_artifacts(&root).unwrap();

        assert!(!dll_backup.exists(), "unlocked unmodified backup must be removed on retry");
        assert!(
            !manifest_backup.exists(),
            "old manifest removed once all unmodified files are gone"
        );
        assert!(skin_backup.exists(), "user-edited backup must remain");
        let preserved = read_preserved_manifest(&job.join("backup").join(PRESERVED_MANIFEST));
        assert_eq!(
            preserved,
            vec![PreservedBackupEntry {
                backup: "1".into(),
                original_path: "resources/skins/default/skin.json".into(),
            }]
        );

        let _ = fs::remove_dir_all(&root);
    }
}
