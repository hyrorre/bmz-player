use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};

use super::{
    Layout, MigrationState, SQLITE_COMPANION_SUFFIXES, open_sqlite_source, path_exists,
    reject_link, sqlite_companion_path, sqlite_sources, verify_sqlite_integrity,
};

// Only one database is copied at a time while the migration lock is held.
// The private scratch directory is a sibling of data, never part of it.
const SCRATCH: &str = "sqlite-snapshot";

/// A previous attempt may have left an incomplete copy even though the
/// corresponding source was renamed or removed during the interruption.
/// Only inspect the snapshot paths. Files already moved into staging belong
/// to the user and must follow the normal transfer and rollback rules.
pub(super) fn rescue_unpaired_copies(layout: &Layout, state: &MigrationState) -> Result<()> {
    let staging = &layout.staging_data;
    reject_link(staging)?;
    let mut rescue: Option<PathBuf> = None;
    let mut check = |relative: &Path| -> Result<()> {
        let source = state.appdata.join(relative);
        reject_link(&source)?;
        if source.try_exists()? && source.metadata()?.is_file() {
            return Ok(());
        }
        let copy = staging.join(relative);
        let files = if relative.extension().is_some_and(|ext| ext == "db") {
            sqlite_sources(&copy)?
        } else {
            vec![copy]
        };
        for file in files {
            reject_link(&file)?;
            if !file.try_exists()? || !file.metadata()?.is_file() {
                continue;
            }
            let dir = match &rescue {
                Some(dir) => dir,
                None => {
                    let dir = tempfile::Builder::new()
                        .prefix("bmz-recovered-snapshots-")
                        .tempdir_in(&layout.install_root)?
                        .keep();
                    crate::stdio::stderr_line(format_args!(
                        "Warning: saving interrupted migration copies at {}",
                        dir.display()
                    ));
                    rescue.insert(dir)
                }
            };
            let target = dir.join(file.strip_prefix(staging)?);
            std::fs::create_dir_all(target.parent().context("missing recovery parent")?)?;
            std::fs::rename(&file, target)?;
        }
        Ok(())
    };
    check(Path::new("config.toml"))?;
    check(Path::new("library.db"))?;
    let profiles = staging.join("profiles");
    reject_link(&profiles)?;
    if profiles.try_exists()? && profiles.metadata()?.is_dir() {
        reject_link(&state.appdata.join("profiles"))?;
        for entry in std::fs::read_dir(&profiles)? {
            let entry = entry?;
            reject_link(&entry.path())?;
            if entry.file_type()?.is_dir() {
                let relative = Path::new("profiles").join(entry.file_name());
                reject_link(&state.appdata.join(&relative))?;
                check(&relative.join("profile.toml"))?;
                check(&relative.join("collection.db"))?;
            }
        }
    }
    Ok(())
}

pub(super) struct PublishedCopy {
    _lock: File,
    path: PathBuf,
}

/// Check the rebased file, not the original bytes. A ready SQLite snapshot
/// is self-contained, so a new WAL or rollback journal is also a change.
pub(super) fn lock_published_copy(
    state: &MigrationState,
    destination: &Path,
    source: &Path,
) -> Result<Option<PublishedCopy>> {
    let relative = source.strip_prefix(&state.appdata)?;
    let Some(expected) = state.destination_hashes.get(relative) else {
        return Ok(None);
    };
    let mut path = destination.to_owned();
    reject_link(&path)?;
    for part in relative {
        path.push(part);
        reject_link(&path)?;
    }
    if !path.is_file() {
        return Ok(None);
    }
    let mut file = open_sqlite_source(&path)?;
    if copy_and_hash(&mut file, io::sink())? != *expected
        || (path.extension().is_some_and(|ext| ext == "db") && sqlite_sources(&path)?.len() != 1)
    {
        return Ok(None);
    }
    Ok(Some(PublishedCopy { _lock: file, path }))
}

pub(super) fn discard_interrupted_copy(staging: &Path) -> Result<()> {
    let path = staging.join(SCRATCH);
    reject_link(&path)?;
    if path.try_exists()? {
        std::fs::remove_dir_all(path)?;
    }
    Ok(())
}

/// Preserve the exact bytes used for the snapshot. No SQLite connection
/// touches the source, including the lock page at the 1 GiB boundary.
fn copy_and_hash(file: &mut File, mut dest: impl Write) -> io::Result<String> {
    let length = file.metadata()?.len();
    let mut digest = Sha256::new();
    let mut buf = vec![0; 64 * 1024];
    let mut copied = 0;
    loop {
        let count = match file.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        if count == 0 {
            break;
        }
        dest.write_all(&buf[..count])?;
        digest.update(&buf[..count]);
        copied += count as u64;
    }
    if copied != length {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// Hold the whole file set exclusively until all persistent pages have
/// been copied. Never checkpoint or roll back a journal on the original.
pub(super) fn sqlite_database(
    appdata: &Path,
    src: &Path,
    dst: &Path,
    staging: &Path,
    after_copy: impl FnOnce(),
) -> Result<Vec<(PathBuf, String)>> {
    // Keep partial copies outside staging/data so even a crash while
    // resuming a move cannot publish them or roll them back into AppData.
    // A previous attempt may already have produced a full-sized destination.
    // The original is still in AppData until all databases have succeeded.
    // A crash during path rebasing can leave a hot journal or WAL next
    // to the previous snapshot. It belongs to that database alone.
    for file in sqlite_sources(dst)? {
        super::remove_staged_snapshot(&file)?;
    }
    let tmp = tempfile::Builder::new().prefix(SCRATCH).rand_bytes(0).tempdir_in(staging)?;
    let local = |path: &Path| -> Result<PathBuf> {
        Ok(tmp.path().join(path.file_name().context("missing SQLite file name")?))
    };
    let copy = local(src)?;
    reject_link(src)?;
    let sources = sqlite_sources(src)?;
    let mut files =
        sources.iter().map(|source| open_sqlite_source(source)).collect::<Result<Vec<_>>>()?;
    let mut hashes = Vec::with_capacity(sources.len());
    let shm = sqlite_companion_path(src, "-shm");
    for (source, file) in sources.iter().zip(&mut files) {
        let hash = if *source == shm {
            // SQLite must rebuild the WAL index from the captured WAL.
            copy_and_hash(file, io::sink())?
        } else {
            copy_and_hash(file, File::create_new(local(source)?)?)?
        };
        hashes.push((source.strip_prefix(appdata)?.to_owned(), hash));
    }
    ensure!(
        sqlite_sources(src)? == sources,
        "SQLite file set changed while copying {}",
        src.display()
    );
    drop(files);
    after_copy();

    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let output = tmp.path().join("output.db");
    let dst_str = output
        .to_str()
        .with_context(|| format!("non-UTF-8 migration destination path: {}", output.display()))?;
    let conn = Connection::open_with_flags(
        &copy,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.execute("VACUUM INTO ?1", [dst_str]).with_context(|| {
        format!("failed to snapshot SQLite database {} to {}", src.display(), dst.display())
    })?;
    drop(conn);
    verify_sqlite_integrity(&output)?;
    ensure!(sqlite_sources(dst)?.len() == 1, "SQLite companion appeared at {}", dst.display());
    std::fs::rename(&output, dst)?;
    tmp.close()?;
    Ok(hashes)
}

/// Keep the main database locked while checking all sidecars. The saved
/// relative paths are lookup keys only, never destinations for deletion.
pub(super) fn remove_verified(
    state: &MigrationState,
    path: &Path,
    published: Option<&PublishedCopy>,
    after_verification: impl FnOnce(),
) -> Result<bool> {
    let sqlite = path.extension().is_some_and(|ext| ext == "db");
    let sources = if sqlite { sqlite_sources(path)? } else { vec![path.to_owned()] };
    if sqlite {
        for suffix in SQLITE_COMPANION_SUFFIXES {
            let other = sqlite_companion_path(path, suffix);
            if state.snapshot_hashes.contains_key(other.strip_prefix(&state.appdata)?)
                && !sources.contains(&other)
            {
                return Ok(false);
            }
        }
    }
    let mut expected = Vec::with_capacity(sources.len());
    for source in &sources {
        let Some(hash) = state.snapshot_hashes.get(source.strip_prefix(&state.appdata)?) else {
            return Ok(false);
        };
        if !source.is_file() {
            return Ok(false);
        }
        expected.push(hash);
    }
    let mut files = Vec::with_capacity(sources.len());
    for source in sources {
        #[cfg(windows)]
        let file = bmz_updater::installer::open_for_verified_removal(&source);
        #[cfg(not(windows))]
        let file = File::open(&source);
        let file = file.with_context(|| format!("failed to lock {}", source.display()))?;
        files.push((source, file));
    }
    for ((_, file), &hash) in files.iter_mut().zip(&expected) {
        if copy_and_hash(file, io::sink())? != *hash {
            return Ok(false);
        }
    }
    after_verification();
    if sqlite {
        for suffix in SQLITE_COMPANION_SUFFIXES {
            let other = sqlite_companion_path(path, suffix);
            if !files.iter().any(|(known, _)| *known == other) && path_exists(&other)? {
                return Ok(false);
            }
        }
    }
    // Automatic migration only runs on Windows. Other platforms exercise it
    // in tests without Windows sharing restrictions.
    #[cfg(not(windows))]
    for ((source, _), hash) in files.iter().zip(expected) {
        if copy_and_hash(&mut File::open(source)?, io::sink())? != *hash {
            return Ok(false);
        }
    }
    // The destination lock protects the main file only. A sync may have
    // added a WAL, SHM or journal during the (potentially long) source scan.
    if sqlite
        && let Some(copy) = published
        && sqlite_sources(&copy.path)?.len() != 1
    {
        return Ok(false);
    }
    // Mark and close the database last, after all companions.
    files.reverse();
    #[cfg(windows)]
    if !bmz_updater::installer::mark_verified_files_for_removal(&files)? {
        return Ok(false);
    }
    for (_source, file) in files {
        drop(file);
        #[cfg(not(windows))]
        super::remove_file_if_exists(&_source)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_fingerprint_and_copy_cover_every_byte_including_the_tail() {
        let mut file = tempfile::tempfile().unwrap();
        let bytes = vec![5; 128 * 1024 + 17];
        file.write_all(&bytes).unwrap();
        use std::io::Seek;
        file.rewind().unwrap();
        let mut copy = Vec::new();
        let hash = copy_and_hash(&mut file, &mut copy).unwrap();
        assert_eq!(bytes, copy);
        assert_eq!(hash, format!("{:x}", Sha256::digest(&copy)));
        *copy.last_mut().unwrap() += 1;
        assert_ne!(hash, format!("{:x}", Sha256::digest(&copy)));
    }
}
