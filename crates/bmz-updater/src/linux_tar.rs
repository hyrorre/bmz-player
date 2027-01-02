//! Linux tar.gz packages: the build manifest inside the archive, safe extraction, and the
//! replacement of an extracted package in place, with rollback.
//!
//! The player downloads and checks the update, then hands it to the helper (`bmz-updater`),
//! which applies it once every BMZ process of the package has exited. The helper runs from a
//! copy in `updater/`, outside the files it replaces, so the launcher can also run it to finish
//! or undo an update that was interrupted, before anything in `bin/` or `lib/` starts.
//!
//! Top-level entries (`bin`, `lib`, `resources`, ...) are swapped as a whole; top-level files
//! such as the launcher are replaced with one rename and never go missing. Entries that the old
//! package did not ship, such as files a user added under `resources`, move into the new tree
//! first; the package's `data/` directory and the work directory are never touched.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::Path,
};

mod apply;
mod extract;
mod helper;
mod locks;
mod report;

pub use apply::{
    Applied, Recovered, WorkDir, apply, apply_reporting, new_work_dir, pending_update, prepare,
    prune_stale_jobs, recover,
};
pub use extract::{Extracted, extract, package_dir_name};
pub use helper::{
    apply_command, check_version, recover_command, restart_command, restart_dir, start,
};
pub use locks::{
    Notice, NoticeKind, Startup, recover_exclusive, startup, startup_deferred, take_notice,
};
pub use report::{Outcome, READY, READY_FD_ENV, Report};

/// The layout and journal version this reader applies. A package that needs more is
/// refused, and the release page is shown instead.
pub const PROTOCOL: u32 = 1;
pub const MANIFEST: &str = "build-manifest.json";
pub const LAUNCHER: &str = "bmz-player";
pub const TARGET: &str = "x86_64-unknown-linux-gnu";
/// The helper that applies updates and recovers interrupted ones.
pub const HELPER: &str = "bin/bmz-updater";
/// Libraries in `lib/` that the helper loads besides glibc. They are copied next to the helper
/// copy in `updater/`, so it runs while `lib/` is being replaced. `installer/linux-tar/verify.py`
/// checks that the helper needs nothing else.
pub const HELPER_LIBRARIES: &[&str] = &["libgcc_s.so.1"];
/// Set for the launcher by the helper itself (the check of the new version), and once by the
/// launcher after a recovery: the launcher then skips its own recovery step.
pub const RECOVERED_ENV: &str = "BMZ_UPDATE_RECOVERED";
/// Set when the player starts the launcher again because the package changed under it, so a
/// mismatch that persists does not restart it forever.
pub const RESTARTED_ENV: &str = "BMZ_UPDATE_RESTARTED";
/// Never part of a package: the update work directory and the portable data directory.
const RESERVED: &[&str] = &[crate::WORK_DIR, "data"];
const MAX_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 200_000;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// `build-manifest.json` from `installer/linux-tar/manifest.py`. Only the fields the
/// updater needs are read; the rest describes the build and the corresponding sources.
#[derive(Debug, Clone, Deserialize)]
pub struct BuildManifest {
    pub schema: u32,
    pub version: String,
    pub target: String,
    /// Absent in packages built before in-app updates, which need protocol 1.
    #[serde(default = "first_protocol")]
    pub min_updater_protocol: u32,
    pub files: BuildFiles,
}

fn first_protocol() -> u32 {
    1
}

#[derive(Debug, Clone, Deserialize)]
pub struct BuildFiles {
    /// Every file and symlink of the runtime archive except the manifest itself.
    pub runtime: BTreeMap<String, Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Entry {
    File(FileEntry),
    Symlink(SymlinkEntry),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub sha256: String,
    pub size: u64,
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SymlinkEntry {
    pub symlink: String,
}

impl BuildManifest {
    pub fn read(root: &Path) -> Result<Self> {
        let path = root.join(MANIFEST);
        crate::manifest::reject_link(&path)?;
        let file = File::open(&path).with_context(|| format!("open {}", path.display()))?;
        ensure!(file.metadata()?.len() <= MAX_MANIFEST_BYTES, "build manifest too large");
        let mut bytes = Vec::new();
        file.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut bytes)?;
        let manifest: Self = serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid build manifest {}", path.display()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.schema == 2, "unsupported build manifest schema {}", self.schema);
        ensure!(self.target == TARGET, "unsupported package target {}", self.target);
        let version = crate::manifest::version(&self.version)?;
        ensure!(version.to_string() == self.version, "noncanonical package version");
        ensure!(self.min_updater_protocol > 0, "invalid updater protocol");
        let files = &self.files.runtime;
        ensure!(!files.is_empty() && files.len() <= MAX_ENTRIES, "invalid package file count");
        for (path, entry) in files {
            package_path(path)?;
            match entry {
                Entry::File(file) => {
                    ensure!(lower_hex(&file.sha256), "invalid hash for {path}");
                    ensure!(file.size <= MAX_FILE_BYTES, "file too large: {path}");
                }
                Entry::Symlink(link) => symlink_target(path, &link.symlink)?,
            }
        }
        // A path cannot be both a file and the directory of another file.
        for path in files.keys() {
            for ancestor in ancestors(path) {
                ensure!(!files.contains_key(ancestor), "package path below a file: {path}");
            }
        }
        Ok(())
    }

    /// Entries directly below the package directory, the manifest included.
    pub fn top_level(&self) -> BTreeSet<String> {
        self.files
            .runtime
            .keys()
            .map(|path| path.split('/').next().unwrap_or(path).to_owned())
            .chain([MANIFEST.to_owned()])
            .collect()
    }

    /// Directories that contain package entries.
    pub fn directories(&self) -> BTreeSet<&str> {
        self.files.runtime.keys().flat_map(|path| ancestors(path)).collect()
    }

    pub fn total_size(&self) -> u64 {
        self.files
            .runtime
            .values()
            .map(|entry| match entry {
                Entry::File(file) => file.size,
                Entry::Symlink(_) => 0,
            })
            .sum()
    }
}

/// `a/b/c` yields `a/b` and `a`.
pub(crate) fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    let mut rest = path;
    std::iter::from_fn(move || {
        let (parent, _) = rest.rsplit_once('/')?;
        rest = parent;
        Some(parent)
    })
}

fn lower_hex(value: &str) -> bool {
    value.len() == 64
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// A relative path below the package directory, with `/` separators.
pub(crate) fn package_path(path: &str) -> Result<()> {
    ensure!(!path.is_empty() && !path.contains('\0'), "invalid package path {path:?}");
    let mut components = path.split('/');
    let first = components.next().unwrap_or_default();
    ensure!(!RESERVED.contains(&first) && path != MANIFEST, "reserved package path {path:?}");
    for component in path.split('/') {
        ensure!(
            !component.is_empty() && component != "." && component != "..",
            "invalid package path {path:?}"
        );
    }
    Ok(())
}

/// Package symlinks are relative and stay inside the package directory.
pub(crate) fn symlink_target(path: &str, target: &str) -> Result<()> {
    ensure!(
        !target.is_empty() && !target.starts_with('/') && !target.contains('\0'),
        "invalid symlink target for {path}"
    );
    let mut depth = path.matches('/').count();
    for component in target.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                depth = depth.checked_sub(1).with_context(|| {
                    format!("symlink leaves the package directory: {path} -> {target}")
                })?;
            }
            _ => depth += 1,
        }
    }
    Ok(())
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Whether this process may rename entries in `path`, a directory.
pub fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is a valid NUL-terminated string for the duration of the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

/// Whether the package directory and its top-level directories can be replaced.
pub fn package_writable(root: &Path) -> bool {
    writable(root)
        && BuildManifest::read(root).is_ok_and(|manifest| {
            manifest.top_level().iter().all(|name| {
                let path = root.join(name);
                !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) || writable(&path)
            })
        })
}

pub fn available_space(path: &Path) -> Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: statvfs fills the zeroed struct; `path` is NUL-terminated.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // The field types are narrower on 32-bit targets.
    #[allow(clippy::useless_conversion)]
    let (blocks, size) = (u64::from(stat.f_bavail), u64::from(stat.f_frsize));
    Ok(blocks.saturating_mul(size))
}

/// A lock file in the work directory. `None` when the package directory is read-only and the
/// file does not exist yet: such a package cannot be updated in place by this user.
pub(crate) fn open_lock(root: &Path, name: &str) -> Result<Option<File>> {
    let work = root.join(crate::WORK_DIR);
    crate::manifest::reject_link(&work)?;
    let path = root.join(name);
    crate::manifest::reject_link(&path)?;
    match File::open(&path) {
        Ok(file) => return Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let created = fs::create_dir_all(&work).and_then(|()| {
        match File::options().read(true).write(true).create_new(true).open(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => File::open(&path),
            result => result,
        }
    });
    match created {
        Ok(file) => Ok(Some(file)),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error).with_context(|| format!("create {}", path.display())),
    }
}

/// What a directory holds, read without following symlinks.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    pub entries: BTreeMap<String, Entry>,
    pub directories: BTreeSet<String>,
}

/// Reads every entry below `root` except those `skip` names, hashing every file. Only
/// directories, regular files and symlinks are accepted. `strict_modes` also requires the
/// modes that extraction gives files (0755 and 0644). `hashed` gets the size of each file
/// once it is hashed.
pub(crate) fn scan_tree(
    root: &Path,
    skip: &dyn Fn(&str) -> bool,
    strict_modes: bool,
    hashed: &mut dyn FnMut(u64),
) -> Result<Tree> {
    use std::os::unix::fs::PermissionsExt;
    let mut tree = Tree::default();
    let mut pending = vec![String::new()];
    while let Some(relative) = pending.pop() {
        let directory = if relative.is_empty() { root.to_path_buf() } else { root.join(&relative) };
        for item in fs::read_dir(&directory)? {
            let item = item?;
            let name = item.file_name().into_string().map_err(|name| {
                anyhow::anyhow!("unsupported file name: {}", directory.join(name).display())
            })?;
            let path =
                if relative.is_empty() { name.clone() } else { format!("{relative}/{name}") };
            if skip(&path) {
                continue;
            }
            ensure!(tree.entries.len() <= MAX_ENTRIES, "too many entries in {}", root.display());
            let meta = fs::symlink_metadata(item.path())?;
            let kind = meta.file_type();
            if kind.is_symlink() {
                let target = fs::read_link(item.path())?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("unsupported symlink target: {path}"))?;
                tree.entries.insert(path, Entry::Symlink(SymlinkEntry { symlink: target }));
            } else if kind.is_dir() {
                tree.directories.insert(path.clone());
                pending.push(path);
            } else if kind.is_file() {
                let mode = meta.permissions().mode() & 0o7777;
                ensure!(
                    !strict_modes || mode == 0o755 || mode == 0o644,
                    "unexpected mode {mode:o} for {path}"
                );
                let sha256 = crate::manifest::hash_file(&item.path())?;
                hashed(meta.len());
                let executable = mode & 0o111 != 0;
                tree.entries
                    .insert(path, Entry::File(FileEntry { sha256, size: meta.len(), executable }));
            } else {
                bail!("unsupported file type: {path}");
            }
        }
    }
    Ok(tree)
}

/// Whether `path` is exactly the package entry `expected`: the same symlink target, or a
/// regular file with the same size, executable bit and content.
pub(crate) fn same_entry(path: &Path, expected: &Entry) -> Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(path)?;
    Ok(match expected {
        Entry::Symlink(link) => {
            meta.file_type().is_symlink()
                && fs::read_link(path)?.as_os_str() == link.symlink.as_str()
        }
        Entry::File(file) => {
            meta.is_file()
                && meta.len() == file.size
                && (meta.permissions().mode() & 0o111 != 0) == file.executable
                && crate::manifest::hash_file(path)? == file.sha256
        }
    })
}

/// A tree matches its manifest: the same entries and no directory that holds none of them.
/// `hashed` gets the size of each file once it is hashed.
pub(crate) fn verify_tree(
    root: &Path,
    manifest: &BuildManifest,
    what: &str,
    hashed: &mut dyn FnMut(u64),
) -> Result<()> {
    let tree = scan_tree(root, &|path| path == MANIFEST, true, hashed)?;
    bail_mismatch(&tree.entries, &manifest.files.runtime, what)?;
    let expected = manifest.directories();
    if let Some(extra) = tree.directories.iter().find(|dir| !expected.contains(dir.as_str())) {
        bail!("{what} has a directory that its build manifest does not list: {extra}");
    }
    Ok(())
}

fn first_mismatch(
    actual: &BTreeMap<String, Entry>,
    expected: &BTreeMap<String, Entry>,
) -> Option<String> {
    expected
        .iter()
        .find(|(path, entry)| actual.get(*path) != Some(entry))
        .map(|(path, _)| path.clone())
        .or_else(|| actual.keys().find(|path| !expected.contains_key(*path)).cloned())
}

fn bail_mismatch(
    actual: &BTreeMap<String, Entry>,
    expected: &BTreeMap<String, Entry>,
    what: &str,
) -> Result<()> {
    if let Some(path) = first_mismatch(actual, expected) {
        bail!("{what} does not match its build manifest: {path}");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
