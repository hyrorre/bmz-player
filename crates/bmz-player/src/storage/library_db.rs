use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use bmz_chart::import::error::ImportWarning;
use bmz_chart::model::{LongNoteMode, LongNoteStarts, NoteKind, PlayableChart, TimingEventKind};
use bmz_core::key_mode::RuleKeyMode;
use bmz_core::key_mode::{PlayKeyModes, SourceKeyMode};
use bmz_core::lane::Lane;
use bmz_gameplay::gauge::gauge_total_for_source;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::ln_policy::{
    ChartLnCounts, ChartLnProfile, FreeZoneNotes, LnPolicySetting, LnScorePolicy,
};
use crate::paths::normalize_library_path;

pub use super::course_db::{StoredCourse, StoredCourseEntry};
/// Library title and subtitle by chart ID for course entry lists.
pub type ChartTitles = HashMap<i64, (String, String)>;
pub use super::difficulty_table_db::{
    DifficultyTableEntryRecord, DifficultyTableRecord, TableEntryRow,
};

use super::common::{configure_connection, hash_to_hex, hex_to_hash};

mod analysis;
mod analysis_helpers;
mod database_catalog;
mod database_query;
mod database_write;
mod encodings;
mod path_helpers;
mod query_helpers;
mod scope;
mod sources;

pub(super) use encodings::{check_encoding_revision, encoding_revision_matches};
pub(crate) use scope::configured_song_roots;
pub(crate) use scope::{RootScope, scope_key};
pub use sources::{ChartSource, VerifiedChartSource};
pub(crate) use sources::{available_chart_id_for_hash, prime_archive_generations};

use analysis_helpers::*;
use path_helpers::*;
use query_helpers::*;
pub(super) use query_helpers::{ChartImportAnalysis, PreparedChartImport};

pub(crate) fn library_path_key(path: &Path) -> String {
    path_helpers::path_key(path)
}

// v13 re-imports unchanged charts with the extended CJK text detection.
// Version 14 was used by development builds for nanosecond timestamps. Reserve it.
// v15 refreshes cached preview selections and resource warnings after case fallback.
// v16 keeps rank provenance and resolves rank commands in active branch order.
// v17 reads PMS rank and the LR2 DSC mode. Neither can be derived from the cached mode.
pub const CHART_IMPORT_VERSION: i64 = 17;
pub(super) const NANOSECOND_IMPORT_VERSION: i64 = 14;

pub(super) fn metadata_version(version: i64) -> i64 {
    if version == NANOSECOND_IMPORT_VERSION { 13 } else { version }
}
// v7 measures K-weighted loudness and keeps the unweighted sample peak.
// v8 also accounts for source-rate PCM and its playback slices.
pub const CHART_LOUDNESS_ANALYSIS_VERSION: i64 = 8;
const MAX_ANALYSIS_DISTRIBUTION_SECONDS: usize = 10 * 60;

pub struct LibraryDatabase {
    conn: Connection,
}

#[derive(Debug, Clone)]
pub struct ChartImportRecord<'a> {
    pub root_id: Option<i64>,
    pub file_path: &'a Path,
    pub file_size: u64,
    pub modified_at: i64,
    pub scanned_at: i64,
    pub chart: &'a PlayableChart,
}

pub(super) struct ChartImportSource<'a> {
    pub root_id: Option<i64>,
    pub file_path: &'a Path,
    pub file_size: u64,
    pub modified_at: i64,
    pub scanned_at: i64,
    pub preview_file: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartListItem {
    pub chart_id: i64,
    /// Primary file in the same database snapshot as the displayed chart.
    pub source_path: Option<std::sync::Arc<str>>,
    pub md5: [u8; 16],
    pub sha256: [u8; 32],
    pub title: String,
    pub subtitle: String,
    pub artist: String,
    pub subartist: String,
    pub genre: String,
    pub difficulty_name: String,
    pub play_level: String,
    pub mode: String,
    pub total_notes: u32,
    pub initial_bpm: f64,
    pub min_bpm: f64,
    pub max_bpm: f64,
    pub length_ms: i64,
    pub folder_path: String,
    pub stage_file: String,
    pub banner_file: String,
    pub backbmp_file: String,
    pub preview_file: String,
    pub has_document: bool,
    pub has_bga: bool,
    pub has_long_notes: bool,
    pub has_mines: bool,
    pub has_bms_random: bool,
    pub judge_rank: Option<i32>,
    pub judge_rank_kind: Option<bmz_chart::model::JudgeRankKind>,
    pub lr2_rank: Option<i32>,
    pub lr2_dsc: bool,
    /// Effective BMS-scale TOTAL (`model.getTotal()` after BMSON normalization).
    /// Unset BMS charts store `0.0`.
    pub bms_total: f64,
    pub ln_profile: ChartLnProfile,
    pub ln_counts: ChartLnCounts,
    pub kaleid: bmz_chart::kaleid::KaleidProvenance,
}

impl ChartListItem {
    /// Unconverted chart identity. Older rows may have no usable mode hint.
    pub(crate) fn source_key_mode(&self) -> Option<SourceKeyMode> {
        SourceKeyMode::from_str_opt(&self.mode)
    }

    /// The original mode selects the rule and LN policy. Only then does LR2 interpret DSC.
    pub(crate) fn mode_for_rule(
        &self,
        rule: bmz_gameplay::rule::RuleMode,
    ) -> Option<SourceKeyMode> {
        if self.lr2_dsc && rule == bmz_gameplay::rule::RuleMode::Lr2 {
            Some(SourceKeyMode::K9)
        } else {
            self.source_key_mode()
        }
    }

    pub(crate) fn judge_percent(&self, rule: bmz_gameplay::rule::RuleMode) -> i32 {
        let mode =
            PlayKeyModes::native(self.mode_for_rule(rule).unwrap_or(SourceKeyMode::K7)).rule();
        self.judge_percent_for_key_mode(mode, rule)
    }

    pub(crate) fn judge_percent_for_key_mode(
        &self,
        mode: RuleKeyMode,
        rule: bmz_gameplay::rule::RuleMode,
    ) -> i32 {
        use bmz_chart::model::{JudgeRankKind, JudgeRankSpec};
        let spec = if rule == bmz_gameplay::rule::RuleMode::Lr2
            && let Some(value) = self.lr2_rank
        {
            Some(JudgeRankSpec { value, kind: JudgeRankKind::BmsRank })
        } else {
            // Before the first v16 scan the old DB only knows the raw number.
            self.judge_rank.map(|value| JudgeRankSpec {
                value,
                kind: self.judge_rank_kind.unwrap_or(if value >= 5 {
                    JudgeRankKind::BmsonJudgeRank
                } else {
                    JudgeRankKind::BmsRank
                }),
            })
        };
        bmz_gameplay::judge::window::judge_rank_spec_to_percent_optional_for_keymode_and_rule_mode(
            spec, mode, rule,
        )
    }

    pub const fn scored_total_notes(&self, policy: LnScorePolicy) -> u32 {
        self.ln_counts.scored_total_notes(self.total_notes, policy)
    }

    pub fn scored_total_notes_for_setting(&self, setting: LnPolicySetting) -> u32 {
        self.ln_counts.scored_total_notes_for_setting(self.total_notes, setting)
    }

    /// EXスコア率（0〜100）。ノーツ数が0の譜面は0を返す。
    pub fn ex_score_percent(&self, ex_score: u32, policy: LnScorePolicy) -> f64 {
        let notes = self.scored_total_notes(policy);
        if notes == 0 { 0.0 } else { f64::from(ex_score) * 50.0 / f64::from(notes) }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartAnalysis {
    pub normal_notes: u32,
    pub long_notes: u32,
    pub scratch_notes: u32,
    pub long_scratch_notes: u32,
    pub density: f64,
    pub peak_density: f64,
    pub end_density: f64,
    pub total_gauge: f64,
    pub main_bpm: f64,
    pub distribution: Vec<ChartDistributionSecond>,
    pub speed_changes: Vec<ChartSpeedChange>,
    pub lane_notes: Vec<ChartLaneNotes>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartAnalysisSummary {
    pub normal_notes: u32,
    pub long_notes: u32,
    pub scratch_notes: u32,
    pub long_scratch_notes: u32,
    pub density: f64,
    pub peak_density: f64,
    pub end_density: f64,
    pub main_bpm: f64,
}

#[derive(Default)]
pub struct ChartGraphData {
    pub distribution: Vec<ChartDistributionSecond>,
    pub speed_changes: Vec<ChartSpeedChange>,
    pub lane_notes: Vec<ChartLaneNotes>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartNormalizationAnalysis {
    pub loudness_lufs: f32,
    pub short_term_lufs: f32,
    pub sample_peak: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChartDistributionSecond {
    pub scratch_long_heads: u16,
    pub scratch_long_bodies: u16,
    pub scratch_taps: u16,
    pub key_long_heads: u16,
    pub key_long_bodies: u16,
    pub key_taps: u16,
    pub mines: u16,
}

impl ChartDistributionSecond {
    fn playable_notes(self) -> u32 {
        u32::from(self.scratch_long_heads)
            + u32::from(self.scratch_long_bodies)
            + u32::from(self.scratch_taps)
            + u32::from(self.key_long_heads)
            + u32::from(self.key_long_bodies)
            + u32::from(self.key_taps)
    }

    fn is_empty(self) -> bool {
        self.scratch_long_heads == 0
            && self.scratch_long_bodies == 0
            && self.scratch_taps == 0
            && self.key_long_heads == 0
            && self.key_long_bodies == 0
            && self.key_taps == 0
            && self.mines == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChartSpeedChange {
    pub speed: f64,
    pub time_ms: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChartLaneNotes {
    pub lane_index: u8,
    pub normal_notes: u32,
    pub long_notes: u32,
    pub mines: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableEntryListItem {
    pub level: String,
    pub mode: Option<String>,
    pub md5: String,
    pub sha256: String,
    pub title: String,
    pub artist: String,
    pub comment: String,
    pub url: String,
    pub append_url: String,
    pub ipfs: String,
    pub append_ipfs: String,
    pub org_md5: Vec<String>,
    pub chart: Option<ChartListItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedChartFile {
    pub chart_file_id: i64,
    pub path: String,
    pub message: String,
    pub scanned_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChartFileFingerprint {
    pub file_size: u64,
    pub modified_at: i64,
    pub import_version: i64,
}

/// Undiscovered chart paths for pruning, from [`LibraryDatabase::chart_paths_not_discovered`].
/// Pruning removes the rows it deletes, so one index serves every root of a scan.
pub(crate) struct ChartPathIndex {
    rows: Vec<IndexedChartPath>,
}

struct IndexedChartPath {
    id: i64,
    path: String,
    key: String,
}

/// One root's pruning after its discovery completed.
pub(crate) struct PruneRequest<'a> {
    pub(crate) root: &'a Path,
    pub(crate) recursive: bool,
    /// Whether the discovery listed everything in the root's scope, so that a
    /// registration it lacks is gone or outside the scope. Everything may lag.
    pub(crate) omission_proves_absence: bool,
    pub(crate) protected_roots: &'a [crate::config::app_config::PathEntry],
}

#[cfg(test)]
#[path = "library_db/tests.rs"]
mod tests;
