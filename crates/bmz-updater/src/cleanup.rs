//! Safe, idempotent cleanup of completed updater jobs and backups.
//!
//! Only verified, unmodified old package files matching an old manifest are removed.
//! User-modified files, unknown files, active/incomplete jobs, and recovery inputs are preserved.

use crate::{
    manifest::{PackageKind, PackageManifest, checked_path, reject_link},
    transaction::{self, Journal},
};
use anyhow::Result;
use serde::Serialize;
use std::{collections::HashMap, fs, path::Path};

/// Number of completed log-only job directories to retain for diagnostics.
pub const MAX_RETAINED_COMPLETED_JOB_LOGS: usize = 5;

const PRESERVED_MANIFEST: &str = "preserved-manifest.json";
const INSTALLER_DLL_BACKUP: &str = "updater/installer-dll-backup";
const INSTALLER_PREVIOUS_MANIFEST: &str = "updater/installer-dll-backup/previous-package.json";

#[derive(Debug, Serialize)]
struct PreservedBackupEntry {
    backup: String,
    original_path: String,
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

    let mut preserved = Vec::new();
    let mut kept_any = false;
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
                preserved.push(PreservedBackupEntry {
                    backup: name_str.to_string(),
                    original_path: op.path.clone(),
                });
            }
            continue;
        }
        let verified_unmodified = old_entries
            .get(op.path.as_str())
            .is_some_and(|file_entry| file_entry.matches(&path, &mut || Ok(())).unwrap_or(false));
        if verified_unmodified {
            if fs::remove_file(&path).is_err() {
                kept_any = true;
            }
        } else {
            kept_any = true;
            preserved.push(PreservedBackupEntry {
                backup: name_str.to_string(),
                original_path: op.path.clone(),
            });
        }
    }

    // Remove the backed-up old manifest only after verifying all other files in the backup.
    for (_, _, path) in deferred_manifest_files {
        if fs::remove_file(&path).is_err() {
            kept_any = true;
        }
    }

    if !preserved.is_empty() {
        preserved.sort_by(|a, b| a.original_path.cmp(&b.original_path));
        let _ = transaction::atomic_json(&backup_dir.join(PRESERVED_MANIFEST), &preserved);
        return Ok(JobPruneOutcome::RetainedWithBackup);
    }

    if kept_any {
        return Ok(JobPruneOutcome::RetainedWithBackup);
    }

    let preserved_manifest = backup_dir.join(PRESERVED_MANIFEST);
    if preserved_manifest.try_exists().unwrap_or(false) {
        let _ = fs::remove_file(&preserved_manifest);
    }
    if fs::remove_dir(&backup_dir).is_ok() {
        Ok(JobPruneOutcome::LogOnly)
    } else {
        Ok(JobPruneOutcome::RetainedWithBackup)
    }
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

/// Remove stale download caches in `{cache_dir}/updates/` for versions `<= current_version`
/// and abandoned `.download` files older than 24 hours.
pub fn prune_update_cache_dir(cache_dir: &Path, current_version: &str) -> Result<()> {
    let updates_dir = cache_dir.join("updates");
    if !updates_dir.try_exists()? || reject_link(&updates_dir).is_err() {
        return Ok(());
    }
    let current = parse_semver_key(current_version);
    let stale_cutoff =
        std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(24 * 60 * 60));

    for entry in fs::read_dir(&updates_dir)? {
        let entry = entry?;
        let version_dir = entry.path();
        if reject_link(&version_dir).is_err() || !fs::symlink_metadata(&version_dir)?.is_dir() {
            continue;
        }
        let version_name = entry.file_name();
        let Some(version_str) = version_name.to_str() else { continue };
        let is_obsolete_version = current.as_ref().is_some_and(|cur| {
            parse_semver_key(version_str).is_some_and(|dir_ver| dir_ver <= *cur)
        });
        if is_obsolete_version {
            remove_cache_version_dir(&version_dir);
        } else if let Some(cutoff) = stale_cutoff {
            prune_stale_partial_downloads(&version_dir, cutoff);
        }
    }
    let _ = fs::remove_dir(&updates_dir);
    Ok(())
}

fn remove_cache_version_dir(version_dir: &Path) {
    let Ok(entries) = fs::read_dir(version_dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if reject_link(&path).is_err() {
            continue;
        }
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            let _ = fs::remove_dir_all(&path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
    let _ = fs::remove_dir(version_dir);
}

fn prune_stale_partial_downloads(version_dir: &Path, cutoff: std::time::SystemTime) {
    let Ok(entries) = fs::read_dir(version_dir) else { return };
    for entry in entries.flatten() {
        let nonce_dir = entry.path();
        if reject_link(&nonce_dir).is_err()
            || !fs::symlink_metadata(&nonce_dir).is_ok_and(|m| m.is_dir())
        {
            continue;
        }
        let Ok(files) = fs::read_dir(&nonce_dir) else { continue };
        for file in files.flatten() {
            let file_path = file.path();
            let is_download = file_path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("download"));
            if !is_download || reject_link(&file_path).is_err() {
                continue;
            }
            let modified = fs::symlink_metadata(&file_path).ok().and_then(|m| m.modified().ok());
            if modified.is_some_and(|t| t <= cutoff) {
                let _ = fs::remove_file(&file_path);
            }
        }
        let _ = fs::remove_dir(&nonce_dir);
    }
    let _ = fs::remove_dir(version_dir);
}

fn parse_semver_key(raw: &str) -> Option<(u64, u64, u64, bool, String)> {
    let trimmed = raw.trim().trim_start_matches('v');
    let without_build = trimmed.split('+').next()?;
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, pre.is_none(), pre.unwrap_or_default().to_string()))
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
        let old_dir = cache.join("updates/0.5.4/nonce1");
        let cur_dir = cache.join("updates/0.5.5/nonce2");
        let new_dir = cache.join("updates/0.6.0/nonce3");
        fs::create_dir_all(&old_dir).unwrap();
        fs::create_dir_all(&cur_dir).unwrap();
        fs::create_dir_all(&new_dir).unwrap();
        fs::write(old_dir.join("old.zip"), b"old").unwrap();
        fs::write(cur_dir.join("cur.zip"), b"cur").unwrap();
        fs::write(new_dir.join("new.zip"), b"new").unwrap();

        prune_update_cache_dir(&cache, "0.5.5").unwrap();

        assert!(!cache.join("updates/0.5.4").exists());
        assert!(!cache.join("updates/0.5.5").exists());
        assert!(new_dir.join("new.zip").exists());

        let _ = fs::remove_dir_all(&cache);
    }
}
