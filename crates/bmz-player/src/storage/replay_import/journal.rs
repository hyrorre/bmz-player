//! An import can outlive its window or be terminated without running Drop.
//! Only collect names recorded by a finished importer, never arbitrary files
//! discovered by walking the user's replay directory.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Write};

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
pub(super) struct Journal(Option<tempfile::NamedTempFile>);

impl Journal {
    pub(super) fn record(&mut self, paths: &ProfilePaths, path: &str) -> Result<()> {
        if !valid_path(path) {
            return Ok(());
        }
        if self.0.is_none() {
            let mut file = tempfile::Builder::new()
                .prefix(PREFIX)
                .rand_bytes(SLOT_GENERATION_LENGTH)
                .suffix(SUFFIX)
                .tempfile_in(&paths.root_dir)?;
            file.as_file().try_lock()?;
            writeln!(file, "{HEADER}")?;
            self.0 = Some(file);
        }
        writeln!(self.0.as_mut().unwrap(), "{path}")?;
        Ok(())
    }

    pub(super) fn defer(mut self) {
        if let Some(file) = &mut self.0 {
            file.disable_cleanup(true);
        }
    }
}

// Reconstruct the exact single-component name. Neither an arbitrary path
// in a journal nor a legacy fixed name is ever authority for deletion.
fn valid_path(path: &str) -> bool {
    let Some((id, file)) = path.strip_prefix("replay/slot-import-").and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    if !valid_id(id) || !file.is_ascii() {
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

fn recover_one(db: &ScoreDatabase, paths: &ProfilePaths, path: &std::path::Path) -> Result<()> {
    let file = File::options().read(true).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let mut lines = BufReader::new(&file).lines();
    ensure!(lines.next().transpose()?.as_deref() == Some(HEADER), "invalid import journal");
    let mut candidates = HashSet::new();
    for line in lines {
        let line = line?;
        if valid_path(&line) {
            candidates.insert(line);
        }
    }
    for relative in db.unreferenced_replay_paths(candidates)? {
        match fs::remove_file(paths.root_dir.join(relative)) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    fs::remove_file(path)?;
    Ok(())
}
