//! An import can outlive its window or be terminated without running Drop.
//! Only collect names recorded by a finished importer, never arbitrary files
//! discovered by walking the user's replay directory.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, ErrorKind, Seek, Write};
use std::path::Path;

use anyhow::{Result, ensure};

use super::{
    ProfilePaths, SLOT_GENERATION_LENGTH, ScoreDatabase, imported_course_replay_file_name,
    replay_slot_file_name,
};
use crate::ln_policy::LnScorePolicy;
use crate::paths::is_link_or_reparse_point;
use crate::select_options::DoubleOptionScoreBucket;
use crate::storage::common::{hash_to_hex, hex_to_hash};
use bmz_gameplay::rule::RuleMode;

const PREFIX: &str = ".bmz-slot-import-";
const SUFFIX: &str = ".pending";
const HEADER: &str = "BMZ replay slot import 1";

#[derive(Default)]
pub(super) struct Journal {
    file: Option<tempfile::NamedTempFile>,
    // None means that no readable original was present when the row was read.
    originals: HashMap<String, Option<String>>,
}

impl Journal {
    fn log(&mut self, paths: &ProfilePaths) -> io::Result<&mut File> {
        if self.file.is_none() {
            let mut file = tempfile::Builder::new()
                .prefix(PREFIX)
                .rand_bytes(SLOT_GENERATION_LENGTH)
                .suffix(SUFFIX)
                .tempfile_in(&paths.root_dir)?;
            file.as_file().try_lock()?;
            writeln!(file, "{HEADER}")?;
            // A failed database write or TempPath cleanup can return early.
            // Remove the log only after confirming that cleanup succeeded.
            file.disable_cleanup(true);
            self.file = Some(file);
        }
        Ok(self.file.as_mut().unwrap().as_file_mut())
    }

    pub(super) fn reserve(&mut self, paths: &ProfilePaths, candidate: &Path) -> io::Result<File> {
        let name = candidate.file_name().and_then(|n| n.to_str()).ok_or(ErrorKind::InvalidInput)?;
        let relative = format!("replay/{name}");
        match fs::symlink_metadata(candidate) {
            Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            Err(_) => {}
        }
        self.reserve_new(paths, &relative, || File::create_new(candidate))
    }

    pub(super) fn reserve_course_stage(
        &mut self,
        paths: &ProfilePaths,
        relative: &str,
        first: bool,
    ) -> io::Result<File> {
        // Record the first stage before creating even the generation directory.
        self.reserve_new(paths, relative, || {
            let path = paths.root_dir.join(relative);
            let dir = path.parent().ok_or(ErrorKind::InvalidInput)?;
            if first {
                fs::create_dir(dir)?;
            } else {
                let meta = fs::symlink_metadata(dir)?;
                if !meta.is_dir() || is_link_or_reparse_point(&meta) {
                    return Err(ErrorKind::InvalidInput.into());
                }
            }
            File::create_new(&path).inspect_err(|_| {
                if first {
                    let _ = fs::remove_dir(dir);
                }
            })
        })
    }

    fn reserve_new(
        &mut self,
        paths: &ProfilePaths,
        relative: &str,
        create: impl FnOnce() -> io::Result<File>,
    ) -> io::Result<File> {
        if !valid_path(relative) {
            return Err(ErrorKind::InvalidInput.into());
        }
        // A hard stop can occur even before the first byte of the replay.
        // Publish the name first, retract it if someone else won creation.
        let log = self.log(paths)?;
        let start = log.stream_position()?;
        writeln!(log, "{relative}")?;
        match create() {
            Ok(file) => Ok(file),
            Err(error) => {
                log.set_len(start)?;
                log.seek(io::SeekFrom::Start(start))?;
                Err(error)
            }
        }
    }

    pub(super) fn remember_original(&mut self, paths: &ProfilePaths, path: &str) {
        if legacy_slot(path) && !self.originals.contains_key(path) {
            let hash = legacy_hash(&paths.root_dir.join(path)).unwrap_or_else(|error| {
                tracing::warn!(%error, path, "kept unverifiable legacy replay");
                None
            });
            self.originals.insert(path.to_owned(), hash);
        }
    }

    pub(super) fn record(&mut self, paths: &ProfilePaths, path: &str) -> Result<()> {
        if valid_path(path) {
            writeln!(self.log(paths)?, "{path}")?;
        } else if let Some(Some(hash)) = self.originals.get(path).cloned() {
            writeln!(self.log(paths)?, "{path}\t{hash}")?;
        }
        Ok(())
    }

    pub(super) fn finish(&mut self, db: &ScoreDatabase, paths: &ProfilePaths) {
        self.originals.clear();
        if let Some(mut file) = self.file.take() {
            match collect(db, paths, file.as_file_mut()) {
                Ok(()) => file.disable_cleanup(false),
                Err(error) => tracing::debug!(%error, "replay cleanup deferred"),
            }
        }
    }
}

fn legacy_hash(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_link_or_reparse_point(&meta) => {
            Ok(Some(bmz_updater::manifest::hash_file(path)?))
        }
        Ok(_) => Ok(None),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn legacy_slot(path: &str) -> bool {
    let Some(name) = path.strip_prefix("replay/") else { return false };
    if name.starts_with("course-") {
        return course_name(name);
    }
    if let Some(stem) = name.strip_suffix(".toml") {
        return slot_name(&format!("{stem}.bmzreplay"));
    }
    slot_name(name)
}

// Reconstruct the exact names, never join arbitrary log entries.
fn valid_path(path: &str) -> bool {
    if let Some((id, file)) =
        path.strip_prefix("replay/course-import-").and_then(|s| s.split_once('/'))
    {
        // Older releases used tempfile's six-character default.
        return (valid_id(id) || (id.len() == 6 && id.bytes().all(|c| c.is_ascii_alphanumeric())))
            && course_name(file);
    }
    let Some((id, file)) = path.strip_prefix("replay/slot-import-").and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    valid_id(id) && slot_name(file)
}

fn course_name(file: &str) -> bool {
    let Some(stem) = file.strip_suffix(".bmzreplay").or_else(|| file.strip_suffix(".toml")) else {
        return false;
    };
    let Some((hash, rest)) = stem.strip_prefix("course-").and_then(|s| s.split_once('-')) else {
        return false;
    };
    let Some((ln, rest)) = rest.split_once("-slot") else { return false };
    let Some((slot, position)) = rest.split_once("-stage") else { return false };
    let (Ok(hash), Some(ln), Ok(slot), Ok(position)) = (
        hex_to_hash::<32>(hash),
        LnScorePolicy::from_str_opt(ln),
        slot.parse::<u8>(),
        position.parse::<usize>(),
    ) else {
        return false;
    };
    slot < 4
        && imported_course_replay_file_name(
            &hash_to_hex(&hash),
            ln,
            RuleMode::Beatoraja,
            slot,
            position,
        )
        .strip_suffix(".bmzreplay")
            == Some(stem)
}

fn slot_name(file: &str) -> bool {
    if !file.is_ascii() {
        return false;
    }
    let Some((hash, rest)) = file.split_once('-') else { return false };
    let Some((options, slot)) =
        rest.strip_suffix(".bmzreplay").and_then(|s| s.rsplit_once("-slot"))
    else {
        return false;
    };
    let (ln, double) = options.split_once('-').unwrap_or((options, "Off"));
    let (Ok(hash), Some(ln), Ok(slot)) =
        (hex_to_hash::<32>(hash), LnScorePolicy::from_str_opt(ln), slot.parse::<u8>())
    else {
        return false;
    };
    let double = DoubleOptionScoreBucket::from_str_or_off(double);
    slot < 4 && file == replay_slot_file_name(hash, ln, double, RuleMode::Beatoraja, slot)
}

fn valid_id(id: &str) -> bool {
    id.len() == SLOT_GENERATION_LENGTH && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

pub(super) fn recover(db: &ScoreDatabase, paths: &ProfilePaths) -> Result<()> {
    for item in fs::read_dir(&paths.root_dir)? {
        let item = item?;
        let name = item.file_name();
        if name
            .to_str()
            .and_then(|s| s.strip_prefix(PREFIX))
            .and_then(|s| s.strip_suffix(SUFFIX))
            .is_some_and(valid_id)
            && item.file_type()?.is_file()
            && let Err(error) = recover_one(db, paths, &item.path())
        {
            tracing::debug!(%error, "could not finish interrupted replay cleanup");
        }
    }
    Ok(())
}

fn recover_one(db: &ScoreDatabase, paths: &ProfilePaths, path: &Path) -> Result<()> {
    let mut file = File::options().read(true).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    collect(db, paths, &mut file)?;
    fs::remove_file(path)?;
    Ok(())
}

fn collect(db: &ScoreDatabase, paths: &ProfilePaths, file: &mut File) -> Result<()> {
    collect_with(db, paths, file, legacy_hash)
}

pub(super) fn collect_with(
    db: &ScoreDatabase,
    paths: &ProfilePaths,
    file: &mut File,
    mut hash_file: impl FnMut(&Path) -> Result<Option<String>>,
) -> Result<()> {
    file.rewind()?;
    let mut lines = BufReader::new(file).lines();
    ensure!(lines.next().transpose()?.as_deref() == Some(HEADER), "invalid import journal");
    let mut candidates = HashSet::new();
    let mut legacy = HashMap::new();
    for line in lines {
        let line = line?;
        if valid_path(&line) {
            candidates.insert(line);
        } else if let Some((name, hash)) = line.split_once('\t')
            && legacy_slot(name)
            && hex_to_hash::<32>(hash).is_ok()
        {
            legacy.insert(name.to_owned(), hash.to_owned());
            candidates.insert(name.to_owned());
        }
    }
    let mut result = Ok(());
    let mut verified = HashSet::new();
    let mut generations = HashSet::new();
    for relative in db.unreferenced_replay_paths(candidates)? {
        let path = paths.root_dir.join(&relative);
        if let Some(hash) = legacy.get(&relative) {
            if hash_file(&path)?.as_ref() == Some(hash) {
                verified.insert(relative);
            }
            continue;
        }
        if relative.starts_with("replay/course-import-") {
            let dir = path.parent().unwrap();
            match fs::symlink_metadata(dir) {
                Ok(meta) if meta.is_dir() && !is_link_or_reparse_point(&meta) => {
                    generations.insert(dir.to_owned());
                }
                Ok(_) => continue,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            }
        }
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => result = Err(error.into()),
        }
    }
    for dir in generations {
        if let Err(error) = fs::remove_dir(dir)
            && !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty)
        {
            result = Err(error.into());
        }
    }
    if !verified.is_empty() {
        // A legacy writer can commit a new reference during the first read,
        // even if it saved exactly the same bytes. Check again under the lock.
        let tx = rusqlite::Transaction::new_unchecked(
            db.conn(),
            rusqlite::TransactionBehavior::Immediate,
        )?;
        for relative in db.unreferenced_replay_paths(verified)? {
            retire_legacy(&paths.root_dir.join(&relative), &legacy[&relative])?;
        }
        tx.commit()?;
    }
    result
}

fn retire_legacy(path: &Path, expected: &str) -> Result<()> {
    // A file save may publish a new name before it takes the DB lock.
    // Verify and unlink only the file we actually moved, never the reused name.
    let mut held = tempfile::Builder::new()
        .prefix(".bmz-retired-")
        .tempfile_in(path.parent().unwrap())?
        .into_temp_path();
    match fs::rename(path, &held) {
        Ok(()) => held.disable_cleanup(true),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let result = match legacy_hash(&held) {
        Ok(Some(hash)) if hash == expected => match fs::remove_file(&held) {
            Ok(()) => return Ok(()),
            Err(error) => Err(error.into()),
        },
        Ok(_) => Ok(()),
        Err(error) => Err(error),
    };
    if let Err(error) = held.persist_noclobber(path) {
        tracing::warn!(?path, recovery = ?error.path, "kept changed replay in recovery file");
        return Err(error.error.into());
    }
    result
}
