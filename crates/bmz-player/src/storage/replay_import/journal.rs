//! An import can outlive its window or be terminated without running Drop.
//! Only collect names recorded by a finished importer, never arbitrary files
//! discovered by walking the user's replay directory.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, ErrorKind, Seek, Write};
use std::path::Path;

use anyhow::{Result, ensure};

use super::{ProfilePaths, SLOT_GENERATION_LENGTH, ScoreDatabase, replay_slot_file_name};
use crate::ln_policy::LnScorePolicy;
use crate::select_options::DoubleOptionScoreBucket;
use crate::storage::common::hex_to_hash;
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
        if !valid_path(&relative) {
            return Err(ErrorKind::InvalidInput.into());
        }
        match fs::symlink_metadata(candidate) {
            Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            Err(_) => {}
        }
        // A hard stop can occur even before the first byte of the replay.
        // Publish the name first, retract it if someone else won creation.
        let log = self.log(paths)?;
        let start = log.stream_position()?;
        writeln!(log, "{relative}")?;
        match File::create_new(candidate) {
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
        Ok(meta) if meta.is_file() => Ok(Some(bmz_updater::manifest::hash_file(path)?)),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn legacy_slot(path: &str) -> bool {
    let Some(name) = path.strip_prefix("replay/") else { return false };
    if let Some(stem) = name.strip_suffix(".toml") {
        return slot_name(&format!("{stem}.bmzreplay"));
    }
    slot_name(name)
}

// Reconstruct the exact single-component name, never join arbitrary log entries.
fn valid_path(path: &str) -> bool {
    let Some((id, file)) = path.strip_prefix("replay/slot-import-").and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    valid_id(id) && slot_name(file)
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
    for relative in db.unreferenced_replay_paths(candidates)? {
        let path = paths.root_dir.join(&relative);
        if let Some(hash) = legacy.get(&relative)
            && legacy_hash(&path)?.as_ref() != Some(hash)
        {
            continue;
        }
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => result = Err(error.into()),
        }
    }
    result
}
