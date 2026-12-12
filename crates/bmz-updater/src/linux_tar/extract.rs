use super::{BuildManifest, Entry, FileEntry, MANIFEST, MAX_ENTRIES, PROTOCOL, SymlinkEntry};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufReader, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tar::EntryType;

/// A larger archive cannot come from a release: `release.json` limits assets to 2 GiB.
const MAX_EXTRACTED_BYTES: u64 = 16 * 1024 * 1024 * 1024;

/// The directory name inside the runtime archive (`installer/linux-tar/build.sh`).
pub fn package_dir_name(version: &str) -> String {
    format!("bmz-player-v{version}-linux-x64")
}

#[derive(Debug)]
pub struct Extracted {
    /// `<stage>/bmz-player-v<version>-linux-x64`
    pub root: PathBuf,
    pub manifest: BuildManifest,
    /// SHA-256 of the extracted `build-manifest.json`, which ties the staged tree to it.
    pub manifest_sha256: String,
}

/// Extracts a runtime archive into the new directory `stage` and checks every file, mode and
/// symlink against the build manifest inside it. Only directories, regular files, symlinks and
/// hard links below the single package directory are accepted.
pub fn extract(
    archive: &Path,
    stage: &Path,
    version: &str,
    mut checkpoint: impl FnMut() -> Result<()>,
) -> Result<Extracted> {
    let top = package_dir_name(version);
    let prefix = format!("{top}/");
    fs::create_dir(stage).with_context(|| format!("create {}", stage.display()))?;
    let root = stage.join(&top);
    fs::create_dir(&root)?;
    let gzip = flate2::read::GzDecoder::new(BufReader::new(File::open(archive)?));
    let mut tar = tar::Archive::new(gzip);
    let mut found = BTreeMap::new();
    let mut directories = BTreeSet::new();
    let mut manifest_seen = false;
    let mut extracted = 0u64;
    let mut count = 0usize;
    for entry in tar.entries()? {
        checkpoint()?;
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if matches!(kind, EntryType::XGlobalHeader) {
            continue;
        }
        count += 1;
        ensure!(count <= MAX_ENTRIES + 1024, "too many entries in the update archive");
        let name = String::from_utf8(entry.path_bytes().into_owned())
            .context("non-UTF-8 path in the update archive")?;
        let name = name.trim_end_matches('/');
        if name == top {
            ensure!(kind.is_dir(), "unexpected package directory entry");
            continue;
        }
        let relative = name
            .strip_prefix(&prefix)
            .with_context(|| format!("update archive entry outside the package: {name}"))?
            .to_owned();
        if relative != MANIFEST {
            super::package_path(&relative)?;
        }
        ensure!(
            !found.contains_key(&relative),
            "duplicate entry in the update archive: {relative}"
        );
        // Never write through a symlink or below a file that this archive created.
        for ancestor in super::ancestors(&relative) {
            ensure!(!found.contains_key(ancestor), "update archive entry below a file: {relative}");
        }
        let path = root.join(&relative);
        if kind.is_dir() {
            fs::create_dir_all(&path)?;
            directories.insert(relative);
            continue;
        }
        fs::create_dir_all(path.parent().context("missing parent")?)?;
        let item = match kind {
            EntryType::Regular | EntryType::Continuous => {
                let executable = entry.header().mode()? & 0o111 != 0;
                let size = entry.header().size()?;
                extracted = extracted.saturating_add(size);
                ensure!(extracted <= MAX_EXTRACTED_BYTES, "update archive too large");
                let mut output = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)
                    .with_context(|| format!("create {}", path.display()))?;
                let sha256 = copy_hashing(&mut entry, &mut output, size, &mut checkpoint)
                    .with_context(|| format!("extract {relative}"))?;
                // Creation honors umask. Set the verified package modes on the open file
                // without changing the process-wide mask or inheriting other tar mode bits.
                let mode = if executable { 0o755 } else { 0o644 };
                output
                    .set_permissions(fs::Permissions::from_mode(mode))
                    .with_context(|| format!("set permissions for {relative}"))?;
                Entry::File(FileEntry { sha256, size, executable })
            }
            EntryType::Symlink => {
                let target =
                    entry.link_name_bytes().context("symlink without a target")?.into_owned();
                let target =
                    String::from_utf8(target).context("non-UTF-8 symlink in the update archive")?;
                super::symlink_target(&relative, &target)?;
                std::os::unix::fs::symlink(&target, &path)?;
                Entry::Symlink(SymlinkEntry { symlink: target })
            }
            EntryType::Link => {
                // GNU tar stores a second name of an archived file as a hard link.
                let target =
                    entry.link_name_bytes().context("hard link without a target")?.into_owned();
                let target = String::from_utf8(target)
                    .context("non-UTF-8 hard link in the update archive")?;
                let target = target
                    .strip_prefix(&prefix)
                    .with_context(|| format!("hard link outside the package: {relative}"))?;
                let Some(Entry::File(file)) = found.get(target).cloned() else {
                    bail!("hard link to a missing file: {relative}");
                };
                extracted = extracted.saturating_add(file.size);
                ensure!(extracted <= MAX_EXTRACTED_BYTES, "update archive too large");
                fs::copy(root.join(target), &path)?;
                Entry::File(file)
            }
            other => bail!("unsupported entry type {other:?} in the update archive: {relative}"),
        };
        if relative == MANIFEST {
            ensure!(matches!(item, Entry::File(_)), "the build manifest is not a file");
            manifest_seen = true;
        } else {
            found.insert(relative, item);
        }
    }
    ensure!(manifest_seen, "the update archive has no {MANIFEST}");
    let manifest = BuildManifest::read(&root)?;
    ensure!(manifest.version == version, "update archive version mismatch: {}", manifest.version);
    ensure!(
        manifest.min_updater_protocol <= PROTOCOL,
        "this update needs a newer updater (protocol {}); update from the release page",
        manifest.min_updater_protocol
    );
    super::bail_mismatch(&found, &manifest.files.runtime, "the update archive")?;
    // An empty directory would be moved into the package without any manifest entry.
    let expected = manifest.directories();
    if let Some(extra) = directories.iter().find(|dir| !expected.contains(dir.as_str())) {
        bail!("the update archive has a directory that its build manifest does not list: {extra}");
    }
    sync_filesystem(&root)?;
    let manifest_sha256 = crate::manifest::hash_file(&root.join(MANIFEST))?;
    Ok(Extracted { root, manifest, manifest_sha256 })
}

fn copy_hashing(
    input: &mut impl Read,
    output: &mut File,
    size: u64,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1024 * 1024];
    let mut copied = 0u64;
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        checkpoint()?;
        hasher.update(&buffer[..read]);
        output.write_all(&buffer[..read])?;
        copied += read as u64;
    }
    ensure!(copied == size, "truncated file in the update archive");
    Ok(format!("{:x}", hasher.finalize()))
}

/// One flush for the whole extracted tree instead of one per file.
fn sync_filesystem(path: &Path) -> Result<()> {
    use std::os::fd::AsRawFd;
    let directory = File::open(path)?;
    // SAFETY: the descriptor stays open for the duration of the call.
    if unsafe { libc::syncfs(directory.as_raw_fd()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
