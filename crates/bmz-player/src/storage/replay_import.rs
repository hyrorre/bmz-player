use std::collections::hash_map::Entry;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use bmz_core::course::CourseDefinition;
use bmz_core::input::InputDeviceKind;
#[cfg(test)]
use bmz_core::lane::KeyMode;
use bmz_gameplay::rule::RuleMode;
use serde::Serialize;

use crate::config::profile_config::{ReplaySlotRule, SevenToNineType};
use crate::ln_policy::{LnPolicySetting, score_ln_policy};
use crate::paths::ProfilePaths;
use crate::select_options::DoubleOptionScoreBucket;

use super::beatoraja_replay::{
    BeatorajaReplay, BeatorajaReplayConversion, BeatorajaReplayDocument,
    load_beatoraja_replay_document_with_fingerprint, seven_to_nine_type,
};
use super::library_db::{ChartListItem, LibraryDatabase};
use super::replay::{ReplayFile, imported_course_replay_file_name, replay_slot_file_name};
use super::score_db::{
    CourseReplayRecord, CourseReplaySlotRecord, CourseScoreChartRecord, CourseScoreInsert,
    ReplaySlotImport, ReplaySlotRecord, ScoreDatabase, ScoreKey, ScoreSourceKind,
};

mod history;
mod journal;
pub(crate) use history::history_directory;
pub(crate) use journal::recover as recover_replay_imports;

const DEFAULT_BEATORAJA_H_RANDOM_THRESHOLD_MS: u32 =
    crate::screens::play_session::DEFAULT_H_RANDOM_THRESHOLD_MS;
const REPLAY_IMPORT_DB_BATCH_SIZE: usize = 256;
// Include the conversion revision so reimporting the same BRD upgrades old output files.
// v3 restores scoringSettings even when the source bytes and input options are unchanged.
const REPLAY_IMPORT_CONVERSION: &str = "beatoraja-replay-v3";
// Only files with key-mode metadata need a fresh conversion. Keep large
// libraries of ordinary pre-0.9.0 replays on their original fingerprint.
const KEY_MODE_IMPORT_CONVERSION: &str = "beatoraja-replay-v4";
// 0.9.0 records the scoring rule, algorithm and custom judge settings.
// Keep the key-mode marker for the narrowly scoped slot repair below.
const SCORING_IMPORT_CONVERSION: &str = "beatoraja-replay-v5";
// v5 accepted unconverted charts without applying their active modifiers.
const MODIFIERS_IMPORT_CONVERSION: &str = "beatoraja-replay-v6";
// Only upgrade recordings affected by per-note shuffles or ED-rian branch choices.
const SHUFFLE_BRANCH_IMPORT_CONVERSION: &str = "beatoraja-replay-v7";

#[derive(Clone, Copy)]
struct ReplayImportDefaults {
    h_random_threshold_ms: u32,
    seven_to_nine_type: SevenToNineType,
}

#[derive(Debug, Clone)]
pub struct ImportBeatorajaReplaysRequest {
    pub source: PathBuf,
    pub overwrite_protected_slots: bool,
    /// Fallback for unassigned or ambiguous keys in new recordings.
    pub device_kind: InputDeviceKind,
    /// Apply device_kind to every event, including previously imported files.
    pub replace_device_kind: bool,
}

impl ImportBeatorajaReplaysRequest {
    pub fn new(source: impl Into<PathBuf>) -> Self {
        Self {
            source: source.into(),
            overwrite_protected_slots: false,
            device_kind: InputDeviceKind::Keyboard,
            replace_device_kind: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayImportIssueKind {
    MissingChart,
    ProtectedSlot,
    EmptyInput,
    CourseReplay,
    MissingCourse,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplayImportIssue {
    pub path: PathBuf,
    pub kind: ReplayImportIssueKind,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReplayImportReport {
    pub scanned: usize,
    pub imported: usize,
    pub history_imported: usize,
    pub replaced: usize,
    /// Converted inputs displaced by a later input before any slot was written.
    pub superseded: usize,
    pub unchanged: usize,
    pub missing_chart: usize,
    pub protected_slot: usize,
    pub empty_input: usize,
    pub course_imported: usize,
    pub course_replay: usize,
    pub missing_course: usize,
    pub unsupported: usize,
    pub cancelled: bool,
    pub elapsed_ms: u128,
    pub issues: Vec<ReplayImportIssue>,
    pub threshold_warning: Option<String>,
    #[serde(skip_serializing)]
    pub details_path: Option<PathBuf>,
}

impl ReplayImportReport {
    pub fn summary(&self) -> String {
        format!(
            "scanned={}, imported={}, history_imported={}, replaced={}, superseded={}, unchanged={}, missing_chart={}, protected_slot={}, empty_input={}, course_imported={}, course_replay={}, missing_course={}, unsupported={}, cancelled={}, elapsed_ms={}",
            self.scanned,
            self.imported,
            self.history_imported,
            self.replaced,
            self.superseded,
            self.unchanged,
            self.missing_chart,
            self.protected_slot,
            self.empty_input,
            self.course_imported,
            self.course_replay,
            self.missing_course,
            self.unsupported,
            self.cancelled,
            self.elapsed_ms
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplayImportProgress {
    pub done: usize,
    pub total: usize,
}

const SLOT_GENERATION_LENGTH: usize = 12;

struct PendingSlot {
    import: ReplaySlotImport,
    staged: tempfile::TempPath,
}

type PendingSlots = std::collections::HashMap<(ScoreKey, u8), PendingSlot>;

#[derive(Default)]
struct ImportFiles {
    history: history::HistoryFiles,
    journal: journal::Journal,
    // Duplicates, including an unchanged input that cancels a pending write,
    // share the first observation until the entire batch is committed.
    initial: std::collections::HashMap<(ScoreKey, u8), Option<ReplaySlotRecord>>,
    // A duplicate can cancel the last staged write. Its "unchanged" result
    // is still conditional on the slot matching the first observation.
    unchanged: std::collections::HashMap<(ScoreKey, u8), PathBuf>,
    // Only a BRD seen at the original path proves an old bucket is obsolete.
    // A later alias may reuse that evidence while the old row still matches.
    verified_legacy: std::collections::HashMap<(ScoreKey, u8), ReplaySlotRecord>,
    // A later batch may re-import a recording displaced by an earlier batch.
    // Retain device preferences, never stale ownership or deletion candidates.
    devices: std::collections::HashMap<(ScoreKey, u8, String), SlotDevice>,
    course_devices: std::collections::HashMap<CourseDeviceKey, InputDeviceKind>,
}

impl ImportFiles {
    fn initial_slot(
        &mut self,
        db: &ScoreDatabase,
        paths: &ProfilePaths,
        key: ScoreKey,
        slot: u8,
    ) -> Result<Option<ReplaySlotRecord>> {
        let row = match self.initial.entry((key, slot)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let row = db.replay_slot(key, slot)?;
                // Another bucket's slot may match only a later BRD. Capture
                // the reusable file as soon as we cache its database row.
                if let Some(old) = row.as_ref().filter(|row| imported_slot_cleanup_candidate(row)) {
                    self.journal.remember_slot(paths, old);
                }
                entry.insert(row)
            }
        };
        Ok(row.clone())
    }
}

// A copy seen before the original BRD may be committed on cancellation.
// Keep its default distinguishable from an explicit Keyboard choice across jobs.
const INFERRED_DEVICE: &str = "inferred-device-v1";

fn has_inferred_device(row: &ReplaySlotRecord) -> bool {
    row.source_fingerprint.split(':').any(|part| part == INFERRED_DEVICE)
}

type CourseDeviceKey = (String, crate::ln_policy::LnScorePolicy, u8, String);

struct SlotDevice {
    kind: InputDeviceKind,
    source: DeviceSource,
}

#[derive(PartialEq)]
enum DeviceSource {
    Current,
    Legacy,
    Fallback,
}

enum ImportOneOutcome {
    Imported(Box<PendingSlot>),
    UnchangedSlot(ScoreKey, u8),
    ImportedHistory { replaced: bool },
    ImportedCourse { replaced: bool },
    Unchanged,
    MissingChart(String),
    ProtectedSlot(String),
    EmptyInput(String),
    CourseReplay(String),
    MissingCourse(String),
}

#[derive(Debug, Clone)]
struct CourseReplayTarget {
    source: String,
    definition: CourseDefinition,
    course_hash: String,
    constraints_json: String,
    chart_sha256s_json: String,
    chart_sha256s: Vec<[u8; 32]>,
    kind: String,
}

pub fn import_beatoraja_replays(
    library_db: &LibraryDatabase,
    score_db: &mut ScoreDatabase,
    profile_paths: &ProfilePaths,
    request: &ImportBeatorajaReplaysRequest,
) -> Result<ReplayImportReport> {
    import_beatoraja_replays_with_progress(
        library_db,
        score_db,
        profile_paths,
        request,
        |_| {},
        || false,
    )
}

pub fn import_beatoraja_replays_with_progress(
    library_db: &LibraryDatabase,
    score_db: &mut ScoreDatabase,
    profile_paths: &ProfilePaths,
    request: &ImportBeatorajaReplaysRequest,
    mut on_progress: impl FnMut(ReplayImportProgress),
    is_cancelled: impl Fn() -> bool,
) -> Result<ReplayImportReport> {
    let started = Instant::now();
    let (replay_paths, player_root) =
        history::discover_replay_paths(&request.source, &is_cancelled)?;
    if is_cancelled() {
        return Ok(ReplayImportReport {
            cancelled: true,
            elapsed_ms: started.elapsed().as_millis(),
            ..Default::default()
        });
    }
    let (defaults, threshold_warning) = load_import_defaults(player_root.as_deref());
    let course_targets = replay_course_targets(library_db)?;
    profile_paths.ensure_dirs()?;
    journal::recover(score_db, profile_paths)?;

    let total = replay_paths.len();
    on_progress(ReplayImportProgress { done: 0, total });
    let mut report = ReplayImportReport { threshold_warning, ..Default::default() };
    let mut pending = PendingSlots::with_capacity(REPLAY_IMPORT_DB_BATCH_SIZE);
    let mut files = ImportFiles::default();
    for path in replay_paths {
        if is_cancelled() {
            report.cancelled = true;
            break;
        }
        report.scanned += 1;
        match import_one(
            library_db,
            score_db,
            profile_paths,
            request,
            &path,
            defaults,
            &course_targets,
            &mut files,
        ) {
            Ok(ImportOneOutcome::Imported(slot)) => {
                // Last input wins for duplicate slots in a batch. Dropping the earlier
                // TempPath discards only the uncommitted generation.
                let record = &slot.import.record;
                if files.unchanged.remove(&(record.score_key(), record.slot)).is_some() {
                    report.unchanged += 1;
                }
                if pending.insert((record.score_key(), record.slot), *slot).is_some() {
                    report.superseded += 1;
                }
            }
            Ok(ImportOneOutcome::UnchangedSlot(key, slot)) => {
                // The last input matches the committed generation, even if
                // a different input for this slot is still waiting to commit.
                if pending.remove(&(key, slot)).is_some() {
                    report.superseded += 1;
                }
                if files.unchanged.insert((key, slot), path).is_some() {
                    report.unchanged += 1;
                }
            }
            Ok(ImportOneOutcome::ImportedCourse { replaced }) => {
                report.imported += 1;
                report.course_imported += 1;
                report.replaced += usize::from(replaced);
            }
            Ok(ImportOneOutcome::ImportedHistory { replaced }) => {
                report.imported += 1;
                report.history_imported += 1;
                report.replaced += usize::from(replaced);
            }
            Ok(ImportOneOutcome::Unchanged) => report.unchanged += 1,
            Ok(ImportOneOutcome::MissingChart(message)) => {
                report.missing_chart += 1;
                report.issues.push(ReplayImportIssue {
                    path,
                    kind: ReplayImportIssueKind::MissingChart,
                    message,
                });
            }
            Ok(ImportOneOutcome::ProtectedSlot(message)) => {
                report.protected_slot += 1;
                report.issues.push(ReplayImportIssue {
                    path,
                    kind: ReplayImportIssueKind::ProtectedSlot,
                    message,
                });
            }
            Ok(ImportOneOutcome::EmptyInput(message)) => {
                report.empty_input += 1;
                report.issues.push(ReplayImportIssue {
                    path,
                    kind: ReplayImportIssueKind::EmptyInput,
                    message,
                });
            }
            Ok(ImportOneOutcome::CourseReplay(message)) => {
                report.course_replay += 1;
                report.issues.push(ReplayImportIssue {
                    path,
                    kind: ReplayImportIssueKind::CourseReplay,
                    message,
                });
            }
            Ok(ImportOneOutcome::MissingCourse(message)) => {
                report.missing_course += 1;
                report.issues.push(ReplayImportIssue {
                    path,
                    kind: ReplayImportIssueKind::MissingCourse,
                    message,
                });
            }
            Err(error) => {
                report.unsupported += 1;
                report.issues.push(ReplayImportIssue {
                    path,
                    kind: ReplayImportIssueKind::Unsupported,
                    message: format!("{error:#}"),
                });
            }
        }
        if pending.len() >= REPLAY_IMPORT_DB_BATCH_SIZE {
            flush_slots(score_db, profile_paths, &mut pending, request, &mut files, &mut report)?;
        }
        on_progress(ReplayImportProgress { done: report.scanned, total });
    }
    if !pending.is_empty() || !files.unchanged.is_empty() {
        flush_slots(score_db, profile_paths, &mut pending, request, &mut files, &mut report)?;
    }
    // A final unchanged input may have discarded the only pending slot.
    files.journal.finish(score_db, profile_paths);
    report.elapsed_ms = started.elapsed().as_millis();
    Ok(report)
}

#[derive(Serialize)]
struct ReplayImportDetails<'a> {
    generated_at_unix_ms: u128,
    source: &'a Path,
    report: &'a ReplayImportReport,
}

pub fn write_replay_import_details(
    logs_dir: &Path,
    source: &Path,
    report: &ReplayImportReport,
) -> Result<PathBuf> {
    fs::create_dir_all(logs_dir)?;
    let generated_at_unix_ms =
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let path = logs_dir.join(format!(
        "beatoraja-replay-import-{generated_at_unix_ms}-{}.json",
        std::process::id()
    ));
    let details = ReplayImportDetails { generated_at_unix_ms, source, report };
    fs::write(&path, serde_json::to_vec_pretty(&details)?)?;
    Ok(path)
}

/// Moving a recording between score buckets requires an exact slot match.
fn imported_slot_path(row: &ReplaySlotRecord) -> bool {
    imported_path_for_slot(row, row.slot)
}

// A shared file may outlive its originating slot. Still require the same
// chart and score options, and check every DB reference before removal.
fn slot_cleanup_candidate(row: &ReplaySlotRecord) -> bool {
    (0..4).any(|slot| imported_path_for_slot(row, slot))
}

fn imported_slot_cleanup_candidate(row: &ReplaySlotRecord) -> bool {
    row.source_kind == ScoreSourceKind::Beatoraja && slot_cleanup_candidate(row)
}

fn imported_path_for_slot(row: &ReplaySlotRecord, slot: u8) -> bool {
    let Some(name) = row.replay_path.strip_prefix("replay/") else { return false };
    let expected = replay_slot_file_name(
        row.chart_sha256,
        row.ln_policy,
        row.double_option,
        row.rule_mode,
        slot,
    );
    if name == expected || name == expected.replace(".bmzreplay", ".toml") {
        return true;
    }
    name.strip_prefix("slot-import-").and_then(|rest| rest.split_once('-')).is_some_and(
        |(generation, file)| {
            generation.len() == SLOT_GENERATION_LENGTH
                && generation.bytes().all(|byte| byte.is_ascii_alphanumeric())
                && file == expected
        },
    )
}

fn other_buckets(key: ScoreKey) -> impl Iterator<Item = ScoreKey> {
    [
        DoubleOptionScoreBucket::Off,
        DoubleOptionScoreBucket::Battle,
        DoubleOptionScoreBucket::BattleAutoScratch,
    ]
    .into_iter()
    .filter(move |&bucket| bucket != key.double_option)
    .map(move |double_option| ScoreKey { double_option, ..key })
}

fn legacy_key_mode_import(row: &ReplaySlotRecord) -> bool {
    (!row.source_fingerprint.contains(':')
        || matches!(
            row.source_fingerprint.split(':').next(),
            Some("beatoraja-replay-v1" | "beatoraja-replay-v2" | REPLAY_IMPORT_CONVERSION)
        ))
        && imported_slot_path(row)
}

// A direct file selection and a directory scan can spell the same path
// differently. Keep the stored spelling and distinct symlink names.
fn same_replay_source(stored: &str, current: &str) -> bool {
    fn absolute(source: &str) -> Option<PathBuf> {
        let path = Path::new(source);
        let path = crate::paths::without_parent_components(path)
            .or_else(|| std::path::absolute(path).ok())?;
        #[cfg(windows)]
        let path = PathBuf::from(crate::paths::normalize_library_path(&path.to_string_lossy()));
        Some(path)
    }
    Path::new(stored) == Path::new(current)
        || absolute(stored).zip(absolute(current)).is_some_and(|(a, b)| a == b)
}

#[derive(Default)]
struct LegacyMatches {
    obsolete: Vec<ReplaySlotRecord>,
    aliases: Vec<ReplaySlotRecord>,
}

fn legacy_matches(
    db: &ScoreDatabase,
    paths: &ProfilePaths,
    files: &mut ImportFiles,
    key: ScoreKey,
    slot: u8,
    source_path: &str,
    digest: &str,
) -> Result<LegacyMatches> {
    // Older importers ignored keyModeConvert and could save a DOUBLE MIRROR
    // recording under Off, or honor a stale legacy doubleoption. Move only
    // exact matches of that import, never a different recording or BMZ slot.
    let mut matches = LegacyMatches::default();
    for key in other_buckets(key) {
        if let Some(old) = files.initial_slot(db, paths, key, slot)?
            && old.source_kind == ScoreSourceKind::Beatoraja
            && old.source_fingerprint.rsplit(':').next() == Some(digest)
            && legacy_key_mode_import(&old)
        {
            if same_replay_source(&old.source_path, source_path)
                || files.verified_legacy.get(&(key, slot)) == Some(&old)
            {
                files.verified_legacy.insert((key, slot), old.clone());
                matches.obsolete.push(old);
            } else {
                // Identical BRD bytes can inherit the device immediately.
                // Only the original path authorizes removing the old slot.
                matches.aliases.push(old);
            }
        }
    }
    Ok(matches)
}

fn flush_slots(
    db: &mut ScoreDatabase,
    paths: &ProfilePaths,
    pending: &mut PendingSlots,
    request: &ImportBeatorajaReplaysRequest,
    files: &mut ImportFiles,
    report: &mut ReplayImportReport,
) -> Result<()> {
    // Record only rows actually retired by this transaction. A rejected
    // import cannot authorize deleting a different writer's files.
    let changes = db.import_replay_slots(
        pending.values().map(|item| &item.import),
        files.unchanged.keys().filter_map(|key| files.initial[key].as_ref()),
        request.overwrite_protected_slots,
        |retired| {
            for old in retired {
                if imported_slot_cleanup_candidate(old) {
                    files.journal.record(paths, &old.replay_path)?;
                }
            }
            Ok(())
        },
    )?;
    files.initial.clear();
    for (key, slot) in changes.conflicts {
        let path = if let Some(rejected) = pending.remove(&(key, slot)) {
            rejected.import.record.source_path.into()
        } else if let Some(source) = files.unchanged.remove(&(key, slot)) {
            source
        } else {
            continue;
        };
        report.protected_slot += 1;
        report.issues.push(ReplayImportIssue {
            path,
            kind: ReplayImportIssueKind::ProtectedSlot,
            message: format!("slot {} changed during conversion and was not overwritten", slot + 1),
        });
    }
    report.unchanged += files.unchanged.len();
    files.unchanged.clear();
    report.imported += pending.len();
    report.replaced += changes.replaced;
    for (_, mut slot) in pending.drain() {
        slot.staged.disable_cleanup(true);
    }
    if !request.replace_device_kind {
        for old in &changes.superseded {
            if old.source_kind != ScoreSourceKind::Beatoraja {
                continue;
            }
            let digest = old.source_fingerprint.rsplit(':').next().unwrap_or_default();
            let Some(device) = files.journal.slot_device(paths, old) else {
                continue;
            };
            let key = (old.score_key(), old.slot, digest.to_owned());
            // Even the default can be a newer explicit choice in the
            // correct bucket, superseding a device from a legacy bucket.
            let source = if has_inferred_device(old) {
                DeviceSource::Fallback
            } else if legacy_key_mode_import(old) {
                DeviceSource::Legacy
            } else {
                DeviceSource::Current
            };
            files.devices.insert(key, SlotDevice { kind: device, source });
        }
    }
    files.journal.finish(db, paths);
    Ok(())
}

/// A local play can displace an imported recording too. Identify it while
/// the slot write lock is held, then check references after the local save.
#[derive(Default)]
pub(super) struct LocalSlotCleanup(journal::Journal);

impl LocalSlotCleanup {
    pub(super) fn preview_deletion(&mut self, paths: &ProfilePaths, old: &ReplaySlotRecord) {
        // Older versions also used fixed names for manual local saves.
        if slot_cleanup_candidate(old) {
            self.0.remember_slot(paths, old);
        }
    }

    /// The GUI can remove ordinary files directly. A fixed name may have
    /// been reused since preview, even without a change to the database.
    pub(super) fn record_deletion(
        &mut self,
        paths: &ProfilePaths,
        unreferenced: &mut Vec<String>,
    ) -> Result<()> {
        // After commit the slot row no longer identifies this file. Recovery
        // checks live references as well, so a rollback keeps the recording.
        for path in unreferenced.iter().filter(|path| journal::legacy_slot(path)) {
            self.0.record(paths, path)?;
        }
        unreferenced.retain(|path| !journal::legacy_slot(path));
        Ok(())
    }

    pub(super) fn record(&mut self, paths: &ProfilePaths, old: &ReplaySlotRecord) {
        if imported_slot_cleanup_candidate(old) {
            self.0.remember_slot(paths, old);
            if let Err(error) = self.0.record(paths, &old.replay_path) {
                tracing::warn!(%error, "kept displaced replay after cleanup log failure");
            }
        }
    }

    pub(super) fn record_course(
        &mut self,
        paths: &ProfilePaths,
        record: &CourseReplaySlotRecord,
        stages: &[CourseReplayRecord],
    ) {
        if let Err(error) = record_course_stages(
            &mut self.0,
            paths,
            &record.course_hash,
            record.ln_policy,
            record.rule_mode,
            stages,
        ) {
            tracing::warn!(%error, "kept displaced course stages after cleanup log failure");
        }
    }

    pub(super) fn finish(mut self, db: &ScoreDatabase, paths: &ProfilePaths) {
        self.0.finish(db, paths);
    }
}

fn record_course_stages(
    cleanup: &mut journal::Journal,
    paths: &ProfilePaths,
    course_hash: &str,
    ln_policy: crate::ln_policy::LnScorePolicy,
    rule_mode: RuleMode,
    stages: &[CourseReplayRecord],
) -> Result<()> {
    for old in stages {
        let Ok(position) = usize::try_from(old.position) else { continue };
        let file = old.replay_path.rsplit('/').next().unwrap_or_default();
        // The last slot referencing a shared attempt may not be its initial slot.
        if (0..4).any(|slot| {
            let name =
                imported_course_replay_file_name(course_hash, ln_policy, rule_mode, slot, position);
            file == name || file == name.replace(".bmzreplay", ".toml")
        }) {
            cleanup.remember_original(paths, &old.replay_path);
            cleanup.record(paths, &old.replay_path)?;
        }
    }
    Ok(())
}

fn protected_slot_message(row: &ReplaySlotRecord) -> String {
    format!(
        "slot {} is owned by {} and was not overwritten",
        row.slot + 1,
        row.source_kind.as_str()
    )
}

fn fingerprint_device(fingerprint: &str) -> Option<InputDeviceKind> {
    // revision[:options]:device:threshold:sha256
    match fingerprint.rsplit(':').nth(2)? {
        "keyboard" => Some(InputDeviceKind::Keyboard),
        "controller" => Some(InputDeviceKind::Controller),
        "midi" => Some(InputDeviceKind::Midi),
        _ => None,
    }
}

fn recorded_replay(paths: &ProfilePaths, path: &str, hash: [u8; 32]) -> Option<ReplayFile> {
    let root = paths.replay_dir.canonicalize().ok()?;
    let path = paths.root_dir.join(path).canonicalize().ok()?;
    if !path.starts_with(&root) {
        return None;
    }
    super::replay::load_replay_for_chart(&path, hash).ok()
}

fn recorded_course_device<'a>(
    paths: &ProfilePaths,
    fingerprint: &str,
    mut files: impl Iterator<Item = (&'a str, [u8; 32])>,
) -> Option<InputDeviceKind> {
    if let Some(kind) = fingerprint_device(fingerprint) {
        return Some(kind);
    }
    // Older versions stored only the BRD digest, optionally with a revision.
    // All stages used the same device. A partial course may have lost its
    // first file, so look for the first readable stage with an input event.
    files.find_map(|(path, hash)| {
        let file = recorded_replay(paths, path, hash)?;
        Some(file.events.first()?.device_kind)
    })
}

// ED-rian can emit an empty array even for a non-conditional chart. When the
// scan could have seen a different branch we must still check the recorded one.
fn check_recorded_branches(branches: Option<&[usize]>, chart: &ChartListItem) -> bool {
    branches.is_some_and(|values| {
        !values.is_empty()
            || chart.kaleid.version != bmz_chart::kaleid::INTERPRETATION_VERSION
            || chart.kaleid.source.conditional
            || chart.has_bms_random
    })
}

fn conversion_revision(
    stages: &[BeatorajaReplay],
    charts: &[ChartListItem],
    request: &ImportBeatorajaReplaysRequest,
    defaults: ReplayImportDefaults,
) -> String {
    let mut revision = Vec::new();
    if stages.iter().zip(charts).any(|(stage, chart)| {
        chart.source_key_mode().is_some_and(|source| stage.needs_shuffle_upgrade(source))
            || check_recorded_branches(stage.conditional_branches(), chart)
    }) {
        revision.push(SHUFFLE_BRANCH_IMPORT_CONVERSION.to_owned());
    } else if stages.iter().any(BeatorajaReplay::has_chart_modifiers) {
        revision.push(MODIFIERS_IMPORT_CONVERSION.to_owned());
    } else if stages.iter().any(BeatorajaReplay::has_090_metadata) {
        revision.push(SCORING_IMPORT_CONVERSION.to_owned());
    }
    if stages.iter().any(BeatorajaReplay::has_key_mode_settings) {
        revision.push(KEY_MODE_IMPORT_CONVERSION.to_owned());
        if stages.iter().any(BeatorajaReplay::uses_default_seven_to_nine_type) {
            revision.push(defaults.seven_to_nine_type.value().to_string());
        }
    }
    // Earlier imports kept only the effective windows. Scratch-only or
    // course-limited expansions cannot be recovered from those windows.
    if stages.iter().any(BeatorajaReplay::uses_custom_judge) {
        revision.push("judge-assist-v1".to_owned());
    }
    if revision.is_empty() {
        revision.push(REPLAY_IMPORT_CONVERSION.to_owned());
    }
    if !request.replace_device_kind && stages.iter().any(BeatorajaReplay::has_recorded_devices) {
        revision.push("event-devices-v1".to_owned());
    }
    revision.join(":")
}

fn import_one(
    library_db: &LibraryDatabase,
    score_db: &mut ScoreDatabase,
    profile_paths: &ProfilePaths,
    request: &ImportBeatorajaReplaysRequest,
    source_path: &Path,
    defaults: ReplayImportDefaults,
    course_targets: &[CourseReplayTarget],
    files: &mut ImportFiles,
) -> Result<ImportOneOutcome> {
    let history = history::HistoryName::from_path(source_path)?;
    let (document, digest) = load_beatoraja_replay_document_with_fingerprint(source_path)?;
    let replay = match document {
        BeatorajaReplayDocument::Single(replay) => *replay,
        BeatorajaReplayDocument::Course(_) if history.is_some() => {
            bail!("beatoraja replay logs only support single-chart recordings");
        }
        BeatorajaReplayDocument::Course(stages) => {
            let mut cleanup = journal::Journal::default();
            let result = import_course_replay(
                library_db,
                score_db,
                profile_paths,
                request,
                source_path,
                &digest,
                defaults,
                course_targets,
                stages,
                &mut files.course_devices,
                &mut cleanup,
            );
            cleanup.finish(score_db, profile_paths);
            return match result {
                Err(error) if error.is::<super::course_score_db::CourseReplaySlotChanged>() => {
                    Ok(ImportOneOutcome::ProtectedSlot(error.to_string()))
                }
                other => other,
            };
        }
    };
    if !replay.has_key_input() {
        return Ok(ImportOneOutcome::EmptyInput(
            "beatoraja replay contains no key input".to_string(),
        ));
    }
    let chart_sha256 = replay.chart_sha256()?;
    let charts: Vec<_> = library_db
        .preferred_chart_metadata(chart_sha256)?
        .into_iter()
        .map(|source| source.chart)
        .collect();
    let Some(chart) = charts.first() else {
        return Ok(ImportOneOutcome::MissingChart(format!(
            "chart {} is not registered in the BMZ library",
            super::common::hash_to_hex(&chart_sha256)
        )));
    };
    ensure_consistent_chart_rows(&charts)?;

    let key_mode = chart
        .source_key_mode()
        .with_context(|| format!("unsupported library key mode: {}", chart.mode))?;
    let ln_setting = replay_ln_setting(&replay)?;
    let ln_policy = score_ln_policy(ln_setting, chart.ln_profile);
    let mut conversion = BeatorajaReplayConversion {
        key_mode,
        ln_policy,
        judge_constraint: bmz_core::course::CourseJudgeConstraint::Normal,
        device_kind: request.device_kind,
        h_random_threshold_ms: Some(defaults.h_random_threshold_ms),
        seven_to_nine_type: defaults.seven_to_nine_type,
    };
    if let Some(name) = history {
        return name.save(profile_paths, &mut files.history, chart, &digest, |existing| {
            let previous = existing
                .filter(|_| !request.replace_device_kind)
                .and_then(|path| super::replay::load_replay_for_chart(path, chart_sha256).ok());
            let converted = replay.convert_with_devices(
                conversion,
                request.replace_device_kind,
                previous.as_ref(),
            )?;
            validate_replay_chart(library_db, chart, &converted, ln_setting, None)?;
            Ok(converted)
        });
    }
    let slot = replay_slot_from_path(source_path)?;
    let rule_mode = RuleMode::Beatoraja;
    let key = ScoreKey::with_options(
        chart_sha256,
        ln_policy,
        replay.playback_layout(conversion)?.0.score_bucket(),
        rule_mode,
    );
    let previous = files.initial_slot(score_db, profile_paths, key, slot)?;
    let existing = previous.as_ref().filter(|row| {
        row.source_kind == ScoreSourceKind::Beatoraja
            && row.source_fingerprint.rsplit(':').next() == Some(digest.as_str())
    });
    let source_path_text = source_path.to_string_lossy().into_owned();
    let LegacyMatches { mut obsolete, aliases } = if replay.has_key_mode_settings() {
        legacy_matches(score_db, profile_paths, files, key, slot, &source_path_text, &digest)?
    } else {
        LegacyMatches::default()
    };
    let mut inferred_device = false;
    if !request.replace_device_kind {
        let device_for = |row: &ReplaySlotRecord| files.journal.slot_device(profile_paths, row);
        let remembered = |key| files.devices.get(&(key, slot, digest.clone()));
        // A choice in the corrected bucket is newer than a legacy entry,
        // even if an intervening batch has already displaced that choice.
        if let Some(kind) = existing.filter(|r| !has_inferred_device(r)).and_then(device_for) {
            conversion.device_kind = kind;
        } else if let Some(device) = remembered(key).filter(|d| d.source != DeviceSource::Fallback)
        {
            conversion.device_kind = device.kind;
        } else if replay.has_key_mode_settings() {
            let legacy = obsolete.iter().chain(&aliases).find_map(device_for).or_else(|| {
                other_buckets(key)
                    .filter_map(remembered)
                    .find(|d| d.source == DeviceSource::Legacy)
                    .map(|d| d.kind)
            });
            if let Some(kind) = legacy {
                // Later aliases share the verified choice, never the right
                // to retire an unrelated recording from the old bucket.
                conversion.device_kind = kind;
                files.devices.insert(
                    (key, slot, digest.clone()),
                    SlotDevice { kind, source: DeviceSource::Current },
                );
            } else {
                conversion.device_kind = existing
                    .and_then(device_for)
                    .or_else(|| remembered(key).map(|d| d.kind))
                    .unwrap_or(request.device_kind);
                inferred_device = true;
                // A digest-only recording may be temporarily offline. Keep
                // the old slot until its device can be read or overridden.
                obsolete.clear();
            }
        }
    }
    let mut revision = conversion_revision(
        std::slice::from_ref(&replay),
        std::slice::from_ref(chart),
        request,
        defaults,
    );
    if inferred_device {
        revision.push(':');
        revision.push_str(INFERRED_DEVICE);
    }
    let source_fingerprint = format!(
        "{revision}:{}:{}:{digest}",
        conversion.device_kind.as_str(),
        defaults.h_random_threshold_ms
    );
    let matching = existing.filter(|row| {
        obsolete.is_empty()
            && row.source_fingerprint == source_fingerprint
            && profile_paths.root_dir.join(&row.replay_path).is_file()
    });
    if matching.is_some_and(|row| row.replay_path.starts_with("replay/slot-import-")) {
        return Ok(ImportOneOutcome::UnchangedSlot(key, slot));
    }
    let converted = replay.convert_with_devices(conversion, request.replace_device_kind, None)?;
    // A failed legacy import could overwrite the fixed name without updating its
    // fingerprint in SQLite. Only trust it if the saved bytes match this conversion.
    if let Some(row) = matching
        && imported_slot_path(row)
        && super::replay::saved_replay_info(
            &profile_paths.root_dir.join(&row.replay_path),
            &converted,
        )
        .is_ok()
    {
        return Ok(ImportOneOutcome::UnchangedSlot(key, slot));
    }
    validate_replay_chart(library_db, chart, &converted, ln_setting, None)?;
    if let Some(previous) = previous.as_ref()
        && previous.source_kind != ScoreSourceKind::Beatoraja
        && !request.overwrite_protected_slots
    {
        return Ok(ImportOneOutcome::ProtectedSlot(protected_slot_message(previous)));
    }

    let file_name = replay_slot_file_name(
        chart_sha256,
        ln_policy,
        converted.double_option_bucket(),
        rule_mode,
        slot,
    );
    let mut file = stage_slot_file(profile_paths, &mut files.journal, &file_name)?;
    let name =
        file.path().file_name().and_then(|name| name.to_str()).context("invalid slot file name")?;
    let replay_path = format!("replay/{name}");
    // The generation is not visible to readers until the row commits.
    // Write it directly so a hard stop cannot leave a second, untracked file.
    super::replay::write_staged_slot(file.as_file_mut(), &converted)?;
    let staged = file.into_temp_path();
    let record = ReplaySlotRecord {
        chart_sha256,
        ln_policy,
        double_option: converted.double_option_bucket(),
        rule_mode,
        slot,
        rule: ReplaySlotRule::Always,
        replay_path,
        played_at: converted.played_at,
        ex_score: None,
        bp: None,
        cb: None,
        max_combo: None,
        clear_rank: None,
        source_kind: ScoreSourceKind::Beatoraja,
        source_path: source_path_text,
        source_fingerprint,
    };
    let import = ReplaySlotImport { record, previous, obsolete };
    Ok(ImportOneOutcome::Imported(Box::new(PendingSlot { import, staged })))
}

fn stage_slot_file(
    paths: &ProfilePaths,
    journal: &mut journal::Journal,
    file_name: &str,
) -> Result<tempfile::NamedTempFile> {
    let replay_dir = &paths.replay_dir;
    // Retain the extended-length prefix even when the directory fits MAX_PATH.
    #[cfg(windows)]
    let replay_dir = &replay_dir.canonicalize()?;
    Ok(tempfile::Builder::new()
        .prefix("slot-import-")
        .rand_bytes(SLOT_GENERATION_LENGTH)
        .suffix(&format!("-{file_name}"))
        .make_in(replay_dir, |path| journal.reserve(paths, path))?)
}

fn replay_course_targets(library_db: &LibraryDatabase) -> Result<Vec<CourseReplayTarget>> {
    Ok(library_db
        .list_courses()?
        .into_iter()
        .filter_map(|stored| {
            let identity =
                crate::ir::course_payload::course_identity_from_stored(library_db, &stored)?;
            Some(CourseReplayTarget {
                source: stored.source,
                definition: stored.definition,
                course_hash: identity.course_hash,
                constraints_json: identity.constraints_json,
                chart_sha256s_json: identity.chart_sha256s_json,
                chart_sha256s: identity.chart_sha256s,
                kind: identity.definition.kind,
            })
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn import_course_replay(
    library_db: &LibraryDatabase,
    score_db: &mut ScoreDatabase,
    profile_paths: &ProfilePaths,
    request: &ImportBeatorajaReplaysRequest,
    source_path: &Path,
    digest: &str,
    defaults: ReplayImportDefaults,
    course_targets: &[CourseReplayTarget],
    stages: Vec<BeatorajaReplay>,
    devices: &mut std::collections::HashMap<CourseDeviceKey, InputDeviceKind>,
    cleanup: &mut journal::Journal,
) -> Result<ImportOneOutcome> {
    if stages.is_empty() {
        return Ok(ImportOneOutcome::CourseReplay(
            "beatoraja course replay contains no stages".to_string(),
        ));
    }
    if let Some((position, _)) = stages.iter().enumerate().find(|(_, stage)| !stage.has_key_input())
    {
        return Ok(ImportOneOutcome::CourseReplay(format!(
            "beatoraja course replay stage {} contains no key input",
            position + 1
        )));
    }
    let ln_setting = replay_ln_setting(&stages[0])?;
    for stage in stages.iter().skip(1) {
        if replay_ln_setting(stage)? != ln_setting {
            return Ok(ImportOneOutcome::CourseReplay(
                "beatoraja course replay stages disagree on long-note mode".to_string(),
            ));
        }
    }

    let mut stage_hashes = Vec::with_capacity(stages.len());
    let mut charts = Vec::with_capacity(stages.len());
    for (position, stage) in stages.iter().enumerate() {
        let sha256 = stage.chart_sha256()?;
        let rows: Vec<_> = library_db
            .preferred_chart_metadata(sha256)?
            .into_iter()
            .map(|source| source.chart)
            .collect();
        let Some(chart) = rows.first() else {
            return Ok(ImportOneOutcome::MissingChart(format!(
                "course stage {} chart {} is not registered in the BMZ library",
                position + 1,
                super::common::hash_to_hex(&sha256),
            )));
        };
        ensure_consistent_chart_rows(&rows)?;
        stage_hashes.push(sha256);
        charts.push(chart.clone());
    }

    let source_stem = source_path
        .file_stem()
        .and_then(|value| value.to_str())
        .context("invalid replay filename")?;
    // beatoraja prefixes a course filename with C/H only when at least one
    // chart in the full course contains an undefined LN.  A failed attempt may
    // contain only the played prefix of that course, so try the unprefixed form
    // and the mode-specific form before resolving the full definition.
    let ln_prefixes: &[&str] = match ln_setting {
        LnPolicySetting::AutoCn | LnPolicySetting::ForceCn => &["", "C"],
        LnPolicySetting::AutoHcn | LnPolicySetting::ForceHcn => &["", "H"],
        LnPolicySetting::AutoLn | LnPolicySetting::ForceLn => &[""],
    };
    let mut matched = course_targets
        .iter()
        .filter_map(|target| {
            if stage_hashes.len() > target.chart_sha256s.len()
                || target.chart_sha256s[..stage_hashes.len()] != stage_hashes
            {
                return None;
            }
            ln_prefixes.iter().find_map(|ln_prefix| {
                let base = beatoraja_course_replay_base_name(
                    ln_prefix,
                    &target.chart_sha256s,
                    &target.definition,
                );
                course_replay_slot_from_stem(source_stem, &base).map(|slot| (target, slot))
            })
        })
        .collect::<Vec<_>>();
    matched.sort_by(|(left, _), (right, _)| left.course_hash.cmp(&right.course_hash));
    matched.dedup_by(|(left, left_slot), (right, right_slot)| {
        left.course_hash == right.course_hash && left_slot == right_slot
    });
    let Some((target, slot)) = matched.first().copied() else {
        return Ok(ImportOneOutcome::MissingCourse(format!(
            "no registered BMZ course matches {} ordered stages and filename constraints",
            stages.len()
        )));
    };
    if matched.len() > 1 {
        return Ok(ImportOneOutcome::MissingCourse(format!(
            "multiple registered BMZ courses match {} ordered stages and filename constraints",
            stages.len()
        )));
    }

    let rule_mode = RuleMode::Beatoraja;
    let ln_policy = crate::screens::select_model::normalized_course_ln_policy_for_definition(
        library_db,
        &target.definition,
        ln_setting,
    )?;
    // Read the source and stage paths in one SQLite snapshot. The last
    // replay-only row can be deleted and its ID reused during conversion.
    let read = score_db.conn().unchecked_transaction()?;
    let previous =
        score_db.course_replay_slot_source(&target.course_hash, ln_policy, rule_mode, slot)?;
    if let Some(previous) = previous.as_ref()
        && (!previous.replay_only || previous.source_kind != ScoreSourceKind::Beatoraja.as_str())
        && !request.overwrite_protected_slots
    {
        return Ok(ImportOneOutcome::ProtectedSlot(format!(
            "course slot {} is owned by {} and was not overwritten",
            slot + 1,
            previous.source_kind,
        )));
    }
    let prior = previous
        .as_ref()
        .filter(|row| row.replay_only && row.source_kind == ScoreSourceKind::Beatoraja.as_str());
    let previous_stages = match &previous {
        Some(row) => score_db.list_course_replays(row.course_score_id)?,
        None => Vec::new(),
    };
    read.commit()?;
    let old_replays = if prior.is_some() { previous_stages.as_slice() } else { &[] };
    let device_key = |hash: &str| (target.course_hash.clone(), ln_policy, slot, hash.to_owned());
    if !request.replace_device_kind
        && let Some(row) = prior
        && let Some(device) = recorded_course_device(
            profile_paths,
            &row.source_fingerprint,
            old_replays.iter().map(|r| (r.replay_path.as_str(), r.chart_sha256)),
        )
    {
        let old_digest = row.source_fingerprint.rsplit(':').next().unwrap_or_default();
        if device == request.device_kind {
            devices.remove(&device_key(old_digest));
        } else {
            devices.insert(device_key(old_digest), device);
        }
    }
    let device_kind = devices.get(&device_key(digest)).copied().unwrap_or(request.device_kind);
    let revision = conversion_revision(&stages, &charts, request, defaults);
    let source_fingerprint =
        format!("{revision}:{}:{}:{digest}", device_kind.as_str(), defaults.h_random_threshold_ms);
    if let Some(previous) = previous.as_ref()
        && previous.source_fingerprint == source_fingerprint
        && !old_replays.is_empty()
        && old_replays.iter().all(|r| profile_paths.root_dir.join(&r.replay_path).is_file())
    {
        return Ok(ImportOneOutcome::Unchanged);
    }

    // A completed import or an interrupted conversion can leave stages
    // behind. Journal both generations, but collect only unreferenced files.
    record_course_stages(
        cleanup,
        profile_paths,
        &target.course_hash,
        ln_policy,
        rule_mode,
        old_replays,
    )?;
    let mut id = [0; SLOT_GENERATION_LENGTH / 2];
    getrandom::getrandom(&mut id).map_err(|error| anyhow::anyhow!("course replay ID: {error}"))?;
    let generation = format!("course-import-{}", super::common::hash_to_hex(&id));
    let mut replay_records = Vec::with_capacity(stages.len());
    let mut chart_records = Vec::with_capacity(stages.len());
    let mut played_at = i64::MIN;
    let mut course_arrange = "Normal".to_string();
    for (position, ((stage, chart), sha256)) in
        stages.iter().zip(charts.iter()).zip(stage_hashes.iter()).enumerate()
    {
        let key_mode = chart
            .source_key_mode()
            .with_context(|| format!("unsupported library key mode: {}", chart.mode))?;
        let converted = stage
            .convert_with_devices(
                BeatorajaReplayConversion {
                    key_mode,
                    ln_policy,
                    judge_constraint: target.definition.constraints.judge,
                    device_kind,
                    h_random_threshold_ms: Some(defaults.h_random_threshold_ms),
                    seven_to_nine_type: defaults.seven_to_nine_type,
                },
                request.replace_device_kind,
                None,
            )
            .with_context(|| format!("cannot convert course replay stage {}", position + 1))?;
        validate_replay_chart(
            library_db,
            chart,
            &converted,
            ln_setting,
            crate::screens::select_model::course_ln_fallback(target.definition.constraints.ln),
        )
        .with_context(|| format!("cannot convert course replay stage {}", position + 1))?;
        played_at = played_at.max(converted.played_at);
        if position == 0 {
            course_arrange = converted.arrange.clone();
        }
        let file_name = imported_course_replay_file_name(
            &target.course_hash,
            ln_policy,
            rule_mode,
            slot,
            position,
        );
        let replay_path = format!("replay/{generation}/{file_name}");
        let mut file = cleanup.reserve_course_stage(profile_paths, &replay_path, position == 0)?;
        super::replay::write_staged_slot(&mut file, &converted)?;
        replay_records.push(CourseReplayRecord {
            position: position as i64,
            chart_sha256: *sha256,
            replay_path,
        });
        chart_records.push(CourseScoreChartRecord {
            position: position as i64,
            chart_sha256: *sha256,
            ex_score: 0,
            max_combo: 0,
            clear_type: "NoPlay".to_string(),
            gauge_value: 0.0,
        });
    }
    let record = CourseScoreInsert {
        freq_semitones: None,
        course_hash: target.course_hash.clone(),
        ln_policy,
        rule_mode,
        source: target.source.clone(),
        course_key: target.definition.key.clone(),
        title: target.definition.title.clone(),
        kind: target.kind.clone(),
        constraints_json: target.constraints_json.clone(),
        folder_ir_disabled: false,
        chart_sha256s_json: target.chart_sha256s_json.clone(),
        ex_score: 0,
        max_ex_score: 0,
        clear_type: "NoPlay".to_string(),
        gauge_type: String::new(),
        gauge_value: 0.0,
        max_combo: 0,
        bp: 0,
        course_failed: false,
        course_clear: false,
        arrange: course_arrange,
        trophies_json: "[]".to_string(),
        played_at,
        charts: chart_records,
        replays: replay_records,
        achieved_trophies: Vec::new(),
    };
    super::course_score_db::insert_imported_course_replay(
        score_db.conn_mut(),
        &record,
        slot,
        &source_path.to_string_lossy(),
        &source_fingerprint,
        super::course_score_db::ExpectedCourseSlot::Snapshot(previous.as_ref(), &previous_stages),
    )?;
    Ok(ImportOneOutcome::ImportedCourse { replaced: previous.is_some() })
}

fn beatoraja_course_replay_base_name(
    ln_prefix: &str,
    stage_hashes: &[[u8; 32]],
    definition: &CourseDefinition,
) -> String {
    let mut name = String::from(ln_prefix);
    for hash in stage_hashes {
        name.push_str(&super::common::hash_to_hex(hash)[..10]);
    }
    let constraint_codes = if definition.constraints.source_constraints.is_empty() {
        definition
            .constraints
            .canonical_names()
            .into_iter()
            .filter_map(beatoraja_constraint_code)
            .collect::<String>()
    } else {
        definition
            .constraints
            .source_constraints
            .iter()
            .filter_map(|name| beatoraja_constraint_code(name))
            .collect::<String>()
    };
    if !constraint_codes.is_empty() {
        name.push('_');
        name.push_str(&constraint_codes);
    }
    name
}

fn beatoraja_constraint_code(name: &str) -> Option<&'static str> {
    match name {
        "no_speed" | "NO_SPEED" => Some("04"),
        "no_good" | "NO_GOOD" => Some("05"),
        "no_great" | "NO_GREAT" => Some("06"),
        "gauge_lr2" | "GAUGE_LR2" => Some("07"),
        "gauge_5k" | "GAUGE_5KEYS" => Some("08"),
        "gauge_7k" | "GAUGE_7KEYS" => Some("09"),
        "gauge_9k" | "GAUGE_9KEYS" => Some("10"),
        "gauge_24k" | "GAUGE_24KEYS" => Some("11"),
        "ln" | "LN" => Some("12"),
        "cn" | "CN" => Some("13"),
        "hcn" | "HCN" => Some("14"),
        _ => None,
    }
}

fn course_replay_slot_from_stem(stem: &str, base: &str) -> Option<u8> {
    if stem == base {
        return Some(0);
    }
    let suffix = stem.strip_prefix(base)?.strip_prefix('_')?;
    match suffix {
        "1" => Some(1),
        "2" => Some(2),
        "3" => Some(3),
        _ => None,
    }
}

// Reject unplayable recordings before replacing any slot. The library scan
// may have selected a different static branch from the recorded one.
fn validate_replay_chart(
    library_db: &LibraryDatabase,
    chart: &ChartListItem,
    file: &ReplayFile,
    ln_setting: LnPolicySetting,
    course_fallback: Option<bmz_chart::model::LongNoteMode>,
) -> Result<()> {
    // The .brd converter sets a judge revision only for 0.9.0 metadata.
    let modifiers = file.beatoraja_chart_modifiers;
    let check_branches = check_recorded_branches(file.conditional_branches.as_deref(), chart);
    if !check_branches && modifiers.is_none() && (!chart.has_bms_random || file.judge_revision == 0)
    {
        return Ok(());
    }
    // An empty BMSON conditional_blocks array can leave only a source flag.
    if !check_branches
        && !chart.has_bms_random
        && chart.kaleid.version == bmz_chart::kaleid::INTERPRETATION_VERSION
        && chart.kaleid.source.conditional == chart.kaleid.effective.conditional
    {
        return super::replay::RecordedChartModifiers::validate_chart_features(
            chart.kaleid.effective.conditional,
            chart.kaleid.effective.free_zone,
        );
    }
    let (_, imported) = library_db.load_chart_source_bytes(
        chart.chart_id,
        bmz_chart::import::BmsRandomSource::Choices {
            random: file.bms_random_choices.clone().unwrap_or_default(),
            switches: file.bms_switch_choices.clone().unwrap_or_default(),
        },
    )?;
    if let Some(branches) = &file.conditional_branches {
        super::replay::validate_conditional_branches(branches, &imported.chart)?;
    }
    if let Some(modifiers) = modifiers {
        modifiers.validate_chart(&imported.chart)?;
    }
    if chart.has_bms_random && (file.judge_revision != 0 || modifiers.is_some()) {
        // Key codes were interpreted using the library layout. A different
        // branch can turn the same code from a key into a scratch direction.
        if chart.source_key_mode() != Some(imported.chart.source_key_mode()) {
            bail!("recorded branch and library chart disagree on key mode");
        }
        // A normalized score key can force LN when the scan saw no LN.
        // Only reject if applying it would change the recorded branch's rules.
        let profile = crate::ln_policy::ChartLnProfile::from_chart(&imported.chart);
        let effective =
            |setting| crate::ln_policy::course_score_ln_policy(setting, course_fallback, profile);
        let stored = file.recorded_ln_setting()?.context("missing replay long-note policy")?;
        if effective(stored) != effective(ln_setting) {
            bail!("stored long-note policy cannot reproduce the recorded branch");
        }
    }
    Ok(())
}

fn ensure_consistent_chart_rows(charts: &[ChartListItem]) -> Result<()> {
    let Some(first) = charts.first() else {
        return Ok(());
    };
    if charts
        .iter()
        .skip(1)
        .any(|chart| chart.mode != first.mode || chart.ln_profile != first.ln_profile)
    {
        bail!("duplicate library charts disagree on key mode or long-note profile");
    }
    Ok(())
}

fn replay_ln_setting(replay: &BeatorajaReplay) -> Result<LnPolicySetting> {
    match replay.ln_mode() {
        0 => Ok(LnPolicySetting::AutoLn),
        1 => Ok(LnPolicySetting::AutoCn),
        2 => Ok(LnPolicySetting::AutoHcn),
        mode => bail!("unknown beatoraja long-note mode: {mode}"),
    }
}

fn has_brd_extension(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("brd"))
}

fn replay_slot_from_path(path: &Path) -> Result<u8> {
    let stem =
        path.file_stem().and_then(|stem| stem.to_str()).context("invalid replay filename")?;
    let slot = stem.rsplit_once('_').and_then(|(_, suffix)| suffix.parse::<u8>().ok()).unwrap_or(0);
    if slot > 3 {
        bail!("beatoraja replay slot index is outside 0..=3: {slot}");
    }
    Ok(slot)
}

fn load_import_defaults(player_root: Option<&Path>) -> (ReplayImportDefaults, Option<String>) {
    let Some(player_root) = player_root else {
        return (
            ReplayImportDefaults {
                h_random_threshold_ms: DEFAULT_BEATORAJA_H_RANDOM_THRESHOLD_MS,
                seven_to_nine_type: SevenToNineType::Fixed,
            },
            Some(
                "config_player.json was not located; using beatoraja's 125 ms default".to_string(),
            ),
        );
    };
    let path = player_root.join("config_player.json");
    let config = fs::symlink_metadata(&path)
        .ok()
        .filter(|meta| meta.is_file() && !crate::paths::is_link_or_reparse_point(meta))
        .and_then(|_| fs::read(&path).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .unwrap_or_default();
    let seven_to_nine_type = config
        .get("sevenToNineType")
        .and_then(serde_json::Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .map(seven_to_nine_type)
        .unwrap_or_default();
    let (h_random_threshold_ms, warning) =
        match config.get("hranThresholdBPM").and_then(serde_json::Value::as_i64) {
            Some(value) if value > 0 => {
                let value = u32::try_from(value).unwrap_or(u32::MAX);
                (15_000_u32.div_ceil(value), None)
            }
            Some(0) => (0, None),
            _ => (
                DEFAULT_BEATORAJA_H_RANDOM_THRESHOLD_MS,
                Some(format!(
                    "{} did not provide hranThresholdBPM; using beatoraja's 125 ms default",
                    path.display()
                )),
            ),
        };
    (ReplayImportDefaults { h_random_threshold_ms, seven_to_nine_type }, warning)
}

#[cfg(test)]
mod tests {
    mod history_import;

    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE;
    use bmz_chart::hash::compute_chart_identity;
    use bmz_chart::model::{ChartMetadata, PlayableChart};
    use bmz_core::course::{
        CourseClassConstraint, CourseConstraints, CourseEntry, CourseGaugeConstraint,
        CourseJudgeConstraint, CourseKind, CourseLnConstraint, CourseSpeedConstraint,
    };
    use bmz_core::time::TimeUs;
    use bmz_gameplay::judge::model::JudgeAlgorithm;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use rusqlite::Connection;
    use serde_json::json;

    use super::*;
    use crate::storage::common::configure_connection;
    use crate::storage::library_db::ChartImportRecord;
    use crate::storage::migration::{LIBRARY_MIGRATIONS, SCORE_MIGRATIONS, run_migrations};
    use crate::storage::replay::{load_replay, save_replay};

    fn temp_root(label: &str) -> PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir()
            .join(format!("bmz-replay-import-{label}-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn replay_value() -> serde_json::Value {
        let mut packed = Vec::new();
        packed.push(1);
        packed.extend_from_slice(&10_000_i64.to_le_bytes());
        packed.push((-1_i8) as u8);
        packed.extend_from_slice(&20_000_i64.to_le_bytes());
        json!({
            "sha256": "0202020202020202020202020202020202020202020202020202020202020202",
            "mode": 1,
            "keyinput": URL_SAFE.encode(gzip(&packed)),
            "gauge": 3,
            "rand": [1],
            "date": 1_700_000_123_i64,
            "randomoption": 0,
            "randomoptionseed": 42,
            "randomoption2": 0,
            "randomoption2seed": 84,
            "doubleoption": 0
        })
    }

    fn replay_bytes() -> Vec<u8> {
        gzip(replay_value().to_string().as_bytes())
    }

    fn chart() -> PlayableChart {
        let mut chart = PlayableChart {
            identity: compute_chart_identity(b"beatoraja replay import test"),
            metadata: ChartMetadata {
                title: "Import Target".to_string(),
                key_modes: bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
                kaleid: bmz_chart::kaleid::KaleidProvenance::imported(),
                ..Default::default()
            },
            lane_notes: std::array::from_fn(|_| Vec::new()),
            long_notes: Vec::new(),
            bgm_events: Vec::new(),
            bga_events: Vec::new(),
            timing_events: Vec::new(),
            scroll_events: Vec::new(),
            speed_events: Vec::new(),
            judge_rank_events: Vec::new(),
            bgm_volume_events: Vec::new(),
            key_volume_events: Vec::new(),
            text_events: Vec::new(),
            bga_opacity_events: Vec::new(),
            bga_argb_events: Vec::new(),
            swbga_definitions: Vec::new(),
            bga_keybound_events: Vec::new(),
            bga_asset_by_bmp_key: HashMap::new(),
            bar_lines: Vec::new(),
            sounds: Vec::new(),
            bga_assets: Vec::new(),
            total_notes: 1,
            end_time: TimeUs(1_000_000),
        };
        chart.identity.file_md5 = [1; 16];
        chart.identity.file_sha256 = [2; 32];
        chart
    }

    fn databases() -> (LibraryDatabase, ScoreDatabase) {
        let mut library_conn = Connection::open_in_memory().unwrap();
        configure_connection(&library_conn).unwrap();
        run_migrations(&mut library_conn, LIBRARY_MIGRATIONS).unwrap();
        let mut library_db = LibraryDatabase::from_connection(library_conn);
        let chart = chart();
        library_db
            .upsert_chart_import(&ChartImportRecord {
                root_id: None,
                file_path: Path::new("/songs/import.bms"),
                file_size: 1,
                modified_at: 1,
                scanned_at: 1,
                chart: &chart,
            })
            .unwrap();

        let mut score_conn = Connection::open_in_memory().unwrap();
        configure_connection(&score_conn).unwrap();
        run_migrations(&mut score_conn, SCORE_MIGRATIONS).unwrap();
        (library_db, ScoreDatabase::from_connection(score_conn))
    }

    fn profile_paths(root: &Path) -> ProfilePaths {
        ProfilePaths::from_root(root.join("profile"))
    }

    #[test]
    fn unsupported_chart_modifiers_leave_the_existing_slot_and_bytes_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let player = tmp.path().join("player");
        fs::create_dir_all(player.join("replay")).unwrap();
        let paths = profile_paths(tmp.path());
        let (mut library, mut scores) = databases();
        let chart_path = tmp.path().join("conditional.bms");
        fs::write(
            &chart_path,
            "#TITLE Dynamic\n#BPM 120\n#WAV01 a.wav\n#00119:01\n\
             #CONDITIONAL 2\n#WHEN SCORE>=2\n#00311:0101\n#DEFAULT\n#00311:01\n#ENDCONDITIONAL\n",
        )
        .unwrap();
        let imported =
            crate::storage::import::import_chart_file(&mut library, &chart_path, None, Some(1), 0)
                .unwrap();
        assert!(imported.chart.metadata.has_conditional());
        let hash = imported.chart.identity.file_sha256;
        let hex = crate::storage::common::hash_to_hex(&hash);
        let source = player.join("replay").join(format!("{hex}.brd"));
        let request = ImportBeatorajaReplaysRequest::new(&player);
        let mut value = replay_value();
        value["sha256"] = json!(hex);
        fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
        let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(report.imported, 1, "{:?}", report.issues);
        let key = ScoreKey::new(hash, crate::ln_policy::LnScorePolicy::ForceLn);
        let slot = scores.replay_slot(key, 0).unwrap().unwrap();
        let saved = paths.root_dir.join(&slot.replay_path);
        let bytes = fs::read(&saved).unwrap();

        value["chartModifiers"] = json!({"seed": 1, "scrollMode": 1});
        fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
        let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!((report.unsupported, report.replaced), (1, 0));
        assert!(report.issues[0].message.contains("chartModifiers"));
        assert_eq!(scores.replay_slot(key, 0).unwrap().unwrap(), slot);
        assert_eq!(fs::read(&saved).unwrap(), bytes);

        let day = player.join("replaylog/2026-12/07");
        fs::create_dir_all(&day).unwrap();
        fs::write(day.join("20261207_120000.brd"), gzip(value.to_string().as_bytes())).unwrap();
        let history = ImportBeatorajaReplaysRequest::new(&day);
        let report = import_beatoraja_replays(&library, &mut scores, &paths, &history).unwrap();
        assert_eq!(report.unsupported, 1);
        assert!(report.issues[0].message.contains("chartModifiers"));
        assert!(!history_directory(&paths.replay_dir).exists());
    }

    #[test]
    fn chart_modifiers_validate_the_recorded_random_branch_before_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        let player = tmp.path().join("player");
        fs::create_dir_all(player.join("replay")).unwrap();
        let paths = profile_paths(tmp.path());
        let (mut library, mut scores) = databases();
        let chart_path = tmp.path().join("random.bms");
        let bytes = b"#TITLE Branch\n#BPM 120\n#WAV01 a.wav\n#00111:01\n\
             #RANDOM 4\n#IF 2\n#001SF:01\n#ENDIF\n\
             #IF 3\n#00219:01\n#ENDIF\n#IF 4\n#00251:0101\n#ENDIF\n#ENDRANDOM\n";
        fs::write(&chart_path, bytes).unwrap();
        let imported = bmz_chart::import::import_chart_bytes_with_random_source(
            &chart_path,
            bytes,
            bmz_chart::import::BmsRandomSource::Choices { random: vec![1], switches: vec![] },
            false,
        )
        .unwrap();
        assert!(imported.chart.metadata.has_bms_random);
        assert_eq!(imported.chart.source_key_mode().raw(), KeyMode::K5);
        assert!(imported.chart.long_notes.is_empty());
        library
            .upsert_chart_import(&ChartImportRecord {
                root_id: None,
                file_path: &chart_path,
                file_size: bytes.len() as u64,
                modified_at: 1,
                scanned_at: 1,
                chart: &imported.chart,
            })
            .unwrap();
        let hash = imported.chart.identity.file_sha256;
        let hex = crate::storage::common::hash_to_hex(&hash);
        let source = player.join("replay").join(format!("{hex}.brd"));
        let mut value = replay_value();
        value["sha256"] = json!(hex);
        value["chartModifiers"] = json!({"seed": 1, "scrollMode": 1});
        let request = ImportBeatorajaReplaysRequest::new(&player);
        // The scanned branch is 5K without LN. The other branches contain a
        // free zone, switch to 7K, or require the recorded CN setting.
        for (branch, problem) in
            [(1, None), (2, Some("chartModifiers")), (3, Some("key mode")), (4, Some("long-note"))]
        {
            value["rand"] = json!([branch]);
            fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
            let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            if let Some(problem) = problem {
                assert_eq!((report.unsupported, report.replaced), (1, 0), "branch {branch}");
                assert!(report.issues[0].message.contains(problem), "{:?}", report.issues);
            } else {
                assert_eq!(report.imported, 1, "{:?}", report.issues);
            }
        }
        let key = ScoreKey::new(hash, crate::ln_policy::LnScorePolicy::ForceLn);
        let slot = scores.replay_slot(key, 0).unwrap().unwrap();
        let replay = load_replay(&paths.root_dir.join(slot.replay_path)).unwrap();
        assert_eq!(replay.bms_random_choices, Some(vec![1]));
        // The same LN branch is safe with the original LN fallback, including
        // a 0.9.0 recording with no chart modifiers.
        value.as_object_mut().unwrap().remove("chartModifiers");
        value["primaryScoringRuleId"] = json!("beatoraja");
        value["rand"] = json!([4]);
        fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
        let refused = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(refused.unsupported, 1);
        value["mode"] = json!(0);
        fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
        let accepted = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(accepted.replaced, 1, "{:?}", accepted.issues);

        // A mixed course can store AutoLn. A course CN constraint overrides
        // the fallback of AutoLn on branch 4, but cannot override ForceLn.
        let chart = library.preferred_chart_metadata(hash).unwrap().remove(0).chart;
        let slot = scores.replay_slot(key, 0).unwrap().unwrap();
        let mut stage = load_replay(&paths.root_dir.join(slot.replay_path)).unwrap();
        assert_eq!(stage.bms_random_choices, Some(vec![4]));
        let validate = |file: &ReplayFile| {
            validate_replay_chart(
                &library,
                &chart,
                file,
                LnPolicySetting::AutoLn,
                Some(bmz_chart::model::LongNoteMode::Cn),
            )
        };
        assert!(validate(&stage).is_err());
        stage.ln_policy = crate::ln_policy::LnScorePolicy::AutoLn.as_str().to_string();
        validate(&stage).unwrap();
    }

    #[test]
    fn empty_bmson_conditional_blocks_do_not_block_chart_modifiers() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut library, mut scores) = databases();
        let path = tmp.path().join("fixed.bmson");
        let chart = json!({
            "version":"1.0.0", "info":{"title":"Fixed", "artist":"", "genre":"", "level":1,
                "init_bpm":120, "resolution":240, "mode_hint":"beat-7k"},
            "sound_channels":[{"name":"a.wav","notes":[{"x":1,"y":960,"l":0,"c":false}]}],
            "conditional_blocks":[]
        });
        fs::write(&path, chart.to_string()).unwrap();
        let imported =
            crate::storage::import::import_chart_file(&mut library, &path, None, Some(1), 0)
                .unwrap();
        assert!(!imported.chart.metadata.has_conditional());
        let hex = crate::storage::common::hash_to_hex(&imported.chart.identity.file_sha256);
        let source = tmp.path().join(format!("{hex}.brd"));
        let mut value = replay_value();
        value["sha256"] = json!(hex);
        value["chartModifiers"] = json!({"seed": 1, "scrollMode": 1});
        fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
        let request = ImportBeatorajaReplaysRequest::new(&source);
        let report =
            import_beatoraja_replays(&library, &mut scores, &profile_paths(tmp.path()), &request)
                .unwrap();
        assert_eq!(report.imported, 1, "{:?}", report.issues);
    }

    fn current_slot_path(scores: &ScoreDatabase, paths: &ProfilePaths, key: ScoreKey) -> PathBuf {
        paths.root_dir.join(scores.replay_slot(key, 0).unwrap().unwrap().replay_path)
    }

    fn fixed_slot(
        scores: &mut ScoreDatabase,
        paths: &ProfilePaths,
        key: ScoreKey,
    ) -> ReplaySlotRecord {
        let mut old = scores.replay_slot(key, 0).unwrap().unwrap();
        let name = replay_slot_file_name(
            key.chart_sha256,
            key.ln_policy,
            key.double_option,
            key.rule_mode,
            0,
        );
        fs::rename(paths.root_dir.join(&old.replay_path), paths.replay_dir.join(&name)).unwrap();
        old.replay_path = format!("replay/{name}");
        scores.upsert_replay_slot(&old).unwrap();
        old
    }

    #[test]
    fn device_fallback_survives_legacy_fingerprints_but_does_not_leak_into_new_plays() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join(format!("{}.brd", "02".repeat(32)));
        fs::write(&source, replay_bytes()).unwrap();
        let paths = profile_paths(tmp.path());
        let (library, mut scores) = databases();
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let import = |scores: &mut ScoreDatabase, request: &ImportBeatorajaReplaysRequest| {
            import_beatoraja_replays(&library, scores, &paths, request).unwrap()
        };
        let mut request = ImportBeatorajaReplaysRequest::new(&source);
        request.device_kind = InputDeviceKind::Controller;
        assert_eq!(import(&mut scores, &request).imported, 1);
        let mut slot = scores.replay_slot(key, 0).unwrap().unwrap();
        let device = |scores: &ScoreDatabase| {
            load_replay(&current_slot_path(scores, &paths, key)).unwrap().events[0].device_kind
        };
        slot.source_fingerprint = slot.source_fingerprint.rsplit(':').next().unwrap().to_owned();
        scores.upsert_replay_slot(&slot).unwrap();
        request.device_kind = InputDeviceKind::Keyboard;
        assert_eq!(import(&mut scores, &request).replaced, 1);
        assert_eq!(device(&scores), InputDeviceKind::Controller);
        assert_eq!(import(&mut scores, &request).unchanged, 1);

        let mut value = replay_value();
        value["date"] = json!(1_700_000_222);
        fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
        assert_eq!(import(&mut scores, &request).replaced, 1);
        assert_eq!(device(&scores), InputDeviceKind::Keyboard);
        value["controllerEventKeys"] = json!([0]);
        fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
        request.replace_device_kind = true;
        assert_eq!(import(&mut scores, &request).replaced, 1);
        assert_eq!(device(&scores), InputDeviceKind::Keyboard);
        request.replace_device_kind = false;
        assert_eq!(import(&mut scores, &request).replaced, 1);
        assert_eq!(device(&scores), InputDeviceKind::Controller);
        assert_eq!(import(&mut scores, &request).unchanged, 1);
    }

    #[test]
    fn displaced_device_fallback_survives_the_next_batch_with_key_mode_metadata() {
        let root = tempfile::tempdir().unwrap();
        let paths = profile_paths(root.path());
        let (library, mut scores) = databases();
        let original = root.path().join("z_0.brd");
        let mut value = replay_value();
        value["keyModeConvert"] = json!(0);
        fs::write(&original, gzip(value.to_string().as_bytes())).unwrap();
        let mut initial = ImportBeatorajaReplaysRequest::new(&original);
        initial.device_kind = InputDeviceKind::Midi;
        assert!(!initial.replace_device_kind);
        let first = import_beatoraja_replays(&library, &mut scores, &paths, &initial).unwrap();
        assert_eq!(first.imported, 1);
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let device = |db: &ScoreDatabase| {
            load_replay(&current_slot_path(db, &paths, key)).unwrap().events[0].device_kind
        };
        assert_eq!(device(&scores), InputDeviceKind::Midi);

        let other = root.path().join("a_0.brd");
        value["date"] = json!(1_700_000_456_i64);
        fs::write(&other, gzip(value.to_string().as_bytes())).unwrap();
        let request = ImportBeatorajaReplaysRequest::new(root.path());
        let mut files = ImportFiles::default();
        let mut report = ReplayImportReport::default();
        // Flush at the same boundary as a full batch, without 255 unrelated charts.
        for (path, expected) in
            [(&other, InputDeviceKind::Keyboard), (&original, InputDeviceKind::Midi)]
        {
            let staged = import_one(
                &library,
                &mut scores,
                &paths,
                &request,
                path,
                load_import_defaults(None).0,
                &[],
                &mut files,
            )
            .unwrap();
            let ImportOneOutcome::Imported(slot) = staged else { panic!("expected an import") };
            let mut batch = PendingSlots::from([((key, 0), *slot)]);
            flush_slots(&mut scores, &paths, &mut batch, &request, &mut files, &mut report)
                .unwrap();
            assert_eq!(device(&scores), expected);
        }
        assert_eq!(report.replaced, 2);
    }

    #[test]
    fn reimport_keeps_the_original_device_across_a_batch_of_distinct_slots() {
        check_batched_device(false, false, None);
        check_batched_device(true, false, None);
    }

    #[test]
    fn a_keyboard_change_invalidates_the_cached_device_across_batches() {
        check_batched_device(false, true, None);
    }

    #[test]
    fn a_keyboard_choice_in_the_corrected_bucket_overrides_a_legacy_device() {
        check_batched_device(true, true, None);
    }

    #[test]
    fn a_later_alias_inherits_the_repaired_device_after_a_batch_boundary() {
        check_batched_device(true, false, Some("zz_0.brd"));
    }

    #[test]
    fn an_earlier_alias_cannot_override_a_legacy_choice_with_an_inferred_default() {
        check_batched_device(true, false, Some("x_0.brd"));
    }

    fn another_chart_replay(library: &mut LibraryDatabase, i: usize) -> Vec<u8> {
        let mut other = chart();
        other.identity = compute_chart_identity(&i.to_le_bytes());
        library
            .upsert_chart_import(&ChartImportRecord {
                root_id: None,
                file_path: Path::new(&format!("/songs/other{i}.bms")),
                file_size: 1,
                modified_at: 1,
                scanned_at: 1,
                chart: &other,
            })
            .unwrap();
        let mut value = replay_value();
        value["sha256"] = json!(crate::storage::common::hash_to_hex(&other.identity.file_sha256));
        gzip(value.to_string().as_bytes())
    }

    fn check_batched_device(relocate: bool, reset_keyboard: bool, alias: Option<&str>) {
        let root = tempfile::tempdir().unwrap();
        let player = root.path().join("player");
        let replay_dir = player.join("replay");
        fs::create_dir_all(&replay_dir).unwrap();
        let config = player.join("config_player.json");
        fs::write(&config, br#"{"hranThresholdBPM":120}"#).unwrap();
        fs::write(replay_dir.join("z_0.brd"), replay_bytes()).unwrap();
        let paths = profile_paths(root.path());
        paths.ensure_dirs().unwrap();
        crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
        let (mut library, _) = databases();
        let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
        let mut request = ImportBeatorajaReplaysRequest::new(&player);
        request.device_kind = InputDeviceKind::Controller;
        request.replace_device_kind = true;
        import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let original = current_slot_path(&scores, &paths, key);

        let target = if relocate {
            // An older importer did not recognize DOUBLE MIRROR and recorded
            // this exact file in Off. Another Off recording displaces it first.
            let source = replay_dir.join("z_0.brd");
            let mut value = replay_value();
            value["keyModeConvert"] = json!(2);
            fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
            if let Some(alias) = alias {
                fs::copy(&source, replay_dir.join(alias)).unwrap();
            }
            let mut old = scores.replay_slot(key, 0).unwrap().unwrap();
            old.source_fingerprint =
                load_beatoraja_replay_document_with_fingerprint(&source).unwrap().1;
            scores.upsert_replay_slot(&old).unwrap();
            ScoreKey { double_option: DoubleOptionScoreBucket::Battle, ..key }
        } else {
            key
        };

        // One duplicate, then a different recording of the target slot commits
        // as the 256th distinct slot. The original BRD arrives in the next batch.
        for i in 1..REPLAY_IMPORT_DB_BATCH_SIZE {
            let bytes = another_chart_replay(&mut library, i);
            fs::write(replay_dir.join(format!("a{i:03}_0.brd")), &bytes).unwrap();
            if reset_keyboard {
                fs::write(replay_dir.join(format!("ya{i:03}_1.brd")), &bytes).unwrap();
            }
            if i == 1 {
                fs::write(replay_dir.join("b_0.brd"), bytes).unwrap();
            }
        }
        let mut different = replay_value();
        different["date"] = json!(1_700_000_456_i64);
        fs::write(replay_dir.join("y_0.brd"), gzip(different.to_string().as_bytes())).unwrap();
        if reset_keyboard {
            different["date"] = json!(1_700_000_457_i64);
            if relocate {
                different["keyModeConvert"] = json!(2);
            }
            fs::write(replay_dir.join("yb_0.brd"), gzip(different.to_string().as_bytes())).unwrap();
        }
        fs::write(config, br#"{"hranThresholdBPM":150}"#).unwrap();
        let request = ImportBeatorajaReplaysRequest::new(&player);
        let report = import_beatoraja_replays_with_progress(
            &library,
            &mut scores,
            &paths,
            &request,
            |progress| {
                if reset_keyboard && progress.done == REPLAY_IMPORT_DB_BATCH_SIZE + 1 {
                    let mut writer = ScoreDatabase::open(&paths.score_db).unwrap();
                    let mut keyboard =
                        ImportBeatorajaReplaysRequest::new(replay_dir.join("z_0.brd"));
                    keyboard.replace_device_kind = true;
                    let result =
                        import_beatoraja_replays(&library, &mut writer, &paths, &keyboard).unwrap();
                    assert_eq!(result.imported, 1);
                    assert_eq!(result.replaced, usize::from(!relocate));
                }
            },
            || false,
        )
        .unwrap();
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        let batches = if reset_keyboard { 2 } else { 1 };
        assert_eq!(
            report.scanned,
            batches * REPLAY_IMPORT_DB_BATCH_SIZE + 2 + usize::from(alias.is_some())
        );
        assert_eq!(report.superseded, 1 + usize::from(alias == Some("zz_0.brd")));
        assert_eq!(report.imported, report.scanned - report.superseded);
        let final_file = load_replay(&current_slot_path(&scores, &paths, target)).unwrap();
        assert_eq!(final_file.played_at, 1_700_000_123);
        assert_eq!(final_file.h_random_threshold_ms, Some(100));
        let expected =
            if reset_keyboard { InputDeviceKind::Keyboard } else { InputDeviceKind::Controller };
        assert_eq!(final_file.events[0].device_kind, expected);
        assert!(!original.exists());
    }

    #[test]
    fn reimport_preserves_the_current_slot_and_its_file_when_the_batch_fails() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join(format!("{}.brd", "02".repeat(32)));
        let (library, mut scores) = databases();
        let paths = profile_paths(root.path());
        let request = ImportBeatorajaReplaysRequest::new(&source);
        fs::write(&source, replay_bytes()).unwrap();
        let first = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(first.imported, 1);
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let slot = scores.replay_slot(key, 0).unwrap().unwrap();
        let path = paths.root_dir.join(&slot.replay_path);
        let bytes = fs::read(&path).unwrap();
        let mut changed = replay_value();
        changed["randomoption"] = json!(4);
        changed["date"] = json!(1_700_000_777_i64);
        fs::write(&source, gzip(changed.to_string().as_bytes())).unwrap();
        scores.conn().execute_batch("PRAGMA query_only=ON").unwrap();
        let error = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap_err();
        assert_eq!(
            error.downcast_ref::<rusqlite::Error>().and_then(|e| e.sqlite_error_code()),
            Some(rusqlite::ErrorCode::ReadOnly)
        );
        assert_eq!(scores.replay_slot(key, 0).unwrap().unwrap(), slot);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 1);

        scores.conn().execute_batch("PRAGMA query_only=OFF").unwrap();
        fs::write(&source, replay_bytes()).unwrap();
        let restore = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(restore.unchanged, 1);
        assert_eq!(fs::read(&path).unwrap(), bytes);

        fs::write(&source, gzip(changed.to_string().as_bytes())).unwrap();
        let retry = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(retry.replaced, 1);
        let updated = current_slot_path(&scores, &paths, key);
        assert_ne!(updated, path);
        assert_eq!(load_replay(&updated).unwrap().played_at, 1_700_000_777);
        assert!(!path.exists());
    }

    #[test]
    fn duplicate_inputs_keep_only_the_last_generation_and_previously_shared_files() {
        let root = tempfile::tempdir().unwrap();
        let (library, mut scores) = databases();
        let paths = profile_paths(root.path());
        let request = ImportBeatorajaReplaysRequest::new(root.path());
        let import = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(&library, scores, &paths, &request).unwrap()
        };
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let source = root.path().join("a.brd");
        fs::write(&source, replay_bytes()).unwrap();
        assert_eq!(import(&mut scores).imported, 1);
        let old = scores.replay_slot(key, 0).unwrap().unwrap();
        let shared = paths.root_dir.join(&old.replay_path);
        let bytes = fs::read(&shared).unwrap();
        scores.upsert_replay_slot(&ReplaySlotRecord { slot: 1, ..old }).unwrap();

        let mut changed = replay_value();
        changed["date"] = json!(1_700_000_456_i64);
        fs::write(&source, gzip(changed.to_string().as_bytes())).unwrap();
        changed["date"] = json!(1_700_000_789_i64);
        fs::write(root.path().join("b.brd"), gzip(changed.to_string().as_bytes())).unwrap();
        let report = import(&mut scores);
        assert_eq!((report.imported, report.replaced), (1, 1));
        assert_eq!(report.superseded, 1);
        let current = current_slot_path(&scores, &paths, key);
        assert_eq!(load_replay(&current).unwrap().played_at, 1_700_000_789);
        assert_eq!(fs::read(&shared).unwrap(), bytes);
        assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 2);
        let last = root.path().join("c_1.brd");
        fs::copy(&source, &last).unwrap();
        let request = ImportBeatorajaReplaysRequest::new(&last);
        let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(report.replaced, 1);
        assert!(!shared.exists(), "slot 1 was the last reference to the slot 0 file");
        assert!(current.is_file());
        assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 2);
    }

    #[test]
    fn imported_slot_generations_can_cross_windows_max_path() {
        let root = tempfile::tempdir().unwrap();
        let (library, mut scores) = databases();
        let paths = profile_paths(&root.path().join("p".repeat(143)));
        let source = root.path().join("a_0.brd");
        let request = ImportBeatorajaReplaysRequest::new(&source);
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        #[cfg(windows)]
        {
            // Also catch a missing prefix on systems with long paths enabled.
            paths.ensure_dirs().unwrap();
            let name = replay_slot_file_name(
                key.chart_sha256,
                key.ln_policy,
                key.double_option,
                key.rule_mode,
                0,
            );
            let staged = stage_slot_file(&paths, &mut journal::Journal::default(), &name).unwrap();
            assert!(matches!(staged.path().components().next(),
                Some(std::path::Component::Prefix(prefix)) if prefix.kind().is_verbatim()));
        }
        for date in [1_700_000_001_i64, 1_700_000_002] {
            let mut replay = replay_value();
            replay["date"] = json!(date);
            fs::write(&source, gzip(replay.to_string().as_bytes())).unwrap();
            let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            assert_eq!(report.imported, 1, "{:?}", report.issues);
            let path = current_slot_path(&scores, &paths, key);
            assert!(path.to_string_lossy().encode_utf16().count() > 260);
            assert_eq!(load_replay(&path).unwrap().played_at, date);
            assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
        }
    }

    #[test]
    fn unchanged_last_input_cancels_a_pending_replacement_across_256_inputs() {
        let root = tempfile::tempdir().unwrap();
        let (library, mut scores) = databases();
        let paths = profile_paths(root.path());
        let request = ImportBeatorajaReplaysRequest::new(root.path());
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let mut last = replay_value();
        last["date"] = json!(1_700_000_789_i64);
        fs::write(root.path().join("z_0.brd"), gzip(last.to_string().as_bytes())).unwrap();
        import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        let original = scores.replay_slot(key, 0).unwrap().unwrap();
        let bytes = replay_bytes();
        fs::write(root.path().join("a_0.brd"), &bytes).unwrap();
        for i in 1..256 {
            fs::write(root.path().join(format!("b{i:03}_1.brd")), &bytes).unwrap();
        }
        for counts in [(1, 255, 1), (0, 1, 256)] {
            let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            assert_eq!(report.scanned, 257);
            assert_eq!((report.imported, report.superseded, report.unchanged), counts);
            assert_eq!(report.replaced, 0);
            assert_eq!(scores.replay_slot(key, 0).unwrap().unwrap(), original);
            assert_eq!(
                load_replay(&current_slot_path(&scores, &paths, key)).unwrap().played_at,
                1_700_000_789
            );
            assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 2);
        }
    }

    #[test]
    fn a_concurrent_midi_import_survives_an_older_conversion_of_the_same_recording() {
        for preexisting in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let paths = profile_paths(root.path());
            paths.ensure_dirs().unwrap();
            crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
            let (library, _) = databases();
            let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
            let mut writer = ScoreDatabase::open(&paths.score_db).unwrap();
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let player = root.path().join("player");
            let source = player.join("replay/a_0.brd");
            fs::create_dir_all(source.parent().unwrap()).unwrap();
            fs::write(&source, replay_bytes()).unwrap();
            let request = ImportBeatorajaReplaysRequest::new(&player);
            if preexisting {
                let mut previous = request.clone();
                previous.device_kind = InputDeviceKind::Controller;
                let config = player.join("config_player.json");
                fs::write(&config, br#"{"hranThresholdBPM":120}"#).unwrap();
                import_beatoraja_replays(&library, &mut writer, &paths, &previous).unwrap();
                fs::write(&config, br#"{"hranThresholdBPM":150}"#).unwrap();
            }
            fs::write(player.join("replay/b_1.brd"), replay_bytes()).unwrap();
            let mut explicit = ImportBeatorajaReplaysRequest::new(&source);
            explicit.device_kind = InputDeviceKind::Midi;
            explicit.replace_device_kind = true;
            let report = import_beatoraja_replays_with_progress(
                &library,
                &mut scores,
                &paths,
                &request,
                |progress| {
                    if progress.done == 1 {
                        let report =
                            import_beatoraja_replays(&library, &mut writer, &paths, &explicit)
                                .unwrap();
                        assert_eq!(report.imported, 1);
                    }
                },
                || false,
            )
            .unwrap();
            let file = load_replay(&current_slot_path(&scores, &paths, key)).unwrap();
            assert_eq!(file.events[0].device_kind, InputDeviceKind::Midi);
            if preexisting {
                assert_eq!(file.h_random_threshold_ms, Some(100));
            }
            assert_eq!(report.imported, 1);
            assert_eq!(report.protected_slot, 1);
            assert_eq!(report.issues[0].path, source);
            let other = scores.replay_slot(key, 1).unwrap().unwrap();
            assert!(paths.root_dir.join(other.replay_path).exists());
            assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 2);
        }
    }

    #[test]
    fn duplicate_slots_cannot_adopt_a_concurrent_save_as_their_starting_state() {
        for middle in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let paths = profile_paths(root.path());
            paths.ensure_dirs().unwrap();
            crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
            let (library, _) = databases();
            let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
            let mut writer = ScoreDatabase::open(&paths.score_db).unwrap();
            let first = root.path().join("a_0.brd");
            let last = root.path().join("z_0.brd");
            fs::write(&first, replay_bytes()).unwrap();
            fs::copy(&first, &last).unwrap();
            if middle {
                fs::copy(&first, root.path().join("m_0.brd")).unwrap();
                let mut other = replay_value();
                other["date"] = json!(1_700_000_789);
                fs::write(&last, gzip(other.to_string().as_bytes())).unwrap();
            }
            let mut request = ImportBeatorajaReplaysRequest::new(root.path());
            request.replace_device_kind = true;
            request.overwrite_protected_slots = true;
            request.device_kind = InputDeviceKind::Controller;
            let mut competing = ImportBeatorajaReplaysRequest::new(&first);
            competing.replace_device_kind = true;
            competing.device_kind =
                if middle { InputDeviceKind::Controller } else { InputDeviceKind::Midi };
            let report = import_beatoraja_replays_with_progress(
                &library,
                &mut scores,
                &paths,
                &request,
                |progress| {
                    if progress.done == 1 {
                        let saved =
                            import_beatoraja_replays(&library, &mut writer, &paths, &competing)
                                .unwrap();
                        assert_eq!(saved.imported, 1);
                    }
                },
                || false,
            )
            .unwrap();
            assert_eq!(report.protected_slot, 1, "{report:?}");
            assert_eq!(report.imported, 0);
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let file = load_replay(&current_slot_path(&scores, &paths, key)).unwrap();
            assert_eq!(file.played_at, 1_700_000_123);
            assert_eq!(file.events[0].device_kind, competing.device_kind);
            assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
        }
    }

    #[test]
    fn cancelled_replacement_checks_the_first_observation_before_reporting_unchanged() {
        for (other_slot, after) in [(false, 1), (false, 2), (true, 1), (true, 3)] {
            let root = tempfile::tempdir().unwrap();
            let paths = profile_paths(root.path());
            paths.ensure_dirs().unwrap();
            crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
            let (library, _) = databases();
            let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
            let mut writer = ScoreDatabase::open(&paths.score_db).unwrap();
            let last = root.path().join("z_0.brd");
            fs::write(&last, replay_bytes()).unwrap();
            let mut single = ImportBeatorajaReplaysRequest::new(&last);
            single.device_kind = InputDeviceKind::Midi;
            single.replace_device_kind = true;
            import_beatoraja_replays(&library, &mut scores, &paths, &single).unwrap();
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let mut original = scores.replay_slot(key, 0).unwrap().unwrap();
            // A second slot keeps the first file readable after a concurrent save.
            original.slot = 3;
            scores.upsert_replay_slot(&original).unwrap();
            let mut different = replay_value();
            different["date"] = json!(1_700_000_789);
            fs::write(root.path().join("a_0.brd"), gzip(different.to_string().as_bytes())).unwrap();
            if other_slot {
                fs::copy(&last, root.path().join("m_1.brd")).unwrap();
            }
            let mut batch = ImportBeatorajaReplaysRequest::new(root.path());
            batch.device_kind = InputDeviceKind::Midi;
            batch.replace_device_kind = true;
            batch.overwrite_protected_slots = true;
            single.device_kind = InputDeviceKind::Controller;
            let report = import_beatoraja_replays_with_progress(
                &library,
                &mut scores,
                &paths,
                &batch,
                |progress| {
                    if progress.done == after {
                        let other =
                            import_beatoraja_replays(&library, &mut writer, &paths, &single)
                                .unwrap();
                        assert_eq!(other.replaced, 1);
                    }
                },
                || false,
            )
            .unwrap();
            assert_eq!(report.protected_slot, 1, "{report:?}");
            assert_eq!(report.issues[0].path, last);
            assert_eq!((report.unchanged, report.superseded), (0, 1));
            assert_eq!(report.imported, usize::from(other_slot));
            let saved = load_replay(&current_slot_path(&scores, &paths, key)).unwrap();
            assert_eq!(saved.events[0].device_kind, InputDeviceKind::Controller);
            assert!(paths.root_dir.join(&original.replay_path).exists());
        }
    }

    #[test]
    fn recovery_covers_an_older_players_local_save_and_interrupted_score_deletion() {
        for local_save in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let paths = profile_paths(root.path());
            paths.ensure_dirs().unwrap();
            crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
            let (library, _) = databases();
            let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
            let source = root.path().join("a_0.brd");
            fs::write(&source, replay_bytes()).unwrap();
            let request = ImportBeatorajaReplaysRequest::new(&source);
            import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let mut slot = scores.replay_slot(key, 0).unwrap().unwrap();
            let old = paths.root_dir.join(&slot.replay_path);
            let saved = paths.replay_dir.join("history.bmzreplay");
            if local_save {
                let mut shared = slot.clone();
                shared.slot = 1;
                scores.upsert_replay_slot(&shared).unwrap();
                fs::copy(&old, &saved).unwrap();
                slot.replay_path = "replay/history.bmzreplay".to_owned();
                slot.source_kind = ScoreSourceKind::Local;
                slot.source_fingerprint.clear();
                slot.source_path.clear();
                // The older player upserts directly without a cleanup journal.
                scores.upsert_replay_slot(&slot).unwrap();
                journal::recover(&scores, &paths).unwrap();
                assert!(old.is_file(), "a second slot still references this recording");
                slot.slot = 1;
                scores.upsert_replay_slot(&slot).unwrap();
            } else {
                // Stop after deleting the rows but before unlinking the files.
                scores
                    .delete_chart_scores(
                        crate::storage::score_db::ChartScoreDeleteScope::CurrentBucket(key),
                    )
                    .unwrap();
            }
            drop(scores);
            assert!(old.is_file());
            let reopened = ScoreDatabase::open(&paths.score_db).unwrap();
            journal::recover(&reopened, &paths).unwrap();
            assert!(!old.exists(), "local_save={local_save}");
            assert_eq!(saved.is_file(), local_save);
            assert_eq!(
                reopened
                    .conn()
                    .query_row("SELECT count(*) FROM retired_slot_imports", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
    }

    #[test]
    fn delayed_legacy_commit_retires_even_the_first_generation_of_a_slot() {
        for preexisting in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let paths = profile_paths(root.path());
            paths.ensure_dirs().unwrap();
            crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
            let (library, _) = databases();
            let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
            let mut writer = ScoreDatabase::open(&paths.score_db).unwrap();
            let source = root.path().join("a_0.brd");
            fs::write(&source, replay_bytes()).unwrap();
            let mut request = ImportBeatorajaReplaysRequest::new(&source);
            if preexisting {
                import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            }
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            assert_eq!(writer.replay_slot(key, 0).unwrap().is_some(), preexisting);
            // The old importer publishes the fixed file before its SQLite batch.
            let name = replay_slot_file_name(
                key.chart_sha256,
                key.ln_policy,
                key.double_option,
                key.rule_mode,
                0,
            );
            let fixed = paths.replay_dir.join(&name);
            let separate = profile_paths(&root.path().join("legacy"));
            let (_, mut old) = databases();
            request.replace_device_kind = true;
            request.device_kind = InputDeviceKind::Midi;
            import_beatoraja_replays(&library, &mut old, &separate, &request).unwrap();
            let mut published = old.replay_slot(key, 0).unwrap().unwrap();
            fs::copy(separate.root_dir.join(&published.replay_path), &fixed).unwrap();
            published.replay_path = format!("replay/{name}");
            request.device_kind = InputDeviceKind::Controller;
            let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            assert_eq!(report.imported, 1);
            let generation = current_slot_path(&scores, &paths, key);
            assert!(generation.is_file() && fixed.is_file());
            writer.upsert_replay_slot(&published).unwrap();
            drop(writer);
            journal::recover(&scores, &paths).unwrap();
            assert_eq!(current_slot_path(&scores, &paths, key), fixed);
            assert_eq!(load_replay(&fixed).unwrap().events[0].device_kind, InputDeviceKind::Midi);
            assert!(
                !generation.exists(),
                "orphan after delayed commit (preexisting={preexisting})"
            );
            assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
        }
    }

    #[test]
    fn a_reused_fixed_name_is_preserved_with_or_without_a_concurrent_import() {
        for concurrent in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let paths = profile_paths(root.path());
            paths.ensure_dirs().unwrap();
            crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
            let (library, _) = databases();
            let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
            let mut writer = ScoreDatabase::open(&paths.score_db).unwrap();
            let source = root.path().join("a_0.brd");
            fs::write(&source, replay_bytes()).unwrap();
            let mut request = ImportBeatorajaReplaysRequest::new(&source);
            import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let mut old = scores.replay_slot(key, 0).unwrap().unwrap();
            let name = replay_slot_file_name(
                key.chart_sha256,
                key.ln_policy,
                key.double_option,
                key.rule_mode,
                0,
            );
            let path = paths.replay_dir.join(&name);
            fs::rename(paths.root_dir.join(&old.replay_path), &path).unwrap();
            old.replay_path = format!("replay/{name}");
            scores.upsert_replay_slot(&old).unwrap();
            request.replace_device_kind = true;
            request.device_kind = InputDeviceKind::Controller;
            let mut other = request.clone();
            other.device_kind = InputDeviceKind::Midi;
            let report = import_beatoraja_replays_with_progress(
                &library,
                &mut scores,
                &paths,
                &request,
                |progress| {
                    if progress.done == 1 {
                        if concurrent {
                            import_beatoraja_replays(&library, &mut writer, &paths, &other)
                                .unwrap();
                            // The first importer still has this database open.
                            assert!(path.exists());
                        }
                        fs::write(&path, b"new recording under the same name").unwrap();
                    }
                },
                || false,
            )
            .unwrap();
            assert_eq!(report.protected_slot, usize::from(concurrent));
            assert_eq!(report.replaced, usize::from(!concurrent));
            drop(writer);
            journal::recover(&scores, &paths).unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"new recording under the same name");
            let current = load_replay(&current_slot_path(&scores, &paths, key)).unwrap();
            let expected =
                if concurrent { InputDeviceKind::Midi } else { InputDeviceKind::Controller };
            assert_eq!(current.events[0].device_kind, expected);
        }
    }

    #[test]
    fn recovery_collects_a_slot_interrupted_before_the_first_write() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, scores) = databases();
        let paths = profile_paths(tmp.path());
        paths.ensure_dirs().unwrap();
        let name = format!("{}-ForceLn-slot0.bmzreplay", "02".repeat(32));
        let mut log = journal::Journal::default();
        let (_, empty) = stage_slot_file(&paths, &mut log, &name).unwrap().keep().unwrap();
        assert_eq!(empty.metadata().unwrap().len(), 0);
        drop(log);
        journal::recover(&scores, &paths).unwrap();
        assert!(!empty.exists());
    }

    #[test]
    fn fixed_name_replaced_during_cleanup_keeps_the_new_recording() {
        for (referenced, replacement) in [(true, b"old"), (false, b"new"), (false, b"old")] {
            let tmp = tempfile::tempdir().unwrap();
            let (library, mut scores) = databases();
            let paths = profile_paths(tmp.path());
            let source = tmp.path().join("a_0.brd");
            fs::write(&source, replay_bytes()).unwrap();
            import_beatoraja_replays(
                &library,
                &mut scores,
                &paths,
                &ImportBeatorajaReplaysRequest::new(&source),
            )
            .unwrap();
            let relative = format!("replay/{}-ForceLn-slot0.bmzreplay", "02".repeat(32));
            let path = paths.root_dir.join(&relative);
            fs::write(&path, b"old").unwrap();
            let mut log = journal::Journal::default();
            log.remember_original(&paths, &relative);
            log.record(&paths, &relative).unwrap();
            drop(log);
            let pending = fs::read_dir(&paths.root_dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|p| p.extension().is_some_and(|ext| ext == "pending"))
                .unwrap();
            let mut file = fs::File::open(pending).unwrap();
            // A writer can replace the name while the reader still holds
            // a handle to the old contents, even with identical bytes.
            let mut replaced = false;
            journal::collect_with(&scores, &paths, &mut file, |original| {
                let hash = journal::legacy_hash(original)?;
                let other = tmp.path().join("new");
                fs::write(&other, replacement)?;
                fs::rename(other, &path)?;
                if referenced {
                    scores.conn().execute("UPDATE replay_slots SET replay_path=?1", [&relative])?;
                }
                replaced = true;
                Ok(hash)
            })
            .unwrap();
            assert!(replaced);
            assert_eq!(fs::read(&path).unwrap(), replacement);
        }
    }

    #[test]
    fn a_legacy_writer_can_publish_before_the_first_slot_read_and_commit_after_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let (library, mut scores) = databases();
        let paths = profile_paths(root.path());
        let source = root.path().join("a_0.brd");
        fs::write(&source, replay_bytes()).unwrap();
        let mut request = ImportBeatorajaReplaysRequest::new(&source);
        request.replace_device_kind = true;
        request.device_kind = InputDeviceKind::Controller;
        import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let mut old = scores.replay_slot(key, 0).unwrap().unwrap();
        let generated = paths.root_dir.join(&old.replay_path);
        let name = replay_slot_file_name(
            key.chart_sha256,
            key.ln_policy,
            key.double_option,
            key.rule_mode,
            0,
        );
        old.replay_path = format!("replay/{name}");
        let fixed = paths.root_dir.join(&old.replay_path);
        fs::rename(generated, &fixed).unwrap();
        scores.upsert_replay_slot(&old).unwrap();

        // Old releases published each fixed name, then committed up to 256 rows at once.
        let mut next = load_replay(&fixed).unwrap();
        for event in &mut next.events {
            event.device_kind = InputDeviceKind::Midi;
        }
        save_replay(&fixed, &next).unwrap();
        let published = fs::read(&fixed).unwrap();
        request.device_kind = InputDeviceKind::Keyboard;
        let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(report.replaced, 1);
        let converted = load_replay(&current_slot_path(&scores, &paths, key)).unwrap();
        assert_eq!(converted.events[0].device_kind, InputDeviceKind::Keyboard);

        old.source_fingerprint = old.source_fingerprint.replace(":controller:", ":midi:");
        scores.upsert_replay_slot(&old).unwrap();
        let committed = current_slot_path(&scores, &paths, key);
        assert_eq!(fs::read(&committed).unwrap(), published);
        assert_eq!(load_replay(&committed).unwrap().events[0].device_kind, InputDeviceKind::Midi);
    }

    #[test]
    fn opening_the_profile_retries_fixed_name_cleanup_deferred_by_the_gui() {
        use crate::bootstrap::profile_tests::ProfileTestDir;
        use crate::bootstrap::{PreparedProfile, StartupScan, bootstrap_with_paths_mode};
        for on_switch in [false, true] {
            let data = ProfileTestDir::new();
            let start = || {
                bootstrap_with_paths_mode(data.paths.clone(), StartupScan::Select, None).unwrap()
            };
            let gui = start();
            let paths = gui.profile_paths.clone();
            let (library, _) = databases();
            let mut worker = ScoreDatabase::open(&paths.score_db).unwrap();
            let source = paths.root_dir.join("a_0.brd");
            fs::write(&source, replay_bytes()).unwrap();
            let mut request = ImportBeatorajaReplaysRequest::new(&source);
            import_beatoraja_replays(&library, &mut worker, &paths, &request).unwrap();
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let old = fixed_slot(&mut worker, &paths, key);
            let fixed = paths.root_dir.join(&old.replay_path);
            assert_eq!(gui.score_db.replay_slot(key, 0).unwrap().as_ref(), Some(&old));
            request.replace_device_kind = true;
            request.device_kind = InputDeviceKind::Midi;
            import_beatoraja_replays(&library, &mut worker, &paths, &request).unwrap();
            drop(worker);
            let current = current_slot_path(&gui.score_db, &paths, key);
            let pending = || {
                fs::read_dir(&paths.root_dir).unwrap().any(|item| {
                    item.unwrap().path().extension().is_some_and(|ext| ext == "pending")
                })
            };
            assert_ne!(current, fixed);
            // Even on startup we must respect the other running instance.
            drop(start());
            assert!(fixed.is_file() && pending());
            drop(gui);
            // The viewer does not run profile housekeeping.
            drop(data.boot());
            assert!(fixed.is_file() && pending());
            if on_switch {
                drop(PreparedProfile::load(&data.paths, "default").unwrap());
            } else {
                drop(start());
            }
            assert!(!fixed.exists() && !pending(), "on_switch={on_switch}");
            assert_eq!(load_replay(&current).unwrap().events[0].device_kind, InputDeviceKind::Midi);
        }
    }

    #[test]
    fn score_deletion_cannot_remove_a_legacy_recording_published_after_preview() {
        use crate::storage::score_db::{ChartScoreDeleteScope, ChartScoreDeletion};
        for (all, republished) in [(false, true), (true, true), (false, false)] {
            let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
            let mut gui = data.boot();
            let paths = &gui.profile_paths;
            let (library, _) = databases();
            let mut writer = ScoreDatabase::open(&paths.score_db).unwrap();
            let source = paths.root_dir.join("a_0.brd");
            fs::write(&source, replay_bytes()).unwrap();
            let request = ImportBeatorajaReplaysRequest::new(&source);
            import_beatoraja_replays(&library, &mut writer, paths, &request).unwrap();
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let mut old = fixed_slot(&mut writer, paths, key);
            let fixed = paths.root_dir.join(&old.replay_path);
            let mut plan = ChartScoreDeletion::preview(paths, key).unwrap();
            if republished {
                let replacement = paths.root_dir.join("replacement");
                fs::copy(&fixed, &replacement).unwrap();
                if all {
                    let mut replay = load_replay(&replacement).unwrap();
                    for event in &mut replay.events {
                        event.device_kind = InputDeviceKind::Midi;
                    }
                    save_replay(&replacement, &replay).unwrap();
                    old.source_fingerprint = old.source_fingerprint.replace(":keyboard:", ":midi:");
                }
                fs::rename(replacement, &fixed).unwrap();
            }
            let before = fs::read(&fixed).unwrap();
            let scope = if all {
                ChartScoreDeleteScope::AllBuckets { chart_sha256: key.chart_sha256 }
            } else {
                ChartScoreDeleteScope::CurrentBucket(key)
            };
            let result = plan.execute(&mut gui.network_db, scope).unwrap().result;
            assert_eq!(result.deleted_replay_slots, 1);
            // The GUI immediately removes every path in this list.
            assert!(result.unreferenced_replay_paths.is_empty());
            drop(plan);
            if republished && all {
                writer.upsert_replay_slot(&old).unwrap();
            }
            drop(writer);
            journal::recover(&gui.score_db, paths).unwrap();
            assert_eq!(fixed.exists(), republished);
            if republished {
                assert_eq!(fs::read(&fixed).unwrap(), before);
            }
        }
    }

    #[test]
    fn score_deletion_retires_a_legacy_local_slot_only_if_the_file_is_unchanged() {
        use crate::storage::score_db::{ChartScoreDeleteScope, ChartScoreDeletion};
        for (rule, republished) in [
            (RuleMode::Beatoraja, false),
            (RuleMode::Beatoraja, true),
            (RuleMode::Dx, false),
            (RuleMode::Dx, true),
        ] {
            let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
            let mut gui = data.boot();
            let paths = &gui.profile_paths;
            let (library, _) = databases();
            let source = paths.root_dir.join("a_0.brd");
            fs::write(&source, replay_bytes()).unwrap();
            let request = ImportBeatorajaReplaysRequest::new(&source);
            import_beatoraja_replays(&library, &mut gui.score_db, paths, &request).unwrap();
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let mut old = gui.score_db.replay_slot(key, 0).unwrap().unwrap();
            let mut replay = load_replay(&paths.root_dir.join(&old.replay_path)).unwrap();
            // Before local slots shared the history file, the manual save
            // copied plain TOML into a reusable name for the selected rule.
            old.source_kind = ScoreSourceKind::Local;
            old.source_path.clear();
            old.source_fingerprint.clear();
            old.rule_mode = rule;
            replay.rule_mode = Some(rule);
            let name =
                replay_slot_file_name(key.chart_sha256, key.ln_policy, key.double_option, rule, 0)
                    .replace(".bmzreplay", ".toml");
            old.replay_path = format!("replay/{name}");
            let fixed = paths.replay_dir.join(name);
            fs::write(&fixed, toml::to_string(&replay).unwrap()).unwrap();
            gui.score_db.upsert_replay_slot(&old).unwrap();
            let mut plan = ChartScoreDeletion::preview(paths, old.score_key()).unwrap();
            if republished {
                let temp = paths.root_dir.join("replacement");
                fs::copy(&fixed, &temp).unwrap();
                fs::rename(temp, &fixed).unwrap();
            }
            let result = plan
                .execute(&mut gui.network_db, ChartScoreDeleteScope::CurrentBucket(old.score_key()))
                .unwrap()
                .result;
            assert!(result.unreferenced_replay_paths.is_empty());
            drop(plan);
            journal::recover(&gui.score_db, paths).unwrap();
            assert!(gui.score_db.replay_slot(old.score_key(), 0).unwrap().is_none());
            assert_eq!(fixed.exists(), republished, "rule={rule:?}");
        }
    }

    #[test]
    fn fixed_name_cleanup_waits_for_a_legacy_connection_even_between_transactions() {
        for (commits, changed_device) in [(false, false), (true, false), (true, true)] {
            let root = tempfile::tempdir().unwrap();
            let paths = profile_paths(root.path());
            paths.ensure_dirs().unwrap();
            crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
            let (library, _) = databases();
            let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
            let source = root.path().join("a_0.brd");
            fs::write(&source, replay_bytes()).unwrap();
            let mut request = ImportBeatorajaReplaysRequest::new(&source);
            import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let mut old = fixed_slot(&mut scores, &paths, key);
            let fixed = paths.root_dir.join(&old.replay_path);
            let mut writer = ScoreDatabase::open(&paths.score_db).unwrap();
            assert_eq!(writer.replay_slot(key, 0).unwrap().as_ref(), Some(&old));
            // A differently compressed BRD can produce identical output.
            // The old writer has no active transaction until its batch is full.
            let staged = root.path().join("replacement");
            if changed_device {
                let mut file = load_replay(&fixed).unwrap();
                for event in &mut file.events {
                    event.device_kind = InputDeviceKind::Controller;
                }
                old.source_fingerprint =
                    old.source_fingerprint.replace(":keyboard:", ":controller:");
                save_replay(&staged, &file).unwrap();
            } else {
                fs::copy(&fixed, &staged).unwrap();
            }
            fs::rename(staged, &fixed).unwrap();
            let published = fs::read(&fixed).unwrap();
            request.replace_device_kind = true;
            request.device_kind = InputDeviceKind::Midi;
            let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            assert_eq!(report.replaced, 1);
            assert_eq!(fs::read(&fixed).unwrap(), published);
            let generation = current_slot_path(&scores, &paths, key);
            assert_ne!(generation, fixed);
            let mode = || scores.conn().pragma_query_one::<String>(None, "locking_mode").unwrap();
            assert_eq!(mode(), "normal");
            journal::recover(&scores, &paths).unwrap();
            assert!(fixed.is_file());
            if commits {
                writer.upsert_replay_slot(&old).unwrap();
            }
            drop(writer);
            journal::recover(&scores, &paths).unwrap();
            assert_eq!(fixed.is_file(), commits);
            assert_eq!(generation.is_file(), !commits, "changed_device={changed_device}");
            assert_eq!(mode(), "normal");
            let other = ScoreDatabase::open(&paths.score_db).unwrap();
            assert!(current_slot_path(&other, &paths, key).is_file());
            assert!(
                !fs::read_dir(&paths.root_dir).unwrap().any(|e| e
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "pending"))
            );
        }
    }

    #[test]
    fn a_legacy_save_of_identical_bytes_waiting_for_the_db_is_not_retired() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, scores) = databases();
        let paths = profile_paths(tmp.path());
        paths.ensure_dirs().unwrap();
        let name = format!("replay/{}-ForceLn-slot0.bmzreplay", "02".repeat(32));
        let path = paths.root_dir.join(&name);
        let mut log = journal::Journal::default();
        fs::write(&path, b"same recording").unwrap();
        log.remember_original(&paths, &name);
        log.record(&paths, &name).unwrap();
        drop(log);
        // An older version publishes the fixed name before its database batch commits.
        let replacement = tmp.path().join("staged");
        fs::copy(&path, &replacement).unwrap();
        fs::rename(replacement, &path).unwrap();
        journal::recover(&scores, &paths).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"same recording");
    }

    #[test]
    fn recovery_finishes_an_interrupted_legacy_retirement_without_clobbering_a_later_save() {
        for (changed, occupied, referenced) in
            [(false, false, false), (true, false, false), (true, true, false), (false, false, true)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let (library, mut scores) = databases();
            let paths = profile_paths(tmp.path());
            paths.ensure_dirs().unwrap();
            if referenced {
                let input = tmp.path().join("a_0.brd");
                fs::write(&input, replay_bytes()).unwrap();
                let request = ImportBeatorajaReplaysRequest::new(&input);
                import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            }
            let name = format!("replay/{}-ForceLn-slot0.bmzreplay", "02".repeat(32));
            let path = paths.root_dir.join(&name);
            fs::write(&path, b"old recording").unwrap();
            let mut log = journal::Journal::default();
            log.remember_original(&paths, &name);
            log.record(&paths, &name).unwrap();
            drop(log);
            let pending = fs::read_dir(&paths.root_dir)
                .unwrap()
                .map(|e| e.unwrap().path())
                .find(|p| p.extension().is_some_and(|ext| ext == "pending"))
                .unwrap();
            let text = fs::read_to_string(&pending).unwrap();
            let id = text.lines().last().unwrap().rsplit('\t').next().unwrap();
            let held = paths.replay_dir.join(format!(".bmz-retired-{id}"));
            // Stop just after moving the fixed name, before the second check.
            fs::rename(&path, &held).unwrap();
            if changed {
                fs::write(&held, b"changed").unwrap();
            }
            if occupied {
                fs::write(&path, b"later save").unwrap();
            }
            if referenced {
                // The original name came back into use while the importer was down.
                scores.conn().execute("UPDATE replay_slots SET replay_path=?1", [&name]).unwrap();
            }
            journal::recover(&scores, &paths).unwrap();
            if occupied {
                assert_eq!(fs::read(&path).unwrap(), b"later save");
                assert_eq!(fs::read(&held).unwrap(), b"changed");
            } else {
                assert!(!held.exists());
                if changed {
                    assert_eq!(fs::read(&path).unwrap(), b"changed");
                } else if referenced {
                    assert_eq!(fs::read(&path).unwrap(), b"old recording");
                } else {
                    assert!(!path.exists());
                }
            }
            assert!(!pending.exists());
        }
    }

    #[test]
    fn recovery_rechecks_the_contents_of_reusable_legacy_slot_names() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, scores) = databases();
        let paths = profile_paths(tmp.path());
        paths.ensure_dirs().unwrap();
        let name = format!("replay/{}-ForceLn-slot0", "02".repeat(32));
        for suffix in ["toml", "bmzreplay"] {
            let relative = format!("{name}.{suffix}");
            let path = paths.root_dir.join(&relative);
            for reused in [true, false] {
                let mut log = journal::Journal::default();
                fs::write(&path, b"original").unwrap();
                log.remember_original(&paths, &relative);
                log.record(&paths, &relative).unwrap();
                drop(log);
                if reused {
                    fs::write(&path, b"new file").unwrap();
                }
                journal::recover(&scores, &paths).unwrap();
                assert_eq!(path.exists(), reused);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn discarded_slot_cleanup_is_retried_after_a_temporary_permission_failure() {
        use std::os::unix::fs::PermissionsExt;
        for db_error in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let (library, mut scores) = databases();
            let paths = profile_paths(tmp.path());
            let first = tmp.path().join("a_0.brd");
            let last = tmp.path().join("z_0.brd");
            fs::write(&last, replay_bytes()).unwrap();
            let request = ImportBeatorajaReplaysRequest::new(&last);
            import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            let mut different = replay_value();
            different["date"] = json!(1_700_100_001);
            fs::write(&first, gzip(different.to_string().as_bytes())).unwrap();
            let source = if db_error {
                scores.conn().execute_batch("PRAGMA query_only=ON").unwrap();
                first.as_path()
            } else {
                tmp.path()
            };
            let permissions = fs::metadata(&paths.replay_dir).unwrap().permissions();
            let result = import_beatoraja_replays_with_progress(
                &library,
                &mut scores,
                &paths,
                &ImportBeatorajaReplaysRequest::new(source),
                |progress| {
                    if progress.done == 1 {
                        fs::set_permissions(&paths.replay_dir, fs::Permissions::from_mode(0o555))
                            .unwrap();
                    }
                },
                || false,
            );
            fs::set_permissions(&paths.replay_dir, permissions).unwrap();
            scores.conn().execute_batch("PRAGMA query_only=OFF").unwrap();
            if db_error {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap().superseded, 1);
            }
            let retry = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            assert_eq!(retry.unchanged, 1);
            assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
        }
    }

    #[test]
    fn reimport_collects_abandoned_slot_files_without_touching_live_or_unrelated_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (library, mut scores) = databases();
        let paths = profile_paths(tmp.path());
        let source = tmp.path().join("a_0.brd");
        fs::write(&source, replay_bytes()).unwrap();
        let request = ImportBeatorajaReplaysRequest::new(&source);
        import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let current = current_slot_path(&scores, &paths, key);
        let name = replay_slot_file_name(
            key.chart_sha256,
            key.ln_policy,
            key.double_option,
            key.rule_mode,
            0,
        );
        // Simulate a hard stop between saving the new generation and committing it.
        let mut log = journal::Journal::default();
        let (_, abandoned) = stage_slot_file(&paths, &mut log, &name).unwrap().keep().unwrap();
        for file in [&current, &abandoned] {
            let name = file.file_name().unwrap().to_str().unwrap();
            log.record(&paths, &format!("replay/{name}")).unwrap();
        }
        fs::write(&abandoned, fs::read(&current).unwrap()).unwrap();
        journal::recover(&scores, &paths).unwrap();
        assert!(abandoned.exists(), "must not collect a running import");
        drop(log);
        let other = paths.replay_dir.join("slot-import-0123456789AB-personal.bmzreplay");
        fs::write(&other, b"mine").unwrap();
        let unrelated = paths.replay_dir.join(format!("slot-import-0123456789AB-{name}"));
        fs::write(&unrelated, b"unrelated").unwrap();
        let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(report.unchanged, 1);
        assert!(current.is_file());
        assert!(unrelated.is_file());
        assert_eq!(fs::read(other).unwrap(), b"mine");
        assert!(!abandoned.exists());
    }

    #[test]
    fn a_local_save_during_conversion_wins_without_overwrite() {
        let root = tempfile::tempdir().unwrap();
        let paths = profile_paths(root.path());
        paths.ensure_dirs().unwrap();
        crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
        let (library, _) = databases();
        let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
        let mut writer = ScoreDatabase::open(&paths.score_db).unwrap();
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let source = root.path().join("a0_0.brd");
        fs::write(&source, replay_bytes()).unwrap();
        let request = ImportBeatorajaReplaysRequest::new(root.path());
        import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        let mut local = scores.replay_slot(key, 0).unwrap().unwrap();
        local.source_kind = ScoreSourceKind::Local;
        local.source_fingerprint.clear();
        local.source_path.clear();
        let mut changed = replay_value();
        for i in 0..8 {
            changed["date"] = json!(1_700_000_456_i64 + i);
            let path = root.path().join(format!("a{i}_0.brd"));
            fs::write(path, gzip(changed.to_string().as_bytes())).unwrap();
        }
        for i in 8..256 {
            fs::write(root.path().join(format!("b{i:03}_1.brd")), replay_bytes()).unwrap();
        }
        fs::write(root.path().join("z_2.brd"), replay_bytes()).unwrap();
        let report = import_beatoraja_replays_with_progress(
            &library,
            &mut scores,
            &paths,
            &request,
            |progress| {
                if progress.done == 256 {
                    writer.upsert_replay_slot(&local).unwrap();
                }
            },
            || false,
        )
        .unwrap();
        assert_eq!(scores.replay_slot(key, 0).unwrap().unwrap(), local);
        assert_eq!(report.protected_slot, 1);
        assert_eq!(report.imported, 2);
        assert_eq!(report.superseded, 254);
        assert_eq!(report.replaced, 0);
        assert_eq!(report.issues[0].path, root.path().join("a7_0.brd"));
        assert!(paths.root_dir.join(&local.replay_path).exists());
        assert!(scores.replay_slot(key, 2).unwrap().is_some());
        assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 3);
    }

    #[test]
    fn reimport_repairs_a_mismatched_fixed_name_even_when_the_fingerprint_matches() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join(format!("{}.brd", "02".repeat(32)));
        let (library, mut scores) = databases();
        let paths = profile_paths(root.path());
        let request = ImportBeatorajaReplaysRequest::new(&source);
        let import = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(&library, scores, &paths, &request).unwrap()
        };
        fs::write(&source, replay_bytes()).unwrap();
        assert_eq!(import(&mut scores).imported, 1);
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let mut slot = scores.replay_slot(key, 0).unwrap().unwrap();
        let generated = paths.root_dir.join(&slot.replay_path);
        let name = replay_slot_file_name(
            key.chart_sha256,
            key.ln_policy,
            key.double_option,
            key.rule_mode,
            0,
        );
        slot.replay_path = format!("replay/{name}");
        let fixed = paths.root_dir.join(&slot.replay_path);
        fs::rename(&generated, &fixed).unwrap();
        scores.upsert_replay_slot(&slot).unwrap();
        assert_eq!(import(&mut scores).unchanged, 1);

        let mut other = load_replay(&fixed).unwrap();
        other.played_at += 1;
        save_replay(&fixed, &other).unwrap();
        assert_eq!(import(&mut scores).replaced, 1);
        let repaired = current_slot_path(&scores, &paths, key);
        assert_eq!(load_replay(&repaired).unwrap().played_at, slot.played_at);
        assert_ne!(repaired, fixed);
        // A different recording may already belong to an older writer
        // whose batch has not committed. Repair the slot, not that file.
        assert_eq!(load_replay(&fixed).unwrap().played_at, other.played_at);
        assert_eq!(import(&mut scores).unchanged, 1);
    }

    #[test]
    fn imports_replay_with_nullable_metrics_and_provenance() {
        let root = temp_root("success");
        let player = root.join("player");
        let replay_dir = player.join("replay");
        fs::create_dir_all(&replay_dir).unwrap();
        fs::write(player.join("config_player.json"), br#"{"hranThresholdBPM":100}"#).unwrap();
        let source = replay_dir.join(format!("{}.brd", "02".repeat(32)));
        fs::write(&source, replay_bytes()).unwrap();
        let (library_db, mut score_db) = databases();
        let paths = profile_paths(&root);

        let report = import_beatoraja_replays(
            &library_db,
            &mut score_db,
            &paths,
            &ImportBeatorajaReplaysRequest::new(&player),
        )
        .unwrap();

        assert_eq!(report.imported, 1);
        assert_eq!(report.unsupported, 0);
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let slot = score_db.replay_slot(key, 0).unwrap().unwrap();
        assert_eq!(slot.source_kind, ScoreSourceKind::Beatoraja);
        assert_eq!(slot.ex_score, None);
        assert_eq!(slot.source_path, source.to_string_lossy());
        assert!(!slot.source_fingerprint.is_empty());
        let replay_path = paths.root_dir.join(slot.replay_path);
        let mut converted = load_replay(&replay_path).unwrap();
        assert_eq!(converted.h_random_threshold_ms, Some(150));
        assert!(converted.input_excludes_start_margin);

        let repeated = import_beatoraja_replays(
            &library_db,
            &mut score_db,
            &paths,
            &ImportBeatorajaReplaysRequest::new(&player),
        )
        .unwrap();
        assert_eq!(repeated.imported, 0);
        assert_eq!(repeated.unchanged, 1);

        let mut legacy_slot = score_db.replay_slot(key, 0).unwrap().unwrap();
        let source_hash = legacy_slot.source_fingerprint.rsplit_once(':').unwrap().1;
        legacy_slot.source_fingerprint = format!("{REPLAY_IMPORT_CONVERSION}:{source_hash}");
        let fixed = replay_slot_file_name(
            key.chart_sha256,
            key.ln_policy,
            key.double_option,
            key.rule_mode,
            0,
        );
        legacy_slot.replay_path = format!("replay/{}", fixed.replace(".bmzreplay", ".toml"));
        let legacy_path = paths.root_dir.join(&legacy_slot.replay_path);
        score_db.upsert_replay_slot(&legacy_slot).unwrap();
        converted.input_excludes_start_margin = false;
        fs::write(&legacy_path, toml::to_string(&converted).unwrap()).unwrap();
        let mut cleanup = journal::Journal::default();
        cleanup.remember_original(&paths, &legacy_slot.replay_path);
        cleanup.record(&paths, &legacy_slot.replay_path).unwrap();
        cleanup.finish(&score_db, &paths);
        assert!(legacy_path.is_file(), "a referenced replay must survive cleanup");
        fs::remove_file(&replay_path).unwrap();
        let refreshed = import_beatoraja_replays(
            &library_db,
            &mut score_db,
            &paths,
            &ImportBeatorajaReplaysRequest::new(&player),
        )
        .unwrap();
        assert_eq!(refreshed.imported, 1);
        assert_eq!(refreshed.replaced, 1);
        assert!(!legacy_path.exists());
        let current =
            |scores: &ScoreDatabase| load_replay(&current_slot_path(scores, &paths, key)).unwrap();
        assert!(current(&score_db).input_excludes_start_margin);

        let mut request = ImportBeatorajaReplaysRequest::new(&player);
        request.device_kind = InputDeviceKind::Controller;
        request.replace_device_kind = true;
        let reimport = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(&library_db, scores, &paths, &request).unwrap()
        };
        assert_eq!(reimport(&mut score_db).replaced, 1);
        let controller = current(&score_db);
        assert!(!controller.events.is_empty());
        assert!(
            controller.events.iter().all(|event| event.device_kind == InputDeviceKind::Controller)
        );
        assert_eq!(reimport(&mut score_db).unchanged, 1);
        fs::write(player.join("config_player.json"), br#"{"hranThresholdBPM":150}"#).unwrap();
        assert_eq!(reimport(&mut score_db).replaced, 1);
        assert_eq!(current(&score_db).h_random_threshold_ms, Some(100));
        assert_eq!(reimport(&mut score_db).unchanged, 1);

        fs::remove_dir_all(root).unwrap();
    }

    fn conditional_import_db(root: &Path) -> (LibraryDatabase, ScoreDatabase, [u8; 32]) {
        let (mut library, scores) = databases();
        let chart_path = root.join("recorded.bme");
        fs::write(&chart_path, "#TITLE Dynamic\n#BPM 120\n#WAV01 a.wav\n#00119:01\n#CONDITIONAL 2\n#WHEN SCORE>=2\n#00311:0101\n#DEFAULT\n#00311:01\n#ENDCONDITIONAL\n").unwrap();
        let imported =
            crate::storage::import::import_chart_file(&mut library, &chart_path, None, Some(1), 0)
                .unwrap();
        let hash = imported.chart.identity.file_sha256;
        (library, scores, hash)
    }

    #[cfg(windows)]
    #[test]
    fn reimport_can_switch_generations_while_the_old_file_is_locked() {
        check_locked_replay(false, true);
        check_locked_replay(true, true);
        check_locked_replay(true, false);
    }

    #[cfg(windows)]
    fn check_locked_replay(legacy: bool, readable: bool) {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let root = tempfile::tempdir().unwrap();
        let source = root.path().join(format!("{}.brd", "02".repeat(32)));
        let (library, mut scores) = databases();
        let paths = profile_paths(root.path());
        let request = ImportBeatorajaReplaysRequest::new(&source);
        let import = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(&library, scores, &paths, &request).unwrap()
        };
        fs::write(&source, replay_bytes()).unwrap();
        let first = import(&mut scores);
        assert_eq!(first.imported, 1, "{first:?}");
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let mut slot = scores.replay_slot(key, 0).unwrap().unwrap();
        if legacy {
            let name = replay_slot_file_name(
                key.chart_sha256,
                key.ln_policy,
                key.double_option,
                key.rule_mode,
                0,
            );
            fs::rename(paths.root_dir.join(&slot.replay_path), paths.replay_dir.join(&name))
                .unwrap();
            slot.replay_path = format!("replay/{name}");
            scores.upsert_replay_slot(&slot).unwrap();
        }
        let path = paths.root_dir.join(&slot.replay_path);
        let bytes = fs::read(&path).unwrap();

        let mut changed = replay_value();
        changed["randomoption"] = json!(4);
        fs::write(&source, gzip(changed.to_string().as_bytes())).unwrap();
        let share = if readable { FILE_SHARE_READ } else { 0 };
        let reader = fs::File::options().read(true).share_mode(share).open(&path).unwrap();
        let report = import(&mut scores);
        assert_eq!((report.unsupported, report.imported, report.replaced), (0, 1, 1), "{report:?}");
        let updated = current_slot_path(&scores, &paths, key);
        assert_ne!(updated, path);
        assert_ne!(fs::read(updated).unwrap(), bytes);
        drop(reader);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(import(&mut scores).unchanged, 1);
        assert_eq!(path.exists(), legacy && !readable);
    }

    #[test]
    fn reimport_upgrades_shuffles_and_branches_once_and_keeps_the_last_good_slot() {
        use crate::screens::play_session::SRandomScheme;
        let tmp = tempfile::tempdir().unwrap();
        let (library, mut scores, hash) = conditional_import_db(tmp.path());
        let hex = crate::storage::common::hash_to_hex(&hash);
        let key = ScoreKey::new(hash, crate::ln_policy::LnScorePolicy::ForceLn);
        let paths = profile_paths(tmp.path());
        let source = tmp.path().join(format!("{hex}.brd"));
        let request = ImportBeatorajaReplaysRequest::new(&source);
        let import = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(&library, scores, &paths, &request).unwrap()
        };
        let write = |option: i64, branches: serde_json::Value| {
            let mut data = replay_value();
            data["sha256"] = json!(hex);
            data["randomoption"] = json!(option);
            data["randomoption2"] = json!(4); // selected in the profile, unused in SP
            data["conditionalBranches"] = branches;
            fs::write(&source, gzip(data.to_string().as_bytes())).unwrap();
        };
        write(2, json!(null));
        let first = import(&mut scores);
        assert_eq!(first.imported, 1, "initial option=2, {first:?}");
        assert!(
            scores
                .replay_slot(key, 0)
                .unwrap()
                .unwrap()
                .source_fingerprint
                .starts_with(REPLAY_IMPORT_CONVERSION)
        );
        for option in [4, 6, 7, 9, 0] {
            write(option, if option == 0 { json!([0]) } else { json!(null) });
            let report = import(&mut scores);
            assert_eq!(report.replaced, 1, "change option={option}, {report:?}");
            let mut slot = scores.replay_slot(key, 0).unwrap().unwrap();
            assert!(slot.source_fingerprint.starts_with(SHUFFLE_BRANCH_IMPORT_CONVERSION));
            let path = paths.root_dir.join(&slot.replay_path);
            let mut old =
                load_replay(&path).unwrap().with_s_random_scheme(SRandomScheme::Legacy40MsV1);
            old.conditional_branches = None;
            save_replay(&path, &old).unwrap();
            slot.source_fingerprint = slot.source_fingerprint.replacen(
                SHUFFLE_BRANCH_IMPORT_CONVERSION,
                REPLAY_IMPORT_CONVERSION,
                1,
            );
            scores.upsert_replay_slot(&slot).unwrap();

            let report = import(&mut scores);
            assert_eq!(report.replaced, 1, "upgrade option={option}, {report:?}");
            let current = load_replay(&current_slot_path(&scores, &paths, key)).unwrap();
            if option == 0 {
                assert_eq!(current.conditional_branches, Some(vec![0]));
            } else {
                assert_eq!(
                    current.effective_s_random_scheme().unwrap(),
                    SRandomScheme::BeatorajaV1
                );
            }
            let report = import(&mut scores);
            assert_eq!(report.unchanged, 1, "repeat option={option}, {report:?}");
        }
        let mut slot = scores.replay_slot(key, 0).unwrap().unwrap();
        let path = paths.root_dir.join(&slot.replay_path);
        let bytes = fs::read(&path).unwrap();
        // An old converter discarded even an explicit empty array. Matching its
        // digest must not skip checking this dynamic chart's one required index.
        write(0, json!([]));
        let digest = load_beatoraja_replay_document_with_fingerprint(&source).unwrap().1;
        slot.source_fingerprint = format!("{REPLAY_IMPORT_CONVERSION}:keyboard:125:{digest}");
        scores.upsert_replay_slot(&slot).unwrap();
        for branches in [json!([]), json!([0, 1]), json!([-1]), json!([2])] {
            write(0, branches);
            let report = import(&mut scores);
            assert_eq!((report.unsupported, report.replaced), (1, 0), "option=0, {report:?}");
            assert_eq!(scores.replay_slot(key, 0).unwrap().unwrap(), slot);
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        slot.source_kind = ScoreSourceKind::Local;
        scores.upsert_replay_slot(&slot).unwrap();
        write(4, json!([1]));
        let report = import(&mut scores);
        assert_eq!(report.protected_slot, 1, "protected option=4, {report:?}");
        assert_eq!(scores.replay_slot(key, 0).unwrap().unwrap(), slot);
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn reimport_refreshes_branch_and_shuffle_history_without_creating_slots() {
        use crate::screens::play_session::SRandomScheme;
        let tmp = tempfile::tempdir().unwrap();
        let (library, mut scores, hash) = conditional_import_db(tmp.path());
        let mut data = replay_value();
        data["sha256"] = json!(crate::storage::common::hash_to_hex(&hash));
        data["randomoption"] = json!(4);
        data["conditionalBranches"] = json!([0]);
        let day = tmp.path().join("replaylog/2026-12/07");
        fs::create_dir_all(&day).unwrap();
        fs::write(day.join("20261207_120000.brd"), gzip(data.to_string().as_bytes())).unwrap();
        let request = ImportBeatorajaReplaysRequest::new(&day);
        let paths = profile_paths(tmp.path());
        let import = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(&library, scores, &paths, &request).unwrap()
        };
        assert_eq!(import(&mut scores).history_imported, 1);
        let dir = history_directory(&paths.replay_dir).join("2026-12/07");
        let path = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        let mut old = load_replay(&path).unwrap().with_s_random_scheme(SRandomScheme::Legacy40MsV1);
        old.conditional_branches = None;
        old.events[0].device_kind = InputDeviceKind::Controller;
        save_replay(&path, &old).unwrap();
        assert_eq!(import(&mut scores).replaced, 1);
        let current = load_replay(&path).unwrap();
        assert_eq!(current.conditional_branches, Some(vec![0]));
        assert_eq!(current.events[0].device_kind, InputDeviceKind::Controller);
        assert_eq!(current.effective_s_random_scheme().unwrap(), SRandomScheme::BeatorajaV1);
        assert_eq!(import(&mut scores).unchanged, 1);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        let key = ScoreKey::new(hash, crate::ln_policy::LnScorePolicy::ForceLn);
        assert!(scores.replay_slot(key, 0).unwrap().is_none());
    }

    #[test]
    fn course_reimport_refreshes_an_affected_stage_once_and_protects_existing_recordings() {
        use crate::screens::play_session::SRandomScheme;
        let tmp = tempfile::tempdir().unwrap();
        let (mut library, mut scores, hash) = conditional_import_db(tmp.path());
        let hashes = [[2; 32], hash];
        let paths = profile_paths(tmp.path());
        let definition = CourseDefinition {
            key: "grade.json#0".to_string(),
            title: "Recorded branches".to_string(),
            kind: CourseKind::Dan,
            entries: hashes
                .iter()
                .map(|hash| CourseEntry {
                    title_hint: String::new(),
                    md5: None,
                    sha256: Some(crate::storage::common::hash_to_hex(hash)),
                    chart_id: None,
                })
                .collect(),
            constraints: CourseConstraints::default(),
            trophies: Vec::new(),
            release: true,
        };
        library.upsert_course("grade.json", &definition, 0, 1).unwrap();
        let stored = library.list_courses().unwrap().pop().unwrap();
        let identity =
            crate::ir::course_payload::course_identity_from_stored(&library, &stored).unwrap();
        let base = beatoraja_course_replay_base_name("", &hashes, &definition);
        let source = tmp.path().join(format!("{base}.brd"));
        let request = ImportBeatorajaReplaysRequest::new(&source);
        let import = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(&library, scores, &paths, &request).unwrap()
        };
        let slot = |scores: &ScoreDatabase| {
            scores
                .course_replay_slot_source(
                    &identity.course_hash,
                    crate::ln_policy::LnScorePolicy::ForceLn,
                    RuleMode::Beatoraja,
                    0,
                )
                .unwrap()
                .unwrap()
        };
        let write = |option, branches: serde_json::Value| {
            let mut second = replay_value();
            second["sha256"] = json!(crate::storage::common::hash_to_hex(&hash));
            second["conditionalBranches"] = branches;
            second["randomoption"] = json!(option);
            fs::write(&source, gzip(json!([replay_value(), second]).to_string().as_bytes()))
                .unwrap();
        };
        for option in [4, 0] {
            write(option, if option == 0 { json!([0]) } else { json!(null) });
            let first = import(&mut scores);
            assert_eq!(first.course_imported, 1, "{:?}", first.issues);
            let row = slot(&scores);
            assert!(row.source_fingerprint.starts_with(SHUFFLE_BRANCH_IMPORT_CONVERSION));
            let stages = scores.list_course_replays(row.course_score_id).unwrap();
            let path = paths.root_dir.join(&stages[1].replay_path);
            let mut old =
                load_replay(&path).unwrap().with_s_random_scheme(SRandomScheme::Legacy40MsV1);
            old.conditional_branches = None;
            save_replay(&path, &old).unwrap();
            scores
                .conn()
                .execute(
                    "UPDATE course_scores SET replay_source_fingerprint = ?1 WHERE id = ?2",
                    rusqlite::params![
                        row.source_fingerprint.replacen(
                            SHUFFLE_BRANCH_IMPORT_CONVERSION,
                            REPLAY_IMPORT_CONVERSION,
                            1
                        ),
                        row.course_score_id
                    ],
                )
                .unwrap();
            let upgraded = import(&mut scores);
            assert_eq!((upgraded.course_imported, upgraded.replaced), (1, 1));
            let id = slot(&scores).course_score_id;
            let stages = scores.list_course_replays(id).unwrap();
            assert_eq!(stages.len(), 2);
            let stage = load_replay(&paths.root_dir.join(&stages[1].replay_path)).unwrap();
            if option == 0 {
                assert_eq!(stage.conditional_branches, Some(vec![0]));
            } else {
                assert_eq!(stage.effective_s_random_scheme().unwrap(), SRandomScheme::BeatorajaV1);
            }
            assert_eq!(import(&mut scores).unchanged, 1);
            assert_eq!(slot(&scores).course_score_id, id);
        }
        let id = slot(&scores).course_score_id;
        let bytes = |db: &ScoreDatabase| {
            db.list_course_replays(id)
                .unwrap()
                .iter()
                .map(|r| fs::read(paths.root_dir.join(&r.replay_path)).unwrap())
                .collect::<Vec<_>>()
        };
        let saved = bytes(&scores);
        write(0, json!([2]));
        assert_eq!(import(&mut scores).unsupported, 1);
        assert_eq!(slot(&scores).course_score_id, id);
        assert_eq!(bytes(&scores), saved);
        scores
            .conn()
            .execute("UPDATE course_scores SET replay_only = 0 WHERE id = ?1", [id])
            .unwrap();
        write(4, json!([0]));
        assert_eq!(import(&mut scores).protected_slot, 1);
        assert_eq!(slot(&scores).course_score_id, id);
        assert_eq!(bytes(&scores), saved);
    }

    #[test]
    fn reimport_refreshes_pre_v9_gauge_settings_once_for_the_same_brd() {
        use crate::storage::replay::RecordedGaugeAutoShift;
        use bmz_core::clear::GaugeType;
        use bmz_gameplay::gauge::GaugeAutoShiftMode;

        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join(format!("{}.brd", "02".repeat(32)));
        let mut data = replay_value();
        data["scoringSettings"] = json!({"gaugeAutoShift": 3, "bottomShiftableGauge": 1});
        fs::write(&source, gzip(data.to_string().as_bytes())).unwrap();
        let (library_db, mut scores) = databases();
        let paths = profile_paths(temp.path());
        let request = ImportBeatorajaReplaysRequest::new(&source);
        let import = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(&library_db, scores, &paths, &request).unwrap()
        };
        assert_eq!(import(&mut scores).imported, 1);

        // Reproduce the v2 import of exactly these bytes with the same device and threshold.
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let mut slot = scores.replay_slot(key, 0).unwrap().unwrap();
        let path = paths.root_dir.join(&slot.replay_path);
        let mut old = load_replay(&path).unwrap();
        old.version = 8;
        old.gauge_auto_shift = None;
        old.bottom_shiftable_gauge = None;
        save_replay(&path, &old).unwrap();
        slot.source_fingerprint =
            slot.source_fingerprint.replacen(SCORING_IMPORT_CONVERSION, "beatoraja-replay-v2", 1);
        scores.upsert_replay_slot(&slot).unwrap();

        assert_eq!(import(&mut scores).replaced, 1);
        let refreshed = load_replay(&current_slot_path(&scores, &paths, key)).unwrap();
        assert_eq!(refreshed.recorded_gauge_type(), Some(GaugeType::Hard));
        assert_eq!(
            refreshed.recorded_gauge_auto_shift(),
            Some(RecordedGaugeAutoShift {
                mode: GaugeAutoShiftMode::BestClear,
                bottom_shiftable_gauge: GaugeType::Easy,
            })
        );
        assert_eq!(import(&mut scores).unchanged, 1);
    }

    #[test]
    fn reimport_restores_scratch_only_assist_once_without_widening_key_windows() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join(format!("{}.brd", "02".repeat(32)));
        let (library, mut scores) = databases();
        let paths = profile_paths(temp.path());
        let request = ImportBeatorajaReplaysRequest::new(&source);
        let import = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(&library, scores, &paths, &request).unwrap()
        };
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let mut data = replay_value();
        data["scoringSettings"] = json!({"customJudge":true, "scratchGood":150});
        fs::write(&source, gzip(data.to_string().as_bytes())).unwrap();
        assert_eq!(import(&mut scores).imported, 1);
        let mut slot = scores.replay_slot(key, 0).unwrap().unwrap();
        let path = paths.root_dir.join(&slot.replay_path);
        let mut old = load_replay(&path).unwrap();
        old.recorded_judge_assist = false;
        save_replay(&path, &old).unwrap();
        slot.source_fingerprint = slot.source_fingerprint.replace(":judge-assist-v1:", ":");
        scores.upsert_replay_slot(&slot).unwrap();
        assert_eq!(import(&mut scores).replaced, 1);
        let current = load_replay(&current_slot_path(&scores, &paths, key)).unwrap().player();
        assert!(current.recorded_judge_assist);
        assert_eq!(current.judge_window_rates.unwrap(), Default::default());
        assert_eq!(import(&mut scores).unchanged, 1);
    }

    #[test]
    fn reimport_upgrades_standard_and_converted_scoring_once_and_preserves_last_good_slot() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join(format!("{}.brd", "02".repeat(32)));
        let (library, mut scores) = databases();
        let paths = profile_paths(temp.path());
        let request = ImportBeatorajaReplaysRequest::new(&source);
        let import = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(&library, scores, &paths, &request).unwrap()
        };
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        for previous in
            [REPLAY_IMPORT_CONVERSION, KEY_MODE_IMPORT_CONVERSION, SCORING_IMPORT_CONVERSION]
        {
            let mut data = replay_value();
            data["primaryScoringRuleId"] = json!("beatoraja");
            data["judgeAlgorithm"] = json!("Score");
            data["scoringSettings"] = json!({"customJudge": true, "keyPerfectGreat": 75});
            if previous == KEY_MODE_IMPORT_CONVERSION {
                data["keyModeConvert"] = json!(1);
                data["sevenToNinePattern"] = json!(6);
                data["sevenToNineType"] = json!(2);
            } else if previous == SCORING_IMPORT_CONVERSION {
                data["chartModifiers"] = json!({"seed": 1, "mineMode": 2});
            }
            fs::write(&source, gzip(data.to_string().as_bytes())).unwrap();
            assert_eq!(import(&mut scores).imported, 1);
            let mut slot = scores.replay_slot(key, 0).unwrap().unwrap();
            let modified = previous == SCORING_IMPORT_CONVERSION;
            let revision =
                if modified { MODIFIERS_IMPORT_CONVERSION } else { SCORING_IMPORT_CONVERSION };
            assert!(slot.source_fingerprint.starts_with(revision));
            let path = paths.root_dir.join(&slot.replay_path);
            let mut old = load_replay(&path).unwrap();
            if modified {
                old.beatoraja_chart_modifiers = None;
                old.version = 9;
            } else {
                old.recorded_beatoraja_rule = false;
                old.judge_algorithm = None;
                old.judge_window_rates = None;
                old.judge_revision = 0;
            }
            save_replay(&path, &old).unwrap();
            let hash = slot.source_fingerprint.rsplit_once(':').unwrap().1;
            slot.source_fingerprint = format!("{previous}:keyboard:125:{hash}");
            scores.upsert_replay_slot(&slot).unwrap();

            assert_eq!(import(&mut scores).replaced, 1);
            let path = current_slot_path(&scores, &paths, key);
            let current = load_replay(&path).unwrap();
            assert_eq!(current.judge_revision, super::super::replay::REPLAY_JUDGE_REVISION);
            assert_eq!(current.seven_to_nine.is_some(), previous == KEY_MODE_IMPORT_CONVERSION);
            assert_eq!(current.beatoraja_chart_modifiers.is_some(), modified);
            assert_eq!(current.player().recorded_rule_mode, Some(RuleMode::Beatoraja));
            assert_eq!(current.player().judge_algorithm, Some(JudgeAlgorithm::Score));
            assert_eq!(current.player().judge_window_rates.unwrap().keys, [75, 100, 100]);
            assert_eq!(import(&mut scores).unchanged, 1);

            let good = fs::read(&path).unwrap();
            let fingerprint = scores.replay_slot(key, 0).unwrap().unwrap().source_fingerprint;
            data["primaryScoringRuleId"] = json!("lr2");
            fs::write(&source, gzip(data.to_string().as_bytes())).unwrap();
            let report = import(&mut scores);
            assert_eq!((report.unsupported, report.imported), (1, 0));
            assert!(report.issues[0].message.contains("primaryScoringRuleId"));
            assert_eq!(fs::read(&path).unwrap(), good);
            assert_eq!(
                scores.replay_slot(key, 0).unwrap().unwrap().source_fingerprint,
                fingerprint
            );
        }
    }

    #[test]
    fn legacy_seven_to_nine_uses_config_only_for_omitted_settings() {
        let root = tempfile::tempdir().unwrap();
        let player = root.path().join("player");
        let replay_dir = player.join("replay");
        fs::create_dir_all(&replay_dir).unwrap();
        let config = player.join("config_player.json");
        fs::write(&config, br#"{"hranThresholdBPM":100,"sevenToNineType":1}"#).unwrap();
        let mut value = replay_value();
        value["sevenToNinePattern"] = json!(5);
        let save = |slot, value: &serde_json::Value| {
            let name = format!("{}_{slot}.brd", "02".repeat(32));
            fs::write(replay_dir.join(name), gzip(value.to_string().as_bytes())).unwrap();
        };
        save(0, &value);
        value["keyModeConvert"] = json!(1);
        value["sevenToNineType"] = json!(0);
        value["sevenToNineHranThresholdBPM"] = json!(180);
        save(1, &value);
        save(2, &replay_value());

        let (library, mut scores) = databases();
        let paths = profile_paths(root.path());
        let import = |scores: &mut ScoreDatabase| {
            import_beatoraja_replays(
                &library,
                scores,
                &paths,
                &ImportBeatorajaReplaysRequest::new(&player),
            )
            .unwrap()
        };
        let read = |scores: &ScoreDatabase, slot| {
            let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let record = scores.replay_slot(key, slot).unwrap().unwrap();
            load_replay(&paths.root_dir.join(record.replay_path)).unwrap().seven_to_nine
        };
        assert_eq!(import(&mut scores).imported, 3);
        let legacy = read(&scores, 0).unwrap();
        assert_eq!((legacy.scratch, legacy.threshold_ms), (SevenToNineType::NoMashing, 150));
        let recorded = read(&scores, 1).unwrap();
        assert_eq!((recorded.scratch, recorded.threshold_ms), (SevenToNineType::Fixed, 84));
        assert!(read(&scores, 2).is_none());
        assert_eq!(import(&mut scores).unchanged, 3);
        fs::write(&config, br#"{"hranThresholdBPM":100,"sevenToNineType":2}"#).unwrap();
        let report = import(&mut scores);
        assert_eq!((report.replaced, report.unchanged), (1, 2));
        assert_eq!(read(&scores, 0).unwrap().scratch, SevenToNineType::Alternation);
        assert_eq!(read(&scores, 1).unwrap(), recorded);
    }

    #[test]
    fn replacement_count_is_independent_of_the_order_of_slot_relocation() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = profile_paths(tmp.path());
        let (library, mut scores) = databases();
        let source = tmp.path().join("z_0.brd");
        fs::write(&source, replay_bytes()).unwrap();
        let request = ImportBeatorajaReplaysRequest::new(&source);
        import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let old = scores.replay_slot(key, 0).unwrap().unwrap();
        let moved = ReplaySlotRecord {
            double_option: DoubleOptionScoreBucket::Battle,
            replay_path: "replay/moved.bmzreplay".into(),
            ..old.clone()
        };
        let other =
            ReplaySlotRecord { replay_path: "replay/other.bmzreplay".into(), ..old.clone() };
        for moved_first in [true, false] {
            scores.conn().execute("DELETE FROM replay_slots", []).unwrap();
            scores.upsert_replay_slot(&old).unwrap();
            let mut batch = [
                ReplaySlotImport {
                    record: moved.clone(),
                    previous: None,
                    obsolete: vec![old.clone()],
                },
                ReplaySlotImport {
                    record: other.clone(),
                    previous: Some(old.clone()),
                    obsolete: Vec::new(),
                },
            ];
            if !moved_first {
                batch.reverse();
            }
            let changes = scores.import_replay_slots(&batch, [], false, |_| Ok(())).unwrap();
            assert_eq!(changes.replaced, 1);
            assert_eq!(changes.superseded, std::slice::from_ref(&old));
            assert_eq!(scores.replay_slot(key, 0).unwrap().unwrap(), other);
            assert_eq!(scores.replay_slot(moved.score_key(), 0).unwrap().unwrap(), moved);
        }
    }

    #[test]
    fn replay_source_comparison_respects_platform_separators_and_file_names() {
        assert!(same_replay_source("replay/./a_0.brd", "replay/a_0.brd"));
        assert!(same_replay_source("./replay/a_0.brd", "replay/a_0.brd"));
        let absolute = std::path::absolute("replay/a_0.brd").unwrap();
        assert!(same_replay_source("./replay/a_0.brd", &absolute.to_string_lossy()));
        assert!(!same_replay_source("replay/z_0.brd", "replay/a_0.brd"));
        assert_eq!(same_replay_source(r"replay\a_0.brd", "replay/a_0.brd"), cfg!(windows));
        assert_eq!(
            same_replay_source(r"\\?\C:\replay\a_0.brd", "C:/replay/a_0.brd"),
            cfg!(windows)
        );
    }

    #[test]
    fn reimport_carries_device_from_a_digest_only_double_mirror_slot() {
        check_double_mirror_repair(false, false);
    }

    #[test]
    fn an_alias_does_not_cancel_a_verified_double_mirror_repair() {
        check_double_mirror_repair(true, false);
    }

    fn legacy_double_mirror_with_alias(
        root: &Path,
        library: &LibraryDatabase,
        scores: &mut ScoreDatabase,
        paths: &ProfilePaths,
    ) -> ReplaySlotRecord {
        let source = root.join("z_0.brd");
        fs::write(&source, replay_bytes()).unwrap();
        let mut request = ImportBeatorajaReplaysRequest::new(&source);
        request.device_kind = InputDeviceKind::Controller;
        import_beatoraja_replays(library, scores, paths, &request).unwrap();
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let mut old = fixed_slot(scores, paths, key);
        let mut value = replay_value();
        value["keyModeConvert"] = json!(2);
        fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
        fs::copy(&source, root.join("a_0.brd")).unwrap();
        old.source_fingerprint =
            load_beatoraja_replay_document_with_fingerprint(&source).unwrap().1;
        scores.upsert_replay_slot(&old).unwrap();
        old
    }

    #[test]
    fn a_fixed_name_republished_after_the_first_alias_is_never_retired() {
        for next_batch in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let paths = profile_paths(root.path());
            let (mut library, mut scores) = databases();
            let old = legacy_double_mirror_with_alias(root.path(), &library, &mut scores, &paths);
            let fixed = paths.root_dir.join(&old.replay_path);
            let replacement = root.path().join("replacement");
            if next_batch {
                // Force a commit between the copy and the original. Even another
                // file with identical bytes must keep its own identity.
                for i in 1..REPLAY_IMPORT_DB_BATCH_SIZE {
                    let bytes = another_chart_replay(&mut library, i);
                    fs::write(root.path().join(format!("b{i:03}_0.brd")), bytes).unwrap();
                }
                fs::copy(&fixed, &replacement).unwrap();
            } else {
                let mut next = load_replay(&fixed).unwrap();
                for event in &mut next.events {
                    event.device_kind = InputDeviceKind::Midi;
                }
                save_replay(&replacement, &next).unwrap();
            }
            let expected = fs::read(&replacement).unwrap();
            let report = import_beatoraja_replays_with_progress(
                &library,
                &mut scores,
                &paths,
                &ImportBeatorajaReplaysRequest::new(root.path()),
                |p| {
                    if p.done == 1 {
                        fs::rename(&replacement, &fixed).unwrap();
                    }
                },
                || false,
            )
            .unwrap();
            assert!(report.issues.is_empty(), "{report:?}");
            assert_eq!(
                report.scanned,
                if next_batch { REPLAY_IMPORT_DB_BATCH_SIZE + 1 } else { 2 }
            );
            assert!(scores.replay_slot(old.score_key(), 0).unwrap().is_none());
            let battle =
                ScoreKey { double_option: DoubleOptionScoreBucket::Battle, ..old.score_key() };
            let saved = load_replay(&current_slot_path(&scores, &paths, battle)).unwrap();
            assert_eq!(saved.events[0].device_kind, InputDeviceKind::Controller);
            assert!(fixed.is_file(), "next_batch={next_batch}");
            assert_eq!(fs::read(&fixed).unwrap(), expected);
        }
    }

    #[test]
    fn reading_a_different_brd_first_still_protects_the_other_buckets_fixed_name() {
        for repair in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let paths = profile_paths(root.path());
            let (library, mut scores) = databases();
            let off = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let mut request = ImportBeatorajaReplaysRequest::new(root.path());
            let old = if repair {
                legacy_double_mirror_with_alias(root.path(), &library, &mut scores, &paths)
            } else {
                let source = root.path().join("z_0.brd");
                fs::write(&source, replay_bytes()).unwrap();
                request.device_kind = InputDeviceKind::Controller;
                import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
                request.device_kind = InputDeviceKind::Midi;
                request.replace_device_kind = true;
                fixed_slot(&mut scores, &paths, off)
            };
            // This different recording consults Off as a possible legacy slot.
            let mut first = replay_value();
            first["keyModeConvert"] = json!(2);
            first["doubleMirrorScratch"] = json!(1);
            first["date"] = json!(1_700_000_124_i64);
            fs::write(root.path().join("a_0.brd"), gzip(first.to_string().as_bytes())).unwrap();
            let fixed = paths.root_dir.join(&old.replay_path);
            let replacement = root.path().join("replacement");
            if repair {
                let mut next = load_replay(&fixed).unwrap();
                for event in &mut next.events {
                    event.device_kind = InputDeviceKind::Midi;
                }
                save_replay(&replacement, &next).unwrap();
            } else {
                fs::copy(&fixed, &replacement).unwrap();
            }
            let expected = fs::read(&replacement).unwrap();
            let report = import_beatoraja_replays_with_progress(
                &library,
                &mut scores,
                &paths,
                &request,
                |progress| {
                    if progress.done == 1 {
                        fs::rename(&replacement, &fixed).unwrap();
                    }
                },
                || false,
            )
            .unwrap();
            assert_eq!((report.scanned, report.imported), (2, 2), "{report:?}");
            let (key, device) = if repair {
                assert!(scores.replay_slot(off, 0).unwrap().is_none());
                (
                    ScoreKey { double_option: DoubleOptionScoreBucket::Battle, ..off },
                    InputDeviceKind::Controller,
                )
            } else {
                (off, InputDeviceKind::Midi)
            };
            let saved = load_replay(&current_slot_path(&scores, &paths, key)).unwrap();
            assert_eq!(saved.events[0].device_kind, device);
            assert_eq!(fs::read(&fixed).unwrap(), expected);
        }
    }

    #[test]
    fn an_alias_cannot_inherit_a_different_plays_device_from_a_fixed_name() {
        let root = tempfile::tempdir().unwrap();
        let paths = profile_paths(root.path());
        let (library, mut scores) = databases();
        let old = legacy_double_mirror_with_alias(root.path(), &library, &mut scores, &paths);
        let fixed = paths.root_dir.join(&old.replay_path);
        let original = fs::read(&fixed).unwrap();
        let mut different = load_replay(&fixed).unwrap();
        different.played_at += 1;
        for event in &mut different.events {
            event.device_kind = InputDeviceKind::Midi;
        }
        save_replay(&fixed, &different).unwrap();
        let import = |scores: &mut ScoreDatabase, name: &str| {
            let request = ImportBeatorajaReplaysRequest::new(root.path().join(name));
            import_beatoraja_replays(&library, scores, &paths, &request).unwrap()
        };
        let battle = ScoreKey { double_option: DoubleOptionScoreBucket::Battle, ..old.score_key() };
        import(&mut scores, "a_0.brd");
        assert!(has_inferred_device(&scores.replay_slot(battle, 0).unwrap().unwrap()));
        import(&mut scores, "z_0.brd");
        assert_eq!(scores.replay_slot(old.score_key(), 0).unwrap().as_ref(), Some(&old));
        assert_eq!(load_replay(&fixed).unwrap().played_at, different.played_at);
        fs::write(&fixed, original).unwrap();
        import(&mut scores, "z_0.brd");
        assert!(scores.replay_slot(old.score_key(), 0).unwrap().is_none());
        let saved = load_replay(&current_slot_path(&scores, &paths, battle)).unwrap();
        assert_eq!(saved.events[0].device_kind, InputDeviceKind::Controller);
    }

    #[test]
    fn resuming_after_an_alias_keeps_the_legacy_device_until_explicitly_replaced() {
        for (explicit, displaced, unavailable) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (false, false, true),
            (true, false, true),
        ] {
            let root = tempfile::tempdir().unwrap();
            let paths = profile_paths(root.path());
            let (library, mut scores) = databases();
            let original = root.path().join("z_0.brd");
            let alias = root.path().join("x_0.brd");
            fs::write(&original, replay_bytes()).unwrap();
            let mut request = ImportBeatorajaReplaysRequest::new(&original);
            request.device_kind = InputDeviceKind::Midi;
            request.replace_device_kind = true;
            import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            let off = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
            let mut old = scores.replay_slot(off, 0).unwrap().unwrap();
            let mut value = replay_value();
            value["keyModeConvert"] = json!(2);
            fs::write(&original, gzip(value.to_string().as_bytes())).unwrap();
            fs::copy(&original, &alias).unwrap();
            if displaced {
                // Another Off recording commits with the alias. After cancellation
                // only the alias still contains the original DOUBLE MIRROR inputs.
                fs::write(root.path().join("y_0.brd"), replay_bytes()).unwrap();
            }
            old.source_fingerprint =
                load_beatoraja_replay_document_with_fingerprint(&original).unwrap().1;
            scores.upsert_replay_slot(&old).unwrap();
            let legacy = paths.root_dir.join(&old.replay_path);
            let offline = root.path().join("offline");
            if unavailable {
                fs::rename(&legacy, &offline).unwrap();
            }
            let automatic = ImportBeatorajaReplaysRequest::new(root.path());
            let stop = std::cell::Cell::new(false);
            let report = import_beatoraja_replays_with_progress(
                &library,
                &mut scores,
                &paths,
                &automatic,
                |p| stop.set(p.done == 1 + usize::from(displaced)),
                || stop.get(),
            )
            .unwrap();
            assert!(
                report.cancelled && report.imported == 1 + usize::from(displaced),
                "{report:?}"
            );
            let remaining = scores.replay_slot(off, 0).unwrap().unwrap();
            assert_eq!(remaining != old, displaced);
            if unavailable {
                // Also try the original BRD while the legacy recording is
                // still offline. Neither path can confirm a device yet.
                let retry = ImportBeatorajaReplaysRequest::new(&original);
                import_beatoraja_replays(&library, &mut scores, &paths, &retry).unwrap();
                assert_eq!(scores.replay_slot(off, 0).unwrap().as_ref(), Some(&old));
                fs::rename(&offline, &legacy).unwrap();
            }
            if explicit {
                let mut keyboard = ImportBeatorajaReplaysRequest::new(&alias);
                keyboard.replace_device_kind = true;
                import_beatoraja_replays(&library, &mut scores, &paths, &keyboard).unwrap();
            }
            import_beatoraja_replays(&library, &mut scores, &paths, &automatic).unwrap();
            assert_eq!(scores.replay_slot(off, 0).unwrap(), displaced.then_some(remaining));
            let key = ScoreKey { double_option: DoubleOptionScoreBucket::Battle, ..off };
            let file = load_replay(&current_slot_path(&scores, &paths, key)).unwrap();
            let expected = if explicit { InputDeviceKind::Keyboard } else { InputDeviceKind::Midi };
            assert_eq!(file.events[0].device_kind, expected);
        }
    }

    #[test]
    fn a_relative_rescan_repairs_an_absolute_double_mirror_source() {
        check_double_mirror_repair(false, true);
    }

    fn check_double_mirror_repair(alias: bool, relative: bool) {
        let root = if relative {
            tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap()
        } else {
            tempfile::tempdir().unwrap()
        };
        let player = root.path().join("player");
        let source = player.join("replay/a_0.brd");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, replay_bytes()).unwrap();
        let (library, mut scores) = databases();
        let paths = profile_paths(root.path());
        let mut request = ImportBeatorajaReplaysRequest::new(&source);
        request.device_kind = InputDeviceKind::Controller;
        import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        let off = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let mut old = scores.replay_slot(off, 0).unwrap().unwrap();

        // Before keyModeConvert was supported this exact BRD landed in Off.
        let mut value = replay_value();
        value["keyModeConvert"] = json!(2);
        fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
        old.source_fingerprint =
            load_beatoraja_replay_document_with_fingerprint(&source).unwrap().1;
        scores.upsert_replay_slot(&old).unwrap();

        if alias {
            fs::copy(&source, player.join("replay/z_0.brd")).unwrap();
        }
        let scan = if relative {
            Path::new(".").join(root.path().file_name().unwrap()).join("player/../player")
        } else {
            player.clone()
        };
        let automatic = ImportBeatorajaReplaysRequest::new(&scan);
        if alias {
            // The correct bucket may also have held a newer, explicit
            // Keyboard setting before another BRD displaced it in this job.
            let mut files = ImportFiles::default();
            let double = ScoreKey { double_option: DoubleOptionScoreBucket::Battle, ..off };
            files.devices.insert(
                (double, 0, old.source_fingerprint.clone()),
                SlotDevice { kind: InputDeviceKind::Keyboard, source: DeviceSource::Current },
            );
            let staged = import_one(
                &library,
                &mut scores,
                &paths,
                &automatic,
                &source,
                load_import_defaults(None).0,
                &[],
                &mut files,
            )
            .unwrap();
            let ImportOneOutcome::Imported(slot) = staged else { panic!("expected a repair") };
            let output =
                load_replay(&paths.root_dir.join(&slot.import.record.replay_path)).unwrap();
            assert_eq!(output.events[0].device_kind, InputDeviceKind::Keyboard);
        }
        let report = import_beatoraja_replays(&library, &mut scores, &paths, &automatic).unwrap();
        assert_eq!(report.imported, 1);
        assert_eq!(report.superseded, usize::from(alias));
        assert!(scores.replay_slot(off, 0).unwrap().is_none());
        assert!(!paths.root_dir.join(&old.replay_path).exists());
        let double = ScoreKey { double_option: DoubleOptionScoreBucket::Battle, ..off };
        let current = scores.replay_slot(double, 0).unwrap().unwrap();
        let replay = load_replay(&paths.root_dir.join(current.replay_path)).unwrap();
        assert_eq!(replay.events[0].device_kind, InputDeviceKind::Controller);

        // A previous partial repair may already have populated the correct
        // bucket. Keep its newer choice and retire only the proven duplicate.
        let mut explicit = ImportBeatorajaReplaysRequest::new(&source);
        explicit.device_kind = InputDeviceKind::Midi;
        explicit.replace_device_kind = true;
        import_beatoraja_replays(&library, &mut scores, &paths, &explicit).unwrap();
        fs::write(paths.root_dir.join(&old.replay_path), b"old recording").unwrap();
        scores.upsert_replay_slot(&old).unwrap();
        import_beatoraja_replays(&library, &mut scores, &paths, &automatic).unwrap();
        assert!(scores.replay_slot(off, 0).unwrap().is_none());
        assert!(!paths.root_dir.join(&old.replay_path).exists());
        let replay = load_replay(&current_slot_path(&scores, &paths, double)).unwrap();
        assert_eq!(replay.events[0].device_kind, InputDeviceKind::Midi);
    }

    #[test]
    fn reimport_relocates_only_an_exact_obsolete_import_after_a_successful_conversion() {
        let root = tempfile::tempdir().unwrap();
        let player = root.path().join("player");
        let replay_dir = player.join("replay");
        fs::create_dir_all(&replay_dir).unwrap();
        let source = replay_dir.join(format!("{}.brd", "02".repeat(32)));
        fs::write(&source, replay_bytes()).unwrap();
        let (library, mut scores) = databases();
        let paths = profile_paths(root.path());
        let mut request = ImportBeatorajaReplaysRequest::new(&player);
        let import = |scores: &mut ScoreDatabase, request: &ImportBeatorajaReplaysRequest| {
            import_beatoraja_replays(&library, scores, &paths, request).unwrap()
        };
        assert_eq!(import(&mut scores, &request).imported, 1);
        let off = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        let double = ScoreKey { double_option: DoubleOptionScoreBucket::Battle, ..off };
        let mut old = scores.replay_slot(off, 0).unwrap().unwrap();
        let off_path = paths.root_dir.join(&old.replay_path);
        let old_bytes = fs::read(&off_path).unwrap();
        let mut value = replay_value();
        value["keyModeConvert"] = json!(2);
        fs::write(&source, gzip(value.to_string().as_bytes())).unwrap();
        let (_, hash) = load_beatoraja_replay_document_with_fingerprint(&source).unwrap();
        old.source_fingerprint = format!("{REPLAY_IMPORT_CONVERSION}:midi:125:{hash}");
        scores.upsert_replay_slot(&old).unwrap();
        let local = ReplaySlotRecord {
            double_option: double.double_option,
            source_kind: ScoreSourceKind::Local,
            replay_path: "replay/local.toml".to_string(),
            ..old.clone()
        };
        scores.upsert_replay_slot(&local).unwrap();
        assert_eq!(import(&mut scores, &request).protected_slot, 1);
        assert_eq!(fs::read(&off_path).unwrap(), old_bytes);
        assert!(scores.replay_slot(off, 0).unwrap().is_some());

        request.overwrite_protected_slots = true;
        assert_eq!(import(&mut scores, &request).replaced, 1);
        assert!(scores.replay_slot(off, 0).unwrap().is_none());
        assert!(!off_path.exists());
        let current = scores.replay_slot(double, 0).unwrap().unwrap();
        let double_path = paths.root_dir.join(current.replay_path);
        assert_eq!(load_replay(&double_path).unwrap().double_option_bucket(), double.double_option);
        assert_eq!(load_replay(&double_path).unwrap().events[0].device_kind, InputDeviceKind::Midi);

        // Same source name with different contents, and BMZ's own slot, stay.
        fs::write(&off_path, &old_bytes).unwrap();
        old.source_fingerprint.push('0');
        scores.upsert_replay_slot(&old).unwrap();
        request.device_kind = InputDeviceKind::Controller;
        request.replace_device_kind = true;
        assert_eq!(import(&mut scores, &request).replaced, 1);
        assert!(scores.replay_slot(off, 0).unwrap().is_some());
        old.source_fingerprint.pop();
        old.source_kind = ScoreSourceKind::Local;
        scores.upsert_replay_slot(&old).unwrap();
        request.device_kind = InputDeviceKind::Keyboard;
        assert_eq!(import(&mut scores, &request).replaced, 1);
        assert_eq!(
            scores.replay_slot(off, 0).unwrap().unwrap().source_kind,
            ScoreSourceKind::Local
        );
        assert_eq!(fs::read(off_path).unwrap(), old_bytes);
        assert_eq!(import(&mut scores, &request).unchanged, 1);
    }

    #[test]
    fn protects_local_slot_unless_overwrite_is_requested() {
        let root = temp_root("conflict");
        let player = root.join("player");
        let replay_dir = player.join("replay");
        fs::create_dir_all(&replay_dir).unwrap();
        fs::write(replay_dir.join(format!("{}.brd", "02".repeat(32))), replay_bytes()).unwrap();
        let (library_db, mut score_db) = databases();
        let paths = profile_paths(&root);
        let key = ScoreKey::new([2; 32], crate::ln_policy::LnScorePolicy::ForceLn);
        score_db
            .upsert_replay_slot(&ReplaySlotRecord {
                chart_sha256: [2; 32],
                ln_policy: crate::ln_policy::LnScorePolicy::ForceLn,
                double_option: crate::select_options::DoubleOptionScoreBucket::Off,
                rule_mode: RuleMode::Beatoraja,
                slot: 0,
                rule: ReplaySlotRule::Always,
                replay_path: "replay/local.toml".to_string(),
                played_at: 1,
                ex_score: Some(100),
                bp: Some(0),
                cb: Some(0),
                max_combo: Some(50),
                clear_rank: Some(5),
                source_kind: ScoreSourceKind::Local,
                source_path: String::new(),
                source_fingerprint: String::new(),
            })
            .unwrap();

        let report = import_beatoraja_replays(
            &library_db,
            &mut score_db,
            &paths,
            &ImportBeatorajaReplaysRequest::new(&player),
        )
        .unwrap();

        assert_eq!(report.protected_slot, 1);
        assert_eq!(report.imported, 0);
        assert_eq!(
            score_db.replay_slot(key, 0).unwrap().unwrap().source_kind,
            ScoreSourceKind::Local
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reports_progress_and_honors_cancellation() {
        let root = temp_root("cancel");
        let player = root.join("player");
        let replay_dir = player.join("replay");
        fs::create_dir_all(&replay_dir).unwrap();
        let hash = "02".repeat(32);
        fs::write(replay_dir.join(format!("{hash}.brd")), replay_bytes()).unwrap();
        fs::write(replay_dir.join(format!("{hash}_1.brd")), replay_bytes()).unwrap();
        let (library_db, mut score_db) = databases();
        let paths = profile_paths(&root);
        let progress = RefCell::new(Vec::new());
        let cancel = Cell::new(false);

        let report = import_beatoraja_replays_with_progress(
            &library_db,
            &mut score_db,
            &paths,
            &ImportBeatorajaReplaysRequest::new(&player),
            |value| {
                progress.borrow_mut().push(value);
                if value.done == 1 {
                    cancel.set(true);
                }
            },
            || cancel.get(),
        )
        .unwrap();

        assert_eq!(report.scanned, 1);
        assert_eq!(report.imported, 1);
        assert!(report.cancelled);
        assert_eq!(
            progress.into_inner(),
            vec![
                ReplayImportProgress { done: 0, total: 2 },
                ReplayImportProgress { done: 1, total: 2 },
            ]
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn classifies_course_and_empty_replays_separately() {
        let root = temp_root("classify");
        let player = root.join("player");
        let replay_dir = player.join("replay");
        fs::create_dir_all(&replay_dir).unwrap();
        let course = json!([replay_value(), replay_value()]);
        fs::write(replay_dir.join("course_07.brd"), gzip(course.to_string().as_bytes())).unwrap();
        let mut empty = replay_value();
        empty["keyinput"] = json!(URL_SAFE.encode(gzip(&[])));
        fs::write(
            replay_dir.join(format!("{}.brd", "02".repeat(32))),
            gzip(empty.to_string().as_bytes()),
        )
        .unwrap();
        let (library_db, mut score_db) = databases();
        let paths = profile_paths(&root);

        let report = import_beatoraja_replays(
            &library_db,
            &mut score_db,
            &paths,
            &ImportBeatorajaReplaysRequest::new(&player),
        )
        .unwrap();

        assert_eq!(report.missing_course, 1);
        assert_eq!(report.empty_input, 1);
        assert_eq!(report.unsupported, 0);
        let details = write_replay_import_details(&root.join("logs"), &player, &report).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&fs::read(details).unwrap()).unwrap();
        assert_eq!(json["report"]["missing_course"], 1);
        assert_eq!(json["report"]["empty_input"], 1);

        fs::remove_dir_all(root).unwrap();
    }

    fn register_grade_course(library_db: &mut LibraryDatabase) {
        let mut second_chart = chart();
        second_chart.identity.file_md5 = [3; 16];
        second_chart.identity.file_sha256 = [3; 32];
        second_chart.metadata.title = "Unplayed Target".to_string();
        second_chart.metadata.kaleid.effective.free_zone = true;
        library_db
            .upsert_chart_import(&ChartImportRecord {
                root_id: None,
                file_path: Path::new("/songs/unplayed.bms"),
                file_size: 1,
                modified_at: 1,
                scanned_at: 1,
                chart: &second_chart,
            })
            .unwrap();
        let definition = CourseDefinition {
            key: "grade.json#0".to_string(),
            title: "Replay Grade".to_string(),
            kind: CourseKind::Dan,
            entries: vec![
                CourseEntry {
                    title_hint: "Import Target".to_string(),
                    md5: None,
                    sha256: Some("02".repeat(32)),
                    chart_id: None,
                },
                CourseEntry {
                    title_hint: "Unplayed Target".to_string(),
                    md5: None,
                    sha256: Some("03".repeat(32)),
                    chart_id: None,
                },
            ],
            constraints: CourseConstraints {
                class: CourseClassConstraint::GradeMirrorAllowed,
                speed: CourseSpeedConstraint::Free,
                judge: CourseJudgeConstraint::NoGood,
                gauge: CourseGaugeConstraint::Lr2,
                ln: CourseLnConstraint::Default,
                source_constraints: vec![
                    "grade_mirror".to_string(),
                    "no_good".to_string(),
                    "gauge_lr2".to_string(),
                ],
            },
            trophies: Vec::new(),
            release: true,
        };
        library_db.upsert_course("grade.json", &definition, 0, 1).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn interrupted_course_stage_write_is_fully_collected_on_retry() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::Command;

        const CHILD: &str = "BMZ_TEST_COURSE_STAGE_WRITE";
        let (mut library, mut scores) = databases();
        register_grade_course(&mut library);
        let name = "C02020202020303030303_0507.brd";
        if std::env::var_os(CHILD).is_some() {
            let paths = profile_paths(&std::env::current_dir().unwrap());
            let request = ImportBeatorajaReplaysRequest::new(name);
            import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
            panic!("expected the OS to interrupt the first stage write");
        }
        let root = tempfile::tempdir().unwrap();
        let paths = profile_paths(root.path());
        let source = root.path().join(name);
        let mut first = replay_value();
        let mut events = Vec::new();
        for i in 1_i64..=2048 {
            events.push(if i % 2 == 1 { 1 } else { 255 });
            events.extend_from_slice(&(i * 1000).to_le_bytes());
        }
        first["keyinput"] = json!(URL_SAFE.encode(gzip(&events)));
        let mut second = replay_value();
        second["sha256"] = json!("03".repeat(32));
        fs::write(&source, gzip(json!([first, second]).to_string().as_bytes())).unwrap();

        // Limit only the child. The journal fits, the compressed stage does
        // not, so SIGXFSZ interrupts write_all without running destructors.
        // Capture both streams in pipes so the child's limit cannot be
        // reached by printing to a redirected test log.
        let child = Command::new("sh")
            .args(["-c", r#"ulimit -c 0 && ulimit -f 1 && exec "$@""#, "sh"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "storage::replay_import::tests::interrupted_course_stage_write_is_fully_collected_on_retry"])
            .env(CHILD, "1")
            .current_dir(root.path())
            .output()
            .unwrap();
        assert_eq!(child.status.signal(), Some(libc::SIGXFSZ), "{child:?}");
        let old = fs::read_dir(&paths.replay_dir).unwrap().next().unwrap().unwrap().path();
        let partial = fs::read_dir(&old).unwrap().next().unwrap().unwrap().path();
        assert_eq!(partial.extension().unwrap(), "bmzreplay");
        assert!(partial.metadata().unwrap().len() > 0);
        let request = ImportBeatorajaReplaysRequest::new(source);
        let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(report.course_imported, 1, "{report:?}");
        assert!(!old.exists(), "the interrupted write must not leave a temporary file");
    }

    #[test]
    fn course_slot_changed_during_conversion_is_reported_as_protected() {
        check_course_slot_change(false);
    }

    #[test]
    fn course_slot_reusing_a_deleted_id_and_source_keeps_its_new_stages() {
        check_course_slot_change(true);
    }

    fn check_course_slot_change(reuse_id: bool) {
        let root = tempfile::tempdir().unwrap();
        let (mut library, _) = databases();
        register_grade_course(&mut library);
        let paths = profile_paths(root.path());
        paths.ensure_dirs().unwrap();
        crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
        let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
        let source = root.path().join("C02020202020303030303_0507.brd");
        let mut second = replay_value();
        second["sha256"] = json!("03".repeat(32));
        fs::write(&source, gzip(json!([replay_value(), second]).to_string().as_bytes())).unwrap();
        let mut request = ImportBeatorajaReplaysRequest::new(source);
        let first = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(first.course_imported, 1);
        request.replace_device_kind = true;
        request.overwrite_protected_slots = true;
        request.device_kind = InputDeviceKind::Controller;

        // WAL readers see the previous slot until the importer has staged
        // its replacement. The pending writer commits before the slot CAS.
        let writer = Connection::open(&paths.score_db).unwrap();
        writer.execute_batch("PRAGMA foreign_keys=ON; BEGIN IMMEDIATE").unwrap();
        let mut replacement = Vec::new();
        if reuse_id {
            // After the last reference to a replay-only attempt goes away,
            // SQLite can reuse its rowid even for a different generation
            // of the very same BRD.
            let stages = scores.list_course_replays(1).unwrap();
            assert!(!stages.is_empty());
            writer
                .execute_batch(
                    "CREATE TEMP TABLE saved AS SELECT * FROM course_scores;
                 CREATE TEMP TABLE charts AS SELECT * FROM course_score_charts;
                 CREATE TEMP TABLE slots AS SELECT * FROM course_replay_slots;
                 DELETE FROM course_scores;
                 UPDATE saved SET id=NULL;
                 INSERT INTO course_scores SELECT * FROM saved;
                 INSERT INTO course_score_charts SELECT * FROM charts;
                 INSERT INTO course_replay_slots SELECT * FROM slots;",
                )
                .unwrap();
            let dir = "replay/course-import-123456789abc";
            fs::create_dir(paths.root_dir.join(dir)).unwrap();
            for mut stage in stages {
                let file = stage.replay_path.rsplit('/').next().unwrap();
                let new = format!("{dir}/{file}");
                fs::copy(paths.root_dir.join(&stage.replay_path), paths.root_dir.join(&new))
                    .unwrap();
                writer.execute(
                    "INSERT INTO course_replays (course_score_id, position, chart_sha256, replay_path)
                     VALUES (1, ?1, ?2, ?3)",
                    rusqlite::params![stage.position, crate::storage::common::hash_to_hex(&stage.chart_sha256), &new],
                ).unwrap();
                stage.replay_path = new;
                replacement.push(stage);
            }
        } else {
            writer.execute("DELETE FROM course_replay_slots", []).unwrap();
        }
        let profile = paths.root_dir.clone();
        let competing = std::thread::spawn(move || {
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while !fs::read_dir(&profile)
                .unwrap()
                .any(|entry| entry.unwrap().path().extension().is_some_and(|ext| ext == "pending"))
            {
                assert!(Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            writer.execute_batch("COMMIT").unwrap();
        });
        let report = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        competing.join().unwrap();
        assert_eq!(report.protected_slot, 1, "{report:?}");
        assert_eq!(report.unsupported, 0);
        assert_eq!(report.imported, 0);
        assert_eq!(report.issues[0].kind, ReplayImportIssueKind::ProtectedSlot);
        if reuse_id {
            assert_eq!(scores.list_course_replays(1).unwrap(), replacement);
            assert!(
                replacement.iter().all(|stage| paths.root_dir.join(&stage.replay_path).is_file())
            );
        }
        assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
    }

    #[test]
    fn recovery_collects_only_the_recorded_stages_of_an_interrupted_course() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, scores) = databases();
        let paths = profile_paths(tmp.path());
        paths.ensure_dirs().unwrap();
        let name = format!("course-{}-ForceLn-slot0-stage1.bmzreplay", "02".repeat(32));
        let mut log = journal::Journal::default();
        for id in ["ABC123", "ABC123abc456"] {
            let dir = format!("replay/course-import-{id}");
            let folder = paths.root_dir.join(&dir);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join(&name), b"partial").unwrap();
            fs::write(folder.join("other"), b"unrelated").unwrap();
            log.record(&paths, &format!("{dir}/{name}")).unwrap();
            log.record(&paths, &format!("{dir}/other")).unwrap();
        }
        let old = format!("replay/{}", name.replace(".bmzreplay", ".toml"));
        fs::write(paths.root_dir.join(&old), b"legacy").unwrap();
        log.remember_original(&paths, &old);
        log.record(&paths, &old).unwrap();
        #[cfg(unix)]
        {
            fs::write(tmp.path().join(&name), b"unrelated").unwrap();
            std::os::unix::fs::symlink(tmp.path(), paths.replay_dir.join("course-import-ABC456"))
                .unwrap();
            log.record(&paths, &format!("replay/course-import-ABC456/{name}")).unwrap();
        }
        drop(log);
        journal::recover(&scores, &paths).unwrap();
        for id in ["ABC123", "ABC123abc456"] {
            let folder = paths.replay_dir.join(format!("course-import-{id}"));
            assert!(!folder.join(&name).exists());
            assert!(folder.join("other").is_file());
        }
        assert!(!paths.root_dir.join(&old).exists());
        #[cfg(unix)]
        assert!(tmp.path().join(&name).is_file());
    }

    #[test]
    #[cfg(unix)]
    fn course_cleanup_retries_locked_stages_on_an_unchanged_import() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let (mut library, mut scores) = databases();
        register_grade_course(&mut library);
        let paths = profile_paths(root.path());
        let source = root.path().join("C02020202020303030303_0507.brd");
        let mut second = replay_value();
        second["sha256"] = json!("03".repeat(32));
        fs::write(&source, gzip(json!([replay_value(), second]).to_string().as_bytes())).unwrap();
        let mut request = ImportBeatorajaReplaysRequest::new(&source);
        let mut import = |request: &ImportBeatorajaReplaysRequest| {
            import_beatoraja_replays(&library, &mut scores, &paths, request).unwrap()
        };
        assert_eq!(import(&request).course_imported, 1);
        let old = fs::read_dir(&paths.replay_dir).unwrap().next().unwrap().unwrap().path();
        let permissions = old.metadata().unwrap().permissions();
        fs::set_permissions(&old, fs::Permissions::from_mode(0o555)).unwrap();
        request.replace_device_kind = true;
        request.device_kind = InputDeviceKind::Controller;
        assert_eq!(import(&request).replaced, 1);
        fs::set_permissions(&old, permissions).unwrap();
        assert_eq!(import(&request).unchanged, 1);
        assert!(!old.exists());
        let live = fs::read_dir(&paths.replay_dir).unwrap().next().unwrap().unwrap().path();
        assert_eq!(fs::read_dir(live).unwrap().count(), 2);
    }

    #[test]
    fn course_device_survives_an_intermediate_recording_of_the_same_slot() {
        check_course_device(false);
    }

    #[test]
    fn a_keyboard_change_invalidates_the_cached_course_device() {
        check_course_device(true);
    }

    fn check_course_device(reset_keyboard: bool) {
        let root = tempfile::tempdir().unwrap();
        let (mut library, _) = databases();
        register_grade_course(&mut library);
        let paths = profile_paths(root.path());
        paths.ensure_dirs().unwrap();
        crate::storage::migration::migrate_score_db(&paths.score_db).unwrap();
        let mut scores = ScoreDatabase::open(&paths.score_db).unwrap();
        let source = root.path().join("C02020202020303030303_0507.brd");
        let mut first = replay_value();
        let mut second = replay_value();
        second["sha256"] = json!("03".repeat(32));
        fs::write(&source, gzip(json!([first, second]).to_string().as_bytes())).unwrap();
        let mut request = ImportBeatorajaReplaysRequest::new(&source);
        request.device_kind = InputDeviceKind::Controller;
        request.replace_device_kind = true;
        let original = import_beatoraja_replays(&library, &mut scores, &paths, &request).unwrap();
        assert_eq!(original.course_imported, 1, "{original:?}");

        first["date"] = json!(1_700_100_001);
        let other = root.path().join("02020202020303030303_0507.brd");
        fs::write(other, gzip(json!([first, second]).to_string().as_bytes())).unwrap();
        let automatic = ImportBeatorajaReplaysRequest::new(root.path());
        let report = import_beatoraja_replays_with_progress(
            &library,
            &mut scores,
            &paths,
            &automatic,
            |progress| {
                if reset_keyboard && progress.done == 1 {
                    let mut writer = ScoreDatabase::open(&paths.score_db).unwrap();
                    request.device_kind = InputDeviceKind::Keyboard;
                    let result =
                        import_beatoraja_replays(&library, &mut writer, &paths, &request).unwrap();
                    assert_eq!(result.course_imported, 1, "{result:?}");
                }
            },
            || false,
        )
        .unwrap();
        assert_eq!(report.course_imported, if reset_keyboard { 1 } else { 2 }, "{report:?}");
        assert_eq!(report.unchanged, usize::from(reset_keyboard));
        let course = replay_course_targets(&library).unwrap().pop().unwrap();
        let row = scores
            .course_replay_slot_source(
                &course.course_hash,
                crate::ln_policy::LnScorePolicy::ForceLn,
                RuleMode::Beatoraja,
                0,
            )
            .unwrap()
            .unwrap();
        assert_eq!(row.source_path, source.to_string_lossy());
        let stages = scores.list_course_replays(row.course_score_id).unwrap();
        assert_eq!(stages.len(), 2);
        let expected =
            if reset_keyboard { InputDeviceKind::Keyboard } else { InputDeviceKind::Controller };
        for stage in stages {
            let file = load_replay(&paths.root_dir.join(stage.replay_path)).unwrap();
            assert_eq!(file.events[0].device_kind, expected);
        }
    }

    #[test]
    fn imports_registered_course_replay_without_creating_score_history() {
        let root = temp_root("course");
        let player = root.join("player");
        let replay_dir = player.join("replay");
        fs::create_dir_all(&replay_dir).unwrap();
        // The filename identifies the complete two-stage course, while the
        // array contains only the first played stage (a failed attempt).
        let source = replay_dir.join("02020202020303030303_0507.brd");
        fs::write(&source, gzip(json!([replay_value()]).to_string().as_bytes())).unwrap();
        let (mut library_db, mut score_db) = databases();
        register_grade_course(&mut library_db);
        let stored = library_db.list_courses().unwrap().pop().unwrap();
        let identity =
            crate::ir::course_payload::course_identity_from_stored(&library_db, &stored).unwrap();
        let paths = profile_paths(&root);

        let report = import_beatoraja_replays(
            &library_db,
            &mut score_db,
            &paths,
            &ImportBeatorajaReplaysRequest::new(&player),
        )
        .unwrap();

        assert_eq!(report.imported, 1);
        assert_eq!(report.course_imported, 1);
        assert_eq!(report.missing_course, 0);
        let source_row = score_db
            .course_replay_slot_source(
                &identity.course_hash,
                crate::ln_policy::LnScorePolicy::ForceLn,
                RuleMode::Beatoraja,
                0,
            )
            .unwrap()
            .unwrap();
        assert!(source_row.replay_only);
        assert_eq!(source_row.source_kind, "Beatoraja");
        assert_eq!(source_row.source_path, source.to_string_lossy());
        assert!(
            score_db
                .best_course_score(
                    &identity.course_hash,
                    crate::ln_policy::LnScorePolicy::ForceLn,
                    RuleMode::Beatoraja,
                )
                .unwrap()
                .is_none()
        );
        assert!(
            score_db
                .list_recent_course_scores_all_contexts(&identity.course_hash, 10, 0)
                .unwrap()
                .is_empty()
        );
        let replays = score_db.list_course_replays(source_row.course_score_id).unwrap();
        assert_eq!(replays.len(), 1);
        let stage = load_replay(&paths.root_dir.join(&replays[0].replay_path)).unwrap();
        assert!(stage.input_excludes_start_margin);
        assert_eq!(stage.judge_window_rates, None);
        assert_eq!(stage.judge_revision, 0);

        let repeated = import_beatoraja_replays(
            &library_db,
            &mut score_db,
            &paths,
            &ImportBeatorajaReplaysRequest::new(&player),
        )
        .unwrap();
        assert_eq!(repeated.imported, 0);
        assert_eq!(repeated.unchanged, 1);

        let old_relative = replays[0].replay_path.replace(".bmzreplay", ".toml");
        let old_path = paths.root_dir.join(&old_relative);
        fs::write(&old_path, toml::to_string(&stage).unwrap()).unwrap();
        fs::remove_file(paths.root_dir.join(&replays[0].replay_path)).unwrap();
        score_db
            .conn()
            .execute(
                "UPDATE course_replays SET replay_path = ?1 WHERE replay_path = ?2",
                rusqlite::params![old_relative, replays[0].replay_path],
            )
            .unwrap();
        let old_bytes = fs::read(&old_path).unwrap();
        let mut first = replay_value();
        first["date"] = json!(1_700_100_000);
        first["keyModeConvert"] = json!(1);
        first["sevenToNinePattern"] = json!(6);
        first["sevenToNineType"] = json!(2);
        first["judgeAlgorithm"] = json!("Duration");
        first["scoringSettings"] =
            json!({"customJudge": true, "keyGreat": 125, "longnoteMargin": 50});
        let mut second = replay_value();
        second["sha256"] = json!("03".repeat(32));
        second["randomoption"] = json!(99);
        let mut replace = |second: &serde_json::Value| {
            fs::write(&source, gzip(json!([first, second]).to_string().as_bytes())).unwrap();
            import_beatoraja_replays(
                &library_db,
                &mut score_db,
                &paths,
                &ImportBeatorajaReplaysRequest::new(&player),
            )
            .unwrap()
        };
        assert_eq!(replace(&second).unsupported, 1);
        assert_eq!(fs::read(&old_path).unwrap(), old_bytes);
        assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
        second["randomoption"] = json!(0);
        second["keyModeConvert"] = json!(3);
        let refused = replace(&second);
        assert_eq!(refused.unsupported, 1);
        assert!(refused.issues[0].message.contains("stage 2"));
        assert!(refused.issues[0].message.contains("independent 1P/2P"));
        assert_eq!(fs::read(&old_path).unwrap(), old_bytes);
        assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
        second["keyModeConvert"] = json!(2);
        second["doubleMirrorScratch"] = json!(1);
        second["primaryScoringRuleId"] = json!("pulsus");
        let refused = replace(&second);
        assert_eq!(refused.unsupported, 1);
        assert!(refused.issues[0].message.contains("stage 2"));
        assert!(refused.issues[0].message.contains("primaryScoringRuleId"));
        assert_eq!(fs::read(&old_path).unwrap(), old_bytes);
        second["primaryScoringRuleId"] = json!("beatoraja");
        second["chartModifiers"] = json!({"seed": 1, "scrollMode": 1});
        let refused = replace(&second);
        assert_eq!((refused.unsupported, refused.replaced), (1, 0));
        assert!(refused.issues[0].message.contains("stage 2"));
        assert!(refused.issues[0].message.contains("chartModifiers"));
        assert_eq!(fs::read(&old_path).unwrap(), old_bytes);
        assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
        second.as_object_mut().unwrap().remove("chartModifiers");
        second["requestedPrimaryScoringRuleId"] = json!("pulsus");
        second["controllerEventKeys"] = json!([0]);
        second["scoringSettings"] = json!({});
        second["config"] = json!({"judgetype": "Lowest"});
        assert_eq!(replace(&second).replaced, 1);
        assert!(!old_path.exists());
        assert!(!old_path.parent().unwrap().exists());
        assert_eq!(fs::read_dir(&paths.replay_dir).unwrap().count(), 1);
        let current = score_db
            .course_replay_slot_source(
                &identity.course_hash,
                crate::ln_policy::LnScorePolicy::ForceLn,
                RuleMode::Beatoraja,
                0,
            )
            .unwrap()
            .unwrap();
        let stages = score_db.list_course_replays(current.course_score_id).unwrap();
        assert!(current.source_fingerprint.starts_with(SCORING_IMPORT_CONVERSION));
        assert_eq!(stages.len(), 2);
        let stage = |i: usize| load_replay(&paths.root_dir.join(&stages[i].replay_path)).unwrap();
        assert_eq!(stage(0).played_at, 1_700_100_000);
        assert_eq!(stage(0).seven_to_nine.unwrap().scratch, SevenToNineType::Alternation);
        assert_eq!(stage(1).double_option_bucket(), DoubleOptionScoreBucket::BattleAutoScratch);
        assert_eq!(stage(0).judge_algorithm, Some(JudgeAlgorithm::Duration));
        assert_eq!(stage(0).judge_window_rates.unwrap().keys, [100, 125, 0]);
        assert_eq!(stage(0).judge_window_rates.unwrap().long_note_margin, 50);
        assert_eq!(stage(1).judge_algorithm, Some(JudgeAlgorithm::Lowest));
        assert_eq!(stage(0).events[0].device_kind, InputDeviceKind::Keyboard);
        assert_eq!(stage(1).events[0].device_kind, InputDeviceKind::Controller);
        assert_eq!(stage(1).judge_window_rates.unwrap().scratch, [100, 100, 0]);
        assert_eq!(stage(1).player().recorded_rule_mode, Some(RuleMode::Beatoraja));

        let previous_dir = paths.root_dir.join(&stages[0].replay_path).parent().unwrap().to_owned();
        let mut request = ImportBeatorajaReplaysRequest::new(&player);
        request.device_kind = InputDeviceKind::Controller;
        request.replace_device_kind = true;
        let report =
            import_beatoraja_replays(&library_db, &mut score_db, &paths, &request).unwrap();
        assert_eq!((report.course_imported, report.replaced), (1, 1));
        assert!(!previous_dir.exists());
        assert_eq!(
            import_beatoraja_replays(&library_db, &mut score_db, &paths, &request)
                .unwrap()
                .unchanged,
            1
        );

        // Legacy courses had one device across all stages and no device in
        // the fingerprint. A lost or broken first stage must not reset it.
        second.as_object_mut().unwrap().remove("controllerEventKeys");
        fs::write(&source, gzip(json!([first, second]).to_string().as_bytes())).unwrap();
        let digest = load_beatoraja_replay_document_with_fingerprint(&source).unwrap().1;
        let automatic = ImportBeatorajaReplaysRequest::new(&player);
        let stages_for = |scores: &ScoreDatabase| {
            let row = scores
                .course_replay_slot_source(
                    &identity.course_hash,
                    crate::ln_policy::LnScorePolicy::ForceLn,
                    RuleMode::Beatoraja,
                    0,
                )
                .unwrap()
                .unwrap();
            (row.course_score_id, scores.list_course_replays(row.course_score_id).unwrap())
        };
        import_beatoraja_replays(&library_db, &mut score_db, &paths, &request).unwrap();
        for prefix in ["", "beatoraja-replay-v1:"] {
            let (id, stages) = stages_for(&score_db);
            score_db
                .conn()
                .execute(
                    "UPDATE course_scores SET replay_source_fingerprint = ?1 WHERE id = ?2",
                    rusqlite::params![format!("{prefix}{digest}"), id],
                )
                .unwrap();
            let first_path = paths.root_dir.join(&stages[0].replay_path);
            if prefix.is_empty() {
                fs::remove_file(first_path).unwrap();
            } else {
                fs::write(first_path, b"damaged").unwrap();
            }
            let restored =
                import_beatoraja_replays(&library_db, &mut score_db, &paths, &automatic).unwrap();
            assert_eq!((restored.course_imported, restored.replaced), (1, 1));
            let (_, stages) = stages_for(&score_db);
            assert_eq!(stages.len(), 2);
            for stage in stages {
                let replay = load_replay(&paths.root_dir.join(stage.replay_path)).unwrap();
                assert_eq!(replay.events[0].device_kind, InputDeviceKind::Controller);
            }
        }

        fs::remove_dir_all(root).unwrap();
    }
}
