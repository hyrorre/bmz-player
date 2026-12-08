//! Retire known app-local DLLs after a successful Inno Setup upgrade to SxS.

use crate::{
    manifest::{PackageKind, PackageManifest, checked_path},
    transaction,
};
use anyhow::{Result, ensure};
use std::{fs, path::Path, time::SystemTime};

const BACKUP: &str = "updater/installer-dll-backup";
const PREVIOUS: &str = "updater/installer-dll-backup/previous-package.json";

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
}
