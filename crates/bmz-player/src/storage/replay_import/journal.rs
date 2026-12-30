//! An import can outlive its window or be terminated without running Drop.
//! Only collect names recorded by a finished importer, never arbitrary files
//! discovered by walking the user's replay directory.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, ErrorKind, Seek, Write};
use std::path::Path;

use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};

use super::{
    InputDeviceKind, ProfilePaths, ReplayFile, ReplaySlotRecord, SLOT_GENERATION_LENGTH,
    ScoreDatabase, ScoreKey, imported_course_replay_file_name, replay_slot_file_name,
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
    // Keep the first observation across all batches, including an alias
    // seen before the original BRD. None means it could not be verified.
    originals: HashMap<String, Option<Original>>,
}

struct Original {
    hash: String,
    // A single-chart recording may be shared. Only reuse a device for
    // a matching play, even if several rows have the same file name.
    device: Option<(ScoreKey, i64, InputDeviceKind)>,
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
        self.remember_legacy(paths, path, None);
    }

    pub(super) fn remember_slot(&mut self, paths: &ProfilePaths, row: &ReplaySlotRecord) {
        self.remember_legacy(paths, &row.replay_path, Some(row));
    }

    fn remember_legacy(
        &mut self,
        paths: &ProfilePaths,
        path: &str,
        row: Option<&ReplaySlotRecord>,
    ) {
        if legacy_slot(path) && !self.originals.contains_key(path) {
            let original = read_original(&paths.root_dir.join(path), row).unwrap_or_else(|error| {
                tracing::warn!(%error, path, "kept unverifiable legacy replay");
                None
            });
            self.originals.insert(path.to_owned(), original);
        }
    }

    pub(super) fn slot_device(
        &self,
        paths: &ProfilePaths,
        row: &ReplaySlotRecord,
    ) -> Option<InputDeviceKind> {
        if let Some(kind) = super::fingerprint_device(&row.source_fingerprint) {
            return Some(kind);
        }
        if let Some(original) = self.originals.get(&row.replay_path) {
            // Do not reopen a reusable name. It may now contain the next
            // play of an older importer that has not committed to SQLite.
            let (key, played_at, device) = original.as_ref()?.device?;
            return (key == row.score_key() && played_at == row.played_at).then_some(device);
        }
        let file = super::recorded_replay(paths, &row.replay_path, row.chart_sha256)?;
        if !matches_slot(&file, row).ok()? {
            return None;
        }
        Some(file.events.first()?.device_kind)
    }

    pub(super) fn record(&mut self, paths: &ProfilePaths, path: &str) -> Result<()> {
        if valid_path(path) {
            writeln!(self.log(paths)?, "{path}")?;
        } else if let Some(Some(original)) = self.originals.get(path) {
            let hash = original.hash.clone();
            // Allocate the recovery name before committing. A crash during
            // the second read must not leave an unidentifiable recording.
            let mut id = [0; 16];
            getrandom::getrandom(&mut id)
                .map_err(|error| anyhow::anyhow!("replay retirement ID: {error}"))?;
            writeln!(self.log(paths)?, "{path}\t{hash}\t{}", hash_to_hex(&id))?;
        }
        Ok(())
    }

    pub(super) fn finish(&mut self, db: &ScoreDatabase, paths: &ProfilePaths) {
        if let Some(mut file) = self.file.take() {
            match collect(db, paths, file.as_file_mut()) {
                Ok(()) => file.disable_cleanup(false),
                Err(error) => tracing::debug!(%error, "replay cleanup deferred"),
            }
        }
    }
}

// Hash the identity and bytes of the same open file. An older writer
// can publish an identical replacement before committing its slot in SQLite.
// The stamp must survive a rename, so it cannot include Unix ctime.
#[cfg(unix)]
fn legacy_stamp(file: &File) -> io::Result<[u64; 4]> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    Ok([meta.dev(), meta.ino(), meta.mtime() as u64, meta.mtime_nsec() as u64])
}

#[cfg(windows)]
fn legacy_stamp(file: &File) -> io::Result<[u64; 4]> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file stays open and info points to writable output of the expected type.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let combine = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    let created = info.ftCreationTime;
    let modified = info.ftLastWriteTime;
    Ok([
        u64::from(info.dwVolumeSerialNumber),
        combine(info.nFileIndexHigh, info.nFileIndexLow),
        combine(created.dwHighDateTime, created.dwLowDateTime),
        combine(modified.dwHighDateTime, modified.dwLowDateTime),
    ])
}

#[cfg(not(any(unix, windows)))]
fn legacy_stamp(_: &File) -> io::Result<[u64; 4]> {
    Err(ErrorKind::Unsupported.into())
}

pub(super) fn legacy_hash(path: &Path) -> Result<Option<String>> {
    Ok(read_original(path, None)?.map(|original| original.hash))
}

// A legacy importer can publish a replacement *before* our first read
// and commit its DB batch after ours. Check the old row against the same
// open file that we fingerprint, before authorizing any cleanup.
fn matches_slot(replay: &ReplayFile, row: &ReplaySlotRecord) -> Result<bool> {
    if replay.chart_sha256_bytes()? != row.chart_sha256
        || replay.played_at != row.played_at
        || replay.double_option_bucket() != row.double_option
        || replay.rule_mode.is_some_and(|rule| rule != row.rule_mode)
        || (!replay.ln_policy.is_empty()
            && LnScorePolicy::from_str_opt(&replay.ln_policy) != Some(row.ln_policy))
    {
        return Ok(false);
    }
    let fingerprint = &row.source_fingerprint;
    if let Some(device) = super::fingerprint_device(fingerprint) {
        let threshold = fingerprint.rsplit(':').nth(1).and_then(|value| value.parse().ok());
        // With per-key assignments the stored device is only a fallback.
        // It cannot authenticate the devices of the actual inputs.
        return Ok(threshold.is_some()
            && replay.h_random_threshold_ms == threshold
            && !fingerprint.split(':').any(|part| part == "event-devices-v1")
            && !replay.events.is_empty()
            && replay.events.iter().all(|event| event.device_kind == device));
    }
    // Old rows may only contain a digest, optionally with a revision.
    Ok(fingerprint.split(':').count() <= 2)
}

fn read_original(path: &Path, row: Option<&ReplaySlotRecord>) -> Result<Option<Original>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_link_or_reparse_point(&meta) => {
            let mut file = File::open(path)?;
            let stamp = legacy_stamp(&file)?;
            if stamp[1] == 0 {
                return Ok(None);
            }
            let mut device = None;
            if let Some(row) = row {
                let replay = crate::storage::replay::load_replay_from(&mut file)?;
                if !matches_slot(&replay, row)? {
                    return Ok(None);
                }
                device = replay
                    .events
                    .first()
                    .map(|event| (row.score_key(), row.played_at, event.device_kind));
                file.rewind()?;
            }
            let mut hash = Sha256::new();
            for word in stamp {
                hash.update(word.to_le_bytes());
            }
            io::copy(&mut file, &mut hash)?;
            ensure!(legacy_stamp(&file)? == stamp, "legacy replay changed during verification");
            Ok(Some(Original { hash: format!("{:x}", hash.finalize()), device }))
        }
        Ok(_) => Ok(None),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn legacy_slot(path: &str) -> bool {
    let Some(name) = path.strip_prefix("replay/") else { return false };
    if name.starts_with("course-") {
        return course_name(name);
    }
    if let Some(stem) = name.strip_suffix(".toml") {
        return slot_rule(&format!("{stem}.bmzreplay")).is_some();
    }
    slot_rule(name).is_some()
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
    valid_id(id) && slot_rule(file) == Some(RuleMode::Beatoraja)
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

fn slot_rule(file: &str) -> Option<RuleMode> {
    if !file.is_ascii() {
        return None;
    }
    let (hash, rest) = file.split_once('-')?;
    let (options, slot) = rest.strip_suffix(".bmzreplay")?.rsplit_once("-slot")?;
    let (options, rule) = options
        .rsplit_once('-')
        .and_then(|(prefix, name)| RuleMode::from_str_opt(name).map(|rule| (prefix, rule)))
        .unwrap_or((options, RuleMode::Beatoraja));
    let (ln, double) = options.split_once('-').unwrap_or((options, "Off"));
    let hash = hex_to_hash::<32>(hash).ok()?;
    let ln = LnScorePolicy::from_str_opt(ln)?;
    let slot = slot.parse::<u8>().ok()?;
    let double = DoubleOptionScoreBucket::from_str_or_off(double);
    (slot < 4 && file == replay_slot_file_name(hash, ln, double, rule, slot)).then_some(rule)
}

fn valid_id(id: &str) -> bool {
    id.len() == SLOT_GENERATION_LENGTH && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

pub(crate) fn recover(db: &ScoreDatabase, paths: &ProfilePaths) -> Result<()> {
    if let Err(error) = recover_legacy_overwrites(db, paths) {
        tracing::debug!(%error, "could not finish cleanup after legacy imports");
    }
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

// The legacy process cannot write our journal. Transfer its committed
// replacements to one locked journal before acknowledging them in SQLite.
// A stop at either side of COMMIT leaves at least one recovery record.
fn recover_legacy_overwrites(db: &ScoreDatabase, paths: &ProfilePaths) -> Result<()> {
    if !db.conn().query_row("SELECT EXISTS(SELECT 1 FROM retired_slot_imports)", [], |row| {
        row.get::<_, bool>(0)
    })? {
        return Ok(());
    }
    let mut journal = Journal::default();
    let tx = db.conn().unchecked_transaction()?;
    {
        let mut stmt = tx.prepare("DELETE FROM retired_slot_imports RETURNING replay_path")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let path = row.get_ref(0)?.as_str()?;
            if path.starts_with("replay/slot-import-") {
                journal.record(paths, path)?;
            }
        }
    }
    tx.commit()?;
    journal.finish(db, paths);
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

struct LegacyRetirement {
    expected: String,
    held: String,
    moved: bool,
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
    let mut ready = HashMap::new();
    for line in lines {
        let line = line?;
        if valid_path(&line) {
            candidates.insert(line);
        } else if let Some((name, details)) = line.split_once('\t')
            && legacy_slot(name)
            && let Some((hash, id)) = details.split_once('\t')
            && hex_to_hash::<32>(hash).is_ok()
            && hex_to_hash::<16>(id).is_ok()
        {
            let held = format!("replay/.bmz-retired-{id}");
            let moved = match fs::symlink_metadata(paths.root_dir.join(&held)) {
                Ok(meta) if meta.is_file() && !is_link_or_reparse_point(&meta) => true,
                Ok(_) => continue,
                Err(error) if error.kind() == ErrorKind::NotFound => false,
                Err(error) => return Err(error.into()),
            };
            let job = LegacyRetirement { expected: hash.to_owned(), held, moved };
            if moved {
                // Resume the second check even if the original name is now referenced.
                ready.insert(name.to_owned(), job);
            } else {
                candidates.insert(name.to_owned());
                legacy.insert(name.to_owned(), job);
            }
        }
    }
    // A delayed legacy commit can change references to the fixed name.
    // Take the snapshot after checking for concurrent writers.
    // Always finish restoring files moved by an interrupted cleanup.
    let writers = if legacy.is_empty() { Ok(()) } else { check_legacy_writers(db) };
    let mut result = Ok(());
    let mut generations = HashSet::new();
    for relative in db.unreferenced_replay_paths(candidates)? {
        let path = paths.root_dir.join(&relative);
        if let Some(job) = legacy.remove(&relative) {
            if writers.is_ok() && hash_file(&path)?.as_ref() == Some(&job.expected) {
                ready.insert(relative, job);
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
    if !ready.is_empty() {
        retire_legacy(db, paths, ready)?;
    }
    writers.and(result)
}

/// A legacy process keeps its WAL connection open while publishing a batch
/// of fixed names, even between transactions. If it published before our
/// first read, even the file identity and every byte can appear unchanged.
/// Require a point with no other connection before retiring those names.
/// Later publications are covered by the identity and reference rechecks.
fn check_legacy_writers(db: &ScoreDatabase) -> Result<()> {
    if db.file_path().is_none() {
        return Ok(());
    }
    // BEGIN EXCLUSIVE alone permits other connections in WAL mode. Upgrade
    // an existing read transaction instead of waiting on the busy timeout.
    // The zero-row update acquires the lock without changing any records.
    let tx = db.conn().unchecked_transaction()?;
    tx.query_row("SELECT 1 FROM main.sqlite_schema LIMIT 1", [], |_| Ok(()))?;
    let previous: String = tx.pragma_query_one(Some("main"), "locking_mode")?;
    let mode: String =
        tx.pragma_update_and_check(Some("main"), "locking_mode", "exclusive", |row| row.get(0))?;
    let lock = tx.execute("UPDATE main.replay_slots SET slot = slot WHERE 0", []);
    // Restore the connection even on SQLITE_BUSY. The rollback drops the
    // exclusive lock before the more expensive file and DB comparisons.
    tx.pragma_update(Some("main"), "locking_mode", &previous)?;
    ensure!(mode == "exclusive", "cannot check for active legacy imports");
    lock?;
    tx.rollback()?;
    Ok(())
}

fn retire_legacy(
    db: &ScoreDatabase,
    paths: &ProfilePaths,
    ready: HashMap<String, LegacyRetirement>,
) -> Result<()> {
    // A legacy writer can commit a new reference during the first read,
    // even if it saved exactly the same bytes. Check again under the lock.
    let tx =
        rusqlite::Transaction::new_unchecked(db.conn(), rusqlite::TransactionBehavior::Immediate)?;
    let names = ready.iter().flat_map(|(name, job)| [name.clone(), job.held.clone()]).collect();
    let free: HashSet<_> = db.unreferenced_replay_paths(names)?.into_iter().collect();
    for (relative, job) in ready {
        let path = paths.root_dir.join(&relative);
        let held_path = paths.root_dir.join(&job.held);
        if !free.contains(&job.held) {
            continue;
        }
        if !job.moved {
            if !free.contains(&relative) {
                continue;
            }
            // Only this locked journal owns the random recovery name.
            match fs::symlink_metadata(&held_path) {
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Ok(_) => continue,
                Err(e) => return Err(e.into()),
            }
            match fs::rename(&path, &held_path) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            }
        }
        finish_retirement(&path, &held_path, &job.expected, free.contains(&relative))?;
    }
    tx.commit()?;
    Ok(())
}

fn finish_retirement(
    path: &Path,
    held_path: &Path,
    expected: &str,
    unreferenced: bool,
) -> Result<()> {
    // A file save may publish a new name before it takes the DB lock.
    // Verify and unlink only the file we actually moved, never the reused name.
    let mut held = tempfile::TempPath::try_from_path(held_path)?;
    held.disable_cleanup(true);
    let result = match legacy_hash(&held) {
        Ok(Some(hash)) if unreferenced && hash == expected => match fs::remove_file(&held) {
            Ok(()) => return Ok(()),
            Err(error) => Err(error.into()),
        },
        Ok(_) => Ok(()),
        Err(error) => Err(error),
    };
    if let Err(error) = held.persist_noclobber(path) {
        tracing::warn!(?path, recovery = ?error.path, "kept changed replay in recovery file");
        if error.error.kind() == ErrorKind::AlreadyExists {
            return Ok(());
        }
        return Err(error.error.into());
    }
    result
}
