use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

use super::{
    MigrationState, SQLITE_COMPANION_SUFFIXES, path_exists, sqlite_companion_path, sqlite_sources,
};

// SQLite reserves the page containing PENDING_BYTE. Windows denies another
// handle even read access to the 512 bytes used for SQLite's byte-range locks.
const PENDING_BYTE: u64 = 0x4000_0000;
const LOCK_BYTES: u64 = 512;

pub(super) fn hash_source(file: &mut File, database: bool) -> io::Result<String> {
    let length = file.metadata()?.len();
    let skip = (database && length > PENDING_BYTE).then_some(PENDING_BYTE);
    hash_reader(file, length, skip)
}

fn hash_reader(
    reader: &mut (impl Read + Seek),
    length: u64,
    skip: Option<u64>,
) -> io::Result<String> {
    let mut digest = Sha256::new();
    if let Some(offset) = skip {
        if io::copy(&mut reader.take(offset), &mut digest)? != offset {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let reserved = (length - offset).min(LOCK_BYTES);
        reader.seek(SeekFrom::Start(offset + reserved))?;
        digest.update(&[0; LOCK_BYTES as usize][..reserved as usize]);
    }
    io::copy(reader, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

/// Keep the main database locked while checking all sidecars. The saved
/// relative paths are lookup keys only, never destinations for deletion.
pub(super) fn remove_verified(
    state: &MigrationState,
    path: &Path,
    sqlite: bool,
    after_verification: impl FnOnce(),
) -> Result<bool> {
    let sources = if sqlite { sqlite_sources(path)? } else { vec![path.to_owned()] };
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
    for ((source, file), &hash) in files.iter_mut().zip(&expected) {
        if hash_source(file, sqlite && source == path)? != *hash {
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
        if hash_source(&mut File::open(source)?, sqlite && source == path)? != *hash {
            return Ok(false);
        }
    }
    // Mark and close the database last, after all companions.
    files.reverse();
    #[cfg(windows)]
    bmz_updater::installer::mark_verified_files_for_removal(&files)?;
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
    use std::io::Cursor;

    #[test]
    fn sqlite_fingerprint_skips_only_the_locked_bytes_and_covers_the_tail() {
        // A short prefix models the first GiB without hashing it in every test.
        const PREFIX: usize = 17;
        // Windows rejects a read that overlaps the lock, even when the caller
        // would have discarded those bytes before updating the digest.
        struct Locked(Cursor<Vec<u8>>);
        impl Read for Locked {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let pos = self.0.position() as usize;
                if pos < PREFIX + LOCK_BYTES as usize && pos + buf.len() > PREFIX {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                self.0.read(buf)
            }
        }
        impl Seek for Locked {
            fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
                self.0.seek(position)
            }
        }
        let mut data = vec![3; PREFIX + LOCK_BYTES as usize + 8];
        let hash = |data: &[u8], skip| {
            hash_reader(&mut Cursor::new(data), data.len() as u64, skip).unwrap()
        };
        let skip = Some(PREFIX as u64);
        let mut reader = Locked(Cursor::new(data.clone()));
        let length = data.len() as u64;
        assert_eq!(
            hash_reader(&mut reader, length, None).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        reader.rewind().unwrap();
        let database = hash_reader(&mut reader, length, skip).unwrap();
        let sidecar = hash(&data, None);
        data[PREFIX..PREFIX + LOCK_BYTES as usize].fill(0);
        assert_eq!(database, hash(&data, skip));
        assert_eq!(database, hash(&data, None));
        assert_ne!(sidecar, hash(&data, None));
        data[PREFIX + LOCK_BYTES as usize] += 1;
        assert_ne!(database, hash(&data, skip));
        data[PREFIX + LOCK_BYTES as usize] -= 1;
        data[PREFIX - 1] += 1;
        assert_ne!(database, hash(&data, skip));
    }
}
