//! Retire known app-local DLLs after a successful Inno Setup upgrade to SxS.

use crate::{
    manifest::{PackageKind, PackageManifest, checked_path, reject_link},
    transaction,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

const BACKUP: &str = "updater/installer-dll-backup";
const PREVIOUS: &str = "updater/installer-dll-backup/previous-package.json";
const MANAGED_DATA_FILES: [&str; 6] = [
    "config.toml",
    "library.db",
    "library.db-wal",
    "library.db-shm",
    "library.db-journal",
    ".bmz-data-migration.lock",
];
const MANAGED_DATA_DIRS: [&str; 4] = ["profiles", "cache", "logs", "skins"];
const MANAGED_UPDATER_FILES: [&str; 5] =
    ["bmz-package.json", "bmz-updater.exe", "instance.lock", "update.lock", "active.json"];
const MANAGED_UPDATER_DIRS: [&str; 2] = ["installer-dll-backup", "legacy-backups"];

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
/// parent directories, preserving unknown files, and reporting every genuine deletion failure.
pub fn purge_installer_data(install_dir: &Path) -> Result<()> {
    let install_dir = validate_purge_root(install_dir)?;
    let mut failures = Vec::new();
    purge_managed_data_root(&install_dir.join("data"), &mut failures);
    purge_managed_updater_dir(&install_dir.join("updater"), &mut failures);
    remove_dir_if_empty(&install_dir, &mut failures);
    finish_purge(failures)
}

/// Remove only BMZ-managed files inside explicitly confirmed legacy AppData directories
/// (`%APPDATA%\BMZ Player` and `%LOCALAPPDATA%\BMZ Player`), checking every path component
/// including parent directories for symlinks/reparse points and preserving unknown files.
pub fn purge_legacy_appdata(roaming_dir: &Path, local_dir: &Path) -> Result<()> {
    let mut failures = Vec::new();
    match validate_purge_root(roaming_dir) {
        Ok(dir) => purge_managed_data_root(&dir, &mut failures),
        Err(error) => {
            record_failure(&mut failures, format!("{}: {error:#}", roaming_dir.display()))
        }
    }
    match validate_purge_root(local_dir) {
        Ok(dir) => match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => {
                safe_remove_dir_tree(&dir.join("cache"), &mut failures);
                safe_remove_dir_tree(&dir.join("logs"), &mut failures);
                remove_dir_if_empty(&dir, &mut failures);
            }
            Ok(_) => record_failure(
                &mut failures,
                format!("expected directory, refusing to purge {}", dir.display()),
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => record_failure(
                &mut failures,
                format!("failed to inspect {}: {error}", dir.display()),
            ),
        },
        Err(error) => record_failure(&mut failures, format!("{}: {error:#}", local_dir.display())),
    }
    finish_purge(failures)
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

fn purge_managed_data_root(data_root: &Path, failures: &mut Vec<String>) {
    if let Err(error) = reject_link(data_root) {
        record_failure(
            failures,
            format!("refusing to purge link/reparse point {}: {error:#}", data_root.display()),
        );
        return;
    }
    match fs::symlink_metadata(data_root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            record_failure(
                failures,
                format!("expected directory, refusing to purge {}", data_root.display()),
            );
            return;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            record_failure(failures, format!("failed to inspect {}: {error}", data_root.display()));
            return;
        }
    }
    for file in MANAGED_DATA_FILES {
        safe_remove_file(&data_root.join(file), failures);
    }
    for dir in MANAGED_DATA_DIRS {
        safe_remove_dir_tree(&data_root.join(dir), failures);
    }
    remove_dir_if_empty(data_root, failures);
}

fn purge_managed_updater_dir(updater_dir: &Path, failures: &mut Vec<String>) {
    if let Err(error) = reject_link(updater_dir) {
        record_failure(
            failures,
            format!("refusing to purge link/reparse point {}: {error:#}", updater_dir.display()),
        );
        return;
    }
    match fs::symlink_metadata(updater_dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            record_failure(
                failures,
                format!("expected directory, refusing to purge {}", updater_dir.display()),
            );
            return;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            record_failure(
                failures,
                format!("failed to inspect {}: {error}", updater_dir.display()),
            );
            return;
        }
    }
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
    remove_dir_if_empty(updater_dir, failures);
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
}
