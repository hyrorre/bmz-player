//! Client-side policy for chart-bearing IR requests.

#[cfg(test)]
mod tests;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::chart_source::ChartLocator;
use crate::config::app_config::{PathEntry, SongPathsConfig};
use crate::storage::library_db::{LibraryDatabase, RootScope, scope_key};
use crate::storage::score_db::ScoreDatabase;

#[derive(Debug)]
pub(crate) struct FolderIrDisabled;

impl std::fmt::Display for FolderIrDisabled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("IR communication is disabled for this chart's song folder")
    }
}

impl std::error::Error for FolderIrDisabled {}

/// Source selected for a course entry. Older histories and unplayed replay
/// entries may have only hashes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CourseIrChart {
    pub source: Option<PathBuf>,
    pub sha256: Option<String>,
    pub md5: Option<String>,
}

impl From<&bmz_core::course::CourseEntry> for CourseIrChart {
    fn from(entry: &bmz_core::course::CourseEntry) -> Self {
        Self { source: None, sha256: entry.sha256.clone(), md5: entry.md5.clone() }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct PlayIrPrivacy {
    pub course: Vec<CourseIrChart>,
    pub source: Option<PathBuf>,
    pub disabled: bool,
}

#[derive(Default)]
pub(crate) struct FolderPrivacy {
    blocked: Vec<RootScope>,
    key: String,
}

#[derive(Deserialize)]
struct PrivacyConfig {
    songs: SongPathsConfig,
}

struct CachedPolicy {
    config: String,
    roots: Arc<[PathEntry]>,
}

fn policy_cache() -> &'static Mutex<HashMap<PathBuf, CachedPolicy>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedPolicy>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

fn data_dir(profile_root: &Path) -> Option<&Path> {
    let profiles = profile_root.parent()?;
    (profiles.file_name()? == "profiles").then(|| profiles.parent()).flatten()
}

impl FolderPrivacy {
    pub(crate) fn new(roots: &[PathEntry]) -> Self {
        let mut blocked = Vec::new();
        let mut keys = Vec::new();
        for root in roots.iter().filter(|root| root.disable_ir && !root.path.is_empty()) {
            let path = container_path(Path::new(&root.path));
            let absolute = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
            keys.push(path_key(&absolute));
            blocked.push(RootScope::new(keys.last().expect("root key"), true));
            if let Some(canonical) = canonical_existing_prefix(&absolute) {
                keys.push(path_key(&canonical));
                blocked.push(RootScope::new(keys.last().expect("root key"), true));
            }
        }
        keys.sort_unstable();
        keys.dedup();
        Self { blocked, key: keys.join("\0") }
    }

    /// Read the atomically saved app settings so GUI workers and separate CLI
    /// processes observe the same policy. Reuse the parsed config until the file changes.
    pub(crate) fn load(profile_root: &Path) -> Result<Arc<Self>> {
        let roots = Self::saved_roots(profile_root)?;
        // Resolve root aliases at outbound operations. A junction can be
        // retargeted or a drive connected without any edit to config.toml.
        Ok(Arc::new(Self::new(&roots)))
    }

    pub(crate) fn saved_roots(profile_root: &Path) -> Result<Arc<[PathEntry]>> {
        let Some(data) = data_dir(profile_root) else {
            // Standalone profiles supplied by internal callers have no app config.
            return Ok(Arc::default());
        };
        let path = data.join("config.toml");
        let config = std::fs::read_to_string(&path)
            .with_context(|| format!("read IR folder settings from {}", path.display()))?;
        let roots = {
            let mut cache = policy_cache().lock().unwrap_or_else(|error| error.into_inner());
            if let Some(cached) = cache.get(&path).filter(|cached| cached.config == config) {
                Arc::clone(&cached.roots)
            } else {
                let settings: PrivacyConfig = toml::from_str(&config)?;
                let roots: Arc<[PathEntry]> =
                    settings.songs.roots.into_iter().filter(|root| root.disable_ir).collect();
                cache.insert(path, CachedPolicy { config, roots: Arc::clone(&roots) });
                roots
            }
        };
        Ok(roots)
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.blocked.is_empty()
    }

    pub(crate) fn blocks_path(&self, path: &Path) -> bool {
        if self.is_empty() {
            return false;
        }
        let path = container_path(path);
        let absolute = std::path::absolute(&path).unwrap_or(path);
        let contains = |path: &Path| {
            let key = path_key(path);
            self.blocked.iter().any(|root| root.contains_key(&key))
        };
        contains(&absolute)
            || canonical_existing_prefix(&absolute).is_some_and(|path| contains(&path))
    }

    /// Hash-only requests use every registered location, including stale and
    /// disabled scan roots. A known, still-present play source takes precedence.
    pub(crate) fn blocks_chart(
        &self,
        library: &LibraryDatabase,
        source: Option<&Path>,
        sha256: Option<&str>,
        md5: Option<&str>,
    ) -> Result<bool> {
        if self.is_empty() {
            return Ok(false);
        }
        if let Some(source) = source {
            if self.blocks_path(source) {
                return Ok(true);
            }
            if container_path(source).is_file() {
                return Ok(false);
            }
        }
        Ok(library.ir_chart_paths(sha256, md5)?.iter().any(|path| self.blocks_path(path)))
    }

    pub(crate) fn blocks_course(
        &self,
        library: &LibraryDatabase,
        entries: &[CourseIrChart],
    ) -> Result<bool> {
        if self.is_empty() {
            return Ok(false);
        }
        for entry in entries {
            if self.blocks_chart(
                library,
                entry.source.as_deref(),
                entry.sha256.as_deref(),
                entry.md5.as_deref(),
            )? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn blocks_history(
        &self,
        scores: &ScoreDatabase,
        library: &LibraryDatabase,
        id: i64,
        sha256: &str,
    ) -> Result<bool> {
        let privacy = scores.play_ir_privacy(id)?;
        Ok(privacy.disabled
            || self.blocks_chart(library, privacy.source.as_deref(), Some(sha256), None)?
            || self.blocks_course(library, &privacy.course)?)
    }
}

pub(crate) struct JobPrivacyCheck {
    roots: Arc<[PathEntry]>,
    policy: FolderPrivacy,
    scores: Option<ScoreDatabase>,
    library: Option<LibraryDatabase>,
}

impl JobPrivacyCheck {
    pub(crate) fn load(profile_root: &Path, score_db_path: &Path) -> Result<Self> {
        let roots = FolderPrivacy::saved_roots(profile_root)?;
        let policy = FolderPrivacy::new(&roots);
        let scores = score_db_path
            .try_exists()?
            .then(|| ScoreDatabase::open_ir_read_only(score_db_path))
            .transpose()?;
        let library = open_library(profile_root, &policy)?;
        Ok(Self { roots, policy, scores, library })
    }

    pub(crate) fn reconsider_holds(
        profile_root: &Path,
        score_db_path: &Path,
        network: &mut crate::storage::network_db::NetworkDatabase,
    ) -> Result<()> {
        let privacy = Self::load(profile_root, score_db_path)?;
        network.refresh_ir_folder_holds(privacy.policy_key())?;
        let mut after = 0;
        loop {
            let jobs = network.ir_folder_held_jobs_after(after)?;
            if jobs.is_empty() {
                return Ok(());
            }
            for job in jobs {
                after = job.id;
                if !privacy.blocks(&job)? {
                    network.release_ir_folder_hold(job.id)?;
                }
            }
        }
    }

    pub(crate) fn settings_current(&self, profile_root: &Path) -> Result<bool> {
        Ok(FolderPrivacy::saved_roots(profile_root)? == self.roots)
    }

    pub(crate) fn policy_key(&self) -> &str {
        self.policy.key()
    }

    pub(super) fn blocks(
        &self,
        job: &crate::storage::network_db::IrScoreJobRecord,
    ) -> Result<bool> {
        use crate::storage::network_db::IrJobKind;
        if job.kind == IrJobKind::Course {
            return self.blocks_course_job(job);
        }
        let play = self
            .scores
            .as_ref()
            .map(|scores| scores.play_ir_privacy(job.local_score_id))
            .transpose()?
            .unwrap_or_default();
        if play.disabled {
            return Ok(true);
        }
        let Some(library) = &self.library else {
            return Ok(false);
        };
        let sha256 = if job.chart_sha256 == [0; 32] {
            self.scores
                .as_ref()
                .map(|scores| scores.chart_sha256_for_history(job.local_score_id))
                .transpose()?
                .flatten()
        } else {
            Some(crate::storage::common::hash_to_hex(&job.chart_sha256))
        };
        if sha256.is_none() && play.source.is_none() {
            return Ok(true);
        }
        Ok(self.policy.blocks_chart(library, play.source.as_deref(), sha256.as_deref(), None)?
            || self.policy.blocks_course(library, &play.course)?)
    }

    fn blocks_course_job(
        &self,
        job: &crate::storage::network_db::IrScoreJobRecord,
    ) -> Result<bool> {
        let (disabled, charts) = self
            .scores
            .as_ref()
            .map(|scores| scores.course_ir_privacy(job.local_score_id))
            .transpose()?
            .unwrap_or_default();
        if disabled {
            return Ok(true);
        }
        let Some(library) = &self.library else {
            return Ok(false);
        };
        if !charts.is_empty() {
            return self.policy.blocks_course(library, &charts);
        }
        let payload: serde_json::Value =
            serde_json::from_str(&job.payload_json).unwrap_or_default();
        let payload_hashes = payload
            .pointer("/course/charts")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str);
        let entries = payload
            .pointer("/result/entries")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["sha256"].as_str());
        let stages = payload.get("stages").and_then(serde_json::Value::as_array);
        let mut identified = false;
        for hash in payload_hashes.chain(entries) {
            identified = true;
            if self.policy.blocks_chart(library, None, Some(hash), None)? {
                return Ok(true);
            }
        }
        for stage in stages.into_iter().flatten() {
            identified = true;
            if self.policy.blocks_chart(
                library,
                None,
                stage["chart_sha256"].as_str(),
                stage["chart_md5"].as_str(),
            )? {
                return Ok(true);
            }
        }
        Ok(!identified)
    }

    pub(crate) fn hold_if_blocked(
        &self,
        network: &mut crate::storage::network_db::NetworkDatabase,
        job: &crate::storage::network_db::IrScoreJobRecord,
        claimed_at: i64,
    ) -> Result<bool> {
        let blocked = self.blocks(job)?;
        if blocked {
            network.refresh_ir_folder_holds(self.policy_key())?;
            network.hold_ir_folder_job(job, claimed_at, self.policy_key())?;
        }
        Ok(blocked)
    }
}

pub(crate) fn hold_job_if_blocked(
    network: &mut crate::storage::network_db::NetworkDatabase,
    profile_root: &Path,
    score_db_path: &Path,
    job: &crate::storage::network_db::IrScoreJobRecord,
    claimed_at: i64,
) -> Result<bool> {
    JobPrivacyCheck::load(profile_root, score_db_path)?.hold_if_blocked(network, job, claimed_at)
}

/// A completed score can retain its pending replay across temporary local
/// errors. The replay worker checks again before making any IR request.
pub(crate) fn may_queue_replay(
    profile_root: &Path,
    score_db_path: &Path,
    job: &crate::storage::network_db::IrScoreJobRecord,
) -> bool {
    !JobPrivacyCheck::load(profile_root, score_db_path)
        .and_then(|privacy| privacy.blocks(job))
        .unwrap_or(false)
}

pub(crate) fn check_job(
    profile_root: &Path,
    score_db_path: &Path,
    job: &crate::storage::network_db::IrScoreJobRecord,
) -> Result<()> {
    let privacy = JobPrivacyCheck::load(profile_root, score_db_path)?;
    if privacy.blocks(job)? || !privacy.settings_current(profile_root)? {
        return Err(FolderIrDisabled.into());
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(crate) enum RequestPrivacy {
    Chart {
        profile_root: PathBuf,
        local_score_id: Option<i64>,
        sha256: Option<String>,
        md5: Option<String>,
    },
    Course {
        profile_root: PathBuf,
        library_course_id: Option<i64>,
        local_course_score_id: Option<i64>,
    },
    Job {
        profile_root: PathBuf,
        score_db_path: PathBuf,
        job: Box<crate::storage::network_db::IrScoreJobRecord>,
    },
}

impl RequestPrivacy {
    pub(crate) fn check(&self) -> Result<()> {
        match self {
            Self::Chart { profile_root, local_score_id, sha256, md5 } => {
                if let Some(id) = local_score_id.filter(|id| *id > 0) {
                    let scores = ScoreDatabase::open_ir_read_only(&profile_root.join("score.db"))?;
                    let play = scores.play_ir_privacy(id)?;
                    let history_hash = match sha256 {
                        Some(_) => None,
                        None => scores.chart_sha256_for_history(id)?,
                    };
                    let sha256 = sha256.as_deref().or(history_hash.as_deref());
                    return check_play_chart(profile_root, &play, sha256, md5.as_deref());
                }
                check_chart(profile_root, None, sha256.as_deref(), md5.as_deref())
            }
            Self::Course { profile_root, library_course_id, local_course_score_id } => {
                check_course(profile_root, *library_course_id, *local_course_score_id)
            }
            Self::Job { profile_root, score_db_path, job } => {
                check_job(profile_root, score_db_path, job)
            }
        }
    }
}

pub(crate) fn check_course(
    profile_root: &Path,
    library_course_id: Option<i64>,
    local_course_score_id: Option<i64>,
) -> Result<()> {
    let policy = FolderPrivacy::load(profile_root)?;
    let history = local_course_score_id
        .filter(|id| *id > 0)
        .map(|id| {
            ScoreDatabase::open_ir_read_only(&profile_root.join("score.db"))?.course_ir_privacy(id)
        })
        .transpose()?;
    if history.as_ref().is_some_and(|(disabled, _)| *disabled) {
        return Err(FolderIrDisabled.into());
    }
    let Some(library) = open_library(profile_root, &policy)? else {
        return Ok(());
    };
    let charts = if let Some((_, charts)) = history.filter(|(_, charts)| !charts.is_empty()) {
        charts
    } else if let Some(id) = library_course_id
        && let Some(course) = library.course_by_id(id)?
    {
        course.definition.entries.iter().map(CourseIrChart::from).collect()
    } else {
        return Err(FolderIrDisabled.into());
    };
    if policy.blocks_course(&library, &charts)? {
        return Err(FolderIrDisabled.into());
    }
    Ok(())
}

pub(crate) fn check_play(profile_root: &Path, privacy: &PlayIrPrivacy, sha256: &str) -> Result<()> {
    check_play_chart(profile_root, privacy, Some(sha256), None)
}

fn check_play_chart(
    profile_root: &Path,
    privacy: &PlayIrPrivacy,
    sha256: Option<&str>,
    md5: Option<&str>,
) -> Result<()> {
    if privacy.disabled {
        return Err(FolderIrDisabled.into());
    }
    let policy = FolderPrivacy::load(profile_root)?;
    if let Some(library) = open_library(profile_root, &policy)?
        && (policy.blocks_chart(&library, privacy.source.as_deref(), sha256, md5)?
            || policy.blocks_course(&library, &privacy.course)?)
    {
        return Err(FolderIrDisabled.into());
    }
    Ok(())
}

pub(crate) fn check_chart(
    profile_root: &Path,
    source: Option<&Path>,
    sha256: Option<&str>,
    md5: Option<&str>,
) -> Result<()> {
    let policy = FolderPrivacy::load(profile_root)?;
    if source.is_some_and(|source| policy.blocks_path(source)) {
        return Err(FolderIrDisabled.into());
    }
    if let Some(library) = open_library(profile_root, &policy)?
        && policy.blocks_chart(&library, source, sha256, md5)?
    {
        return Err(FolderIrDisabled.into());
    }
    Ok(())
}

/// A remote score ID alone does not identify the chart for the folder policy.
pub(crate) fn check_remote_score(
    paths: &crate::paths::ProfilePaths,
    provider: Option<&str>,
    account: &str,
    remote_id: &str,
) -> Result<()> {
    let policy = FolderPrivacy::load(&paths.root_dir)?;
    let Some(library) = open_library(&paths.root_dir, &policy)? else {
        return Ok(());
    };
    let provider = provider.ok_or(FolderIrDisabled)?;
    let network = crate::storage::network_db::NetworkDatabase::open(&paths.network_db)?;
    let ids = network.local_score_ids_for_remote_score(provider, account, remote_id)?;
    if ids.is_empty() {
        return Err(FolderIrDisabled.into());
    }
    let scores = ScoreDatabase::open_ir_read_only(&paths.score_db)?;
    for id in ids {
        let hash = scores.chart_sha256_for_history(id)?.ok_or(FolderIrDisabled)?;
        if policy.blocks_history(&scores, &library, id, &hash)? {
            return Err(FolderIrDisabled.into());
        }
    }
    Ok(())
}

pub(crate) fn open_library(
    profile_root: &Path,
    policy: &FolderPrivacy,
) -> Result<Option<LibraryDatabase>> {
    if policy.is_empty() {
        return Ok(None);
    }
    let data = data_dir(profile_root).context("missing IR library directory")?;
    Ok(Some(LibraryDatabase::open_read_only(&data.join("library.db"))?))
}

fn container_path(path: &Path) -> PathBuf {
    ChartLocator::parse(path)
        .map(|locator| locator.container_path().to_owned())
        .unwrap_or_else(|_| path.to_owned())
}

fn path_key(path: &Path) -> String {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if normalized.file_name().is_some() => {
                normalized.pop();
            }
            Component::ParentDir if normalized.has_root() => {}
            _ => normalized.push(component),
        }
    }
    scope_key(&normalized.to_string_lossy())
}

/// Preserve lexical protection for missing files and resolve symlinks in an existing
/// parent directory even when the chart or archive itself was moved or deleted.
fn canonical_existing_prefix(path: &Path) -> Option<PathBuf> {
    let mut suffix = Vec::new();
    for ancestor in path.ancestors() {
        if let Ok(mut resolved) = ancestor.canonicalize() {
            resolved.extend(suffix.into_iter().rev());
            return Some(resolved);
        }
        // Preserve `..` until after resolving the existing prefix. A symlink's
        // target can have a different parent than the symlink itself.
        suffix.push(ancestor.components().next_back()?);
    }
    None
}
