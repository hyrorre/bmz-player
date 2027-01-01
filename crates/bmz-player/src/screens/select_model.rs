use crate::config::profile_config::ScoreModes;
use std::collections::{HashMap, HashSet, VecDeque};

use anyhow::Result;
use bmz_core::course::{CourseDefinition, CourseKind, CourseLnConstraint};
use bmz_core::lane::KeyMode;
use bmz_gameplay::rule::RuleMode;
use bmz_render::scene::{SelectRowKind, SelectSameFolderDifficulty};

use crate::i18n::{AppLocale, FluentArgs, Localizer};
use crate::ln_policy::{
    ChartLnProfile, LnPolicySetting, LnScorePolicy, course_score_ln_policy, score_ln_policy,
};
use crate::screens::settings_model::{AppConfigSelectRow, ConfigSelectRow, KeyBindingSelectRow};
use crate::song_download::ChartDownloadMetadata;
use crate::storage::collection_db::{CollectionDatabase, FavoriteChartRecord, FavoriteSongRecord};
use crate::storage::common::hash_to_hex;
use crate::storage::library_db::{
    ChartAnalysisSummary, ChartListItem, DifficultyTableEntryRecord, LibraryDatabase,
    TableEntryListItem,
};
use crate::storage::score_db::ScoreKey;
use crate::storage::score_db::{BestScoreSummary, ReplaySlotSummary, ScoreDatabase};
mod enrichment;
mod favorites;
mod folder;
mod paths;
mod root;
mod search;
mod table;
mod virtual_folder;

use enrichment::*;
use paths::*;
use table::*;

pub use enrichment::{
    lr2_clear_option_history, same_folder_difficulties, select_folder_summary,
    select_folder_summary_for_rule_mode,
};
pub use favorites::{
    SelectCollectionCache, apply_collection_flags, favorite_song_representatives_for_folder,
    load_select_items_for_favorite_charts, load_select_items_for_favorite_song,
    load_select_items_for_favorite_songs,
};
pub use folder::{
    load_select_items_in_folder, load_select_items_in_folder_for_rule_mode,
    load_select_items_in_folder_for_rule_mode_with_filters,
    load_select_items_in_folder_for_rule_mode_with_table_order, reachable_chart_folders,
};
pub use paths::{
    COURSE_CONTENTS_PATH_PREFIX, COURSE_ROOT_PATH, FAVORITE_CHART_PATH, FAVORITE_ROOT_PATH,
    FAVORITE_SONG_DETAIL_PREFIX, FAVORITE_SONG_PATH, MAX_SEARCH_HISTORY, SAME_FOLDER_PATH_PREFIX,
    SEARCH_PATH_PREFIX, TABLE_LEVEL_SEPARATOR, TABLE_ROOT_PATH, TablePath, course_contents_path,
    favorite_song_detail_path, parse_course_contents_path, parse_favorite_song_detail_path,
    parse_same_folder_path, parse_search_query, parse_table_path, same_folder_path,
    search_history_folder_items, search_history_folder_items_for_locale,
    song_scan_path_from_context, table_source_url_from_context,
};
pub(crate) use paths::{chart_is_in_active_song_roots, search_folder_name};
pub use root::{
    favorite_root_item, favorite_root_items, random_mix_item, random_select_items_from_items,
    root_folder_items,
};
pub use search::{
    load_select_items_for_search, load_select_items_for_search_for_rule_mode,
    load_select_items_for_search_for_rule_mode_with_filters,
    load_select_items_for_search_for_rule_mode_with_table_order,
};
pub use table::{
    RANDOM_MIX_COURSE_SOURCE, course_root_item, fallback_table_name,
    load_select_items_for_course_contents, load_select_items_for_courses,
    load_select_items_in_table, load_select_items_in_table_for_rule_mode,
    load_select_items_in_table_level, load_select_items_in_table_level_for_rule_mode,
    new_course_item_for_locale, table_folder_items, table_folder_items_for_active_sources,
    table_level_breadcrumb, table_level_folder_items,
};
pub use virtual_folder::{
    VIRTUAL_FOLDER_CONFIG_FILE, VIRTUAL_FOLDER_PATH_PREFIX, VirtualFolderCatalog,
    load_select_items_in_virtual_folder, virtual_folder_breadcrumb, virtual_folder_root_items,
    virtual_folder_summary,
};

pub(crate) fn course_ln_fallback(
    constraint: CourseLnConstraint,
) -> Option<bmz_chart::model::LongNoteMode> {
    match constraint {
        CourseLnConstraint::Default => None,
        CourseLnConstraint::Ln => Some(bmz_chart::model::LongNoteMode::Ln),
        CourseLnConstraint::Cn => Some(bmz_chart::model::LongNoteMode::Cn),
        CourseLnConstraint::Hcn => Some(bmz_chart::model::LongNoteMode::Hcn),
    }
}

/// Scores and partial replays need metadata for every stage, including unplayed
/// stages outside active roots. The chart query deduplicates repeated entries.
pub(crate) fn course_source_mode(
    definition: &CourseDefinition,
    chart_by_id: &HashMap<i64, &ChartListItem>,
) -> Option<bmz_core::key_mode::SourceKeyMode> {
    let mut modes =
        definition.entries.iter().map(|entry| chart_by_id.get(&entry.chart_id?)?.source_key_mode());
    let first = modes.next()??;
    modes.all(|mode| mode == Some(first)).then_some(first)
}

pub fn normalized_course_ln_policy_for_charts(
    setting: LnPolicySetting,
    constraint: CourseLnConstraint,
    charts: &[ChartListItem],
) -> LnScorePolicy {
    crate::ln_policy::course_score_ln_policy_for_profiles(
        setting,
        course_ln_fallback(constraint),
        charts.iter().map(|chart| chart.ln_profile),
    )
}

pub fn normalized_course_ln_policy_for_definition(
    library_db: &LibraryDatabase,
    definition: &CourseDefinition,
    setting: LnPolicySetting,
) -> Result<LnScorePolicy> {
    let mut chart_ids = Vec::with_capacity(definition.entries.len());
    for entry in &definition.entries {
        let Some(chart_id) = entry.chart_id else {
            return Err(anyhow::anyhow!("course has an unresolved chart entry"));
        };
        chart_ids.push(chart_id);
    }
    let expected_ids: HashSet<i64> = chart_ids.iter().copied().collect();
    let charts = library_db.list_charts_by_ids(&chart_ids)?;
    if charts.len() != expected_ids.len() {
        return Err(anyhow::anyhow!(
            "course chart profile count mismatch: expected {}, found {}",
            expected_ids.len(),
            charts.len(),
        ));
    }
    Ok(normalized_course_ln_policy_for_charts(setting, definition.constraints.ln, &charts))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DifficultyTableText {
    pub table_name: String,
    /// Symbol-free level from the selected table entry, not merged memberships.
    pub level: String,
    pub table_level: String,
    pub table_full: String,
}

impl DifficultyTableText {
    pub fn from_parts(table_name: String, table_symbol: &str, level: &str) -> Self {
        let table_level = table_level_label(table_symbol, level);
        let table_full = format!("{table_level}{table_name}");
        Self { table_name, level: level.to_string(), table_level, table_full }
    }

    pub fn from_entry(entry: &DifficultyTableEntryRecord) -> Self {
        Self::from_parts(entry.table_name.clone(), &entry.table_symbol, &entry.level)
    }

    pub fn is_table_song(&self) -> bool {
        !self.table_name.is_empty()
    }

    pub fn as_tuple(&self) -> (String, String, String) {
        (self.table_name.clone(), self.table_level.clone(), self.table_full.clone())
    }
}

/// Resolves beatoraja TEXT_TABLE1/2/3 information for a chart.
///
/// TEXT_TABLE1 is the table name, TEXT_TABLE2 is symbol+level, and TEXT_TABLE3
/// is TEXT_TABLE2 + TEXT_TABLE1, matching PlayerResource#getTableFullname().
/// MD5 has priority; SHA-256 is used only when no MD5 table row is found.
pub fn difficulty_table_text_for_chart(
    library_db: &LibraryDatabase,
    chart: &ChartListItem,
    source_order: &[String],
    source_hint: Option<&str>,
) -> Result<DifficultyTableText> {
    difficulty_table_text_for_chart_with_active_sources(
        library_db,
        chart,
        source_order,
        source_hint,
        None,
    )
}

pub fn difficulty_table_text_for_chart_with_active_sources(
    library_db: &LibraryDatabase,
    chart: &ChartListItem,
    source_order: &[String],
    source_hint: Option<&str>,
    active_source_urls: Option<&[String]>,
) -> Result<DifficultyTableText> {
    let md5_hex = hash_to_hex(&chart.md5);
    let mut md5_entries = library_db.list_difficulty_table_entries_by_md5s(&[md5_hex.as_str()])?;
    retain_active_table_entries(&mut md5_entries, active_source_urls);
    if !md5_entries.is_empty() {
        return Ok(choose_difficulty_table_text(md5_entries, source_order, source_hint));
    }

    let sha256_hex = hash_to_hex(&chart.sha256);
    let mut sha256_entries =
        library_db.list_difficulty_table_entries_by_sha256s(&[sha256_hex.as_str()])?;
    retain_active_table_entries(&mut sha256_entries, active_source_urls);
    Ok(choose_difficulty_table_text(sha256_entries, source_order, source_hint))
}

/// The library layout selects the profile settings and slot before the
/// replay restores its own #RANDOM branch, which can have a different layout.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct ReplaySlotSelection {
    pub source_mode: KeyMode,
    pub key: ScoreKey,
}

impl ReplaySlotSelection {
    pub(crate) fn for_chart(
        chart: &ChartListItem,
        profile: &crate::config::profile_config::ProfileConfig,
        double_option: crate::select_options::DoubleOption,
    ) -> Self {
        let source = chart.source_key_mode().unwrap_or(bmz_core::key_mode::SourceKeyMode::K7);
        let settings = profile.source_options_for(source);
        let mode = chart.mode_for_rule(settings.rule_mode).unwrap_or(source);
        Self {
            source_mode: source.raw(),
            key: ScoreKey::with_options(
                chart.sha256,
                score_ln_policy(settings.ln_mode_policy, chart.ln_profile),
                double_option.normalize_for_key_mode(mode).score_bucket(),
                settings.rule_mode,
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SelectChartRow {
    pub chart: Option<ChartListItem>,
    pub table_mode: Option<String>,
    pub chart_analysis: Option<ChartAnalysisSummary>,
    /// beatoraja `SongData.hasDocument()` compatible same-folder `.txt` presence.
    pub has_document: bool,
    pub fallback_title: String,
    pub fallback_artist: String,
    pub entry_sha256: Option<[u8; 32]>,
    pub download_metadata: ChartDownloadMetadata,
    pub best_score: Option<BestScoreSummary>,
    /// Most recent saved attempt, independent of the best-score timestamp.
    pub last_played_at: Option<i64>,
    /// Earliest chart registration time for LR2's new-title animation.
    pub lr2_added_at: Option<i64>,
    pub replay_slots: [bool; 4],
    pub favorite_chart: bool,
    pub favorite_song: bool,
    pub table_level: String,
    pub table_text: DifficultyTableText,
}

impl SelectChartRow {
    pub fn display_title(&self) -> &str {
        self.chart
            .as_ref()
            .map(|chart| chart.title.as_str())
            .filter(|title| !title.is_empty())
            .unwrap_or(self.fallback_title.as_str())
    }

    pub fn display_artist(&self) -> &str {
        self.chart
            .as_ref()
            .map(|chart| chart.artist.as_str())
            .filter(|artist| !artist.is_empty())
            .unwrap_or(self.fallback_artist.as_str())
    }

    pub fn in_library(&self) -> bool {
        self.chart.is_some()
    }

    pub fn score_sha256(&self) -> Option<[u8; 32]> {
        self.chart.as_ref().map(|chart| chart.sha256).or(self.entry_sha256)
    }

    pub(crate) fn score_key(
        &self,
        ln_policy: LnPolicySetting,
        rule_mode: impl Into<ScoreModes> + Copy,
    ) -> Option<ScoreKey> {
        if let Some(chart) = &self.chart {
            return Some(score_key_for_chart(chart, ln_policy, rule_mode));
        }
        self.entry_sha256.map(|sha256| score_key_for_missing_chart(sha256, rule_mode))
    }

    pub fn score_md5(&self) -> Option<[u8; 16]> {
        self.chart.as_ref().map(|chart| chart.md5).or_else(|| {
            let md5 = self.download_metadata.md5.trim();
            (!md5.is_empty()).then(|| crate::storage::common::hex_to_hash::<16>(md5).ok()).flatten()
        })
    }

    pub fn acquisition_metadata(&self) -> ChartDownloadMetadata {
        let mut metadata = self.download_metadata.clone();
        if let Some(hash) = self.score_sha256() {
            metadata.sha256 = hash_to_hex(&hash);
        }
        if let Some(hash) = self.score_md5() {
            metadata.md5 = hash_to_hex(&hash);
        }
        metadata
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SelectCourseRow {
    pub course_id: i64,
    /// Canonical IR course hash. None while any course entry is unresolved.
    pub course_hash: Option<String>,
    /// rianIR/beatoraja connector互換のremote course hash。
    pub rian_course_hash_v1: Option<String>,
    /// BMS-IR/LR2互換の長いcourse key。
    pub bms_ir_course_key: Option<String>,
    /// Course-wide score policy normalized from every resolved chart profile.
    pub ln_policy: LnScorePolicy,
    pub title: String,
    pub kind: CourseKind,
    pub constraints: bmz_core::course::CourseConstraints,
    /// Common source mode from complete metadata. Editing also requires active files.
    pub common_key_mode: Option<KeyMode>,
    /// A course hash can be known even if a stage's key mode is missing locally.
    pub may_have_battle_stage: bool,
    /// Total number of entries in the course.
    pub entry_count: usize,
    /// Number of entries with an active file registration in the local library.
    pub resolved_count: usize,
    /// Total notes across all resolved entries.
    pub total_notes: u32,
    /// Sum of length in milliseconds across resolved entries.
    pub total_length_ms: i64,
    /// Minimum / maximum BPM among resolved entries.
    pub min_bpm: f64,
    pub max_bpm: f64,
    /// Difficulty band derived from constraints (e.g. "DAN" / "COURSE").
    pub category_label: String,
    /// Trophy names defined for this course (e.g. ["silvermedal", "goldmedal"]).
    pub trophy_names: Vec<String>,
    /// Entries inside the course, used by the preview panel.
    pub entry_previews: Vec<CourseEntryPreview>,
    /// Best persisted course score, if any.  Populated from the
    /// `course_scores` table; `None` when the course has never been played
    /// successfully or when the lookup failed.
    pub best_score: Option<crate::storage::score_db::CourseBestScore>,
    /// Which of the four course replay slots have a saved attempt.  Used by
    /// the select skin to render slot indicators on course rows.
    pub replay_slots: [bool; 4],
    /// Names of trophies that have been earned at least once across all
    /// stored attempts of this course (`course_trophy_achievements`).  A
    /// strict subset of `trophy_names`.
    pub achieved_trophy_names: Vec<String>,
}

impl SelectCourseRow {
    pub(crate) fn ir_double_option(
        &self,
        selected: crate::select_options::DoubleOption,
        auto_scratch: bool,
    ) -> crate::select_options::DoubleOptionScoreBucket {
        if self.may_have_battle_stage {
            selected.apply_auto_scratch_assist(auto_scratch).score_bucket()
        } else {
            Default::default()
        }
    }

    /// beatoraja `GradeBar.existsAllSongs()`: a course is playable only when
    /// every declared entry resolves to a local song.
    pub fn exists_all_songs(&self) -> bool {
        self.entry_count > 0 && self.resolved_count == self.entry_count
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CourseEntryPreview {
    /// Title taken from the resolved library chart when available, otherwise
    /// the title_hint declared in the course JSON.
    pub title: String,
    pub artist: String,
    pub play_level: String,
    pub difficulty_name: String,
    pub total_notes: u32,
    pub has_long_notes: bool,
    pub ln_profile: ChartLnProfile,
    pub has_mines: bool,
    pub has_random: bool,
    /// True when this entry has an active file registration in the local library.
    pub resolved: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SelectFolderSummary {
    pub lamp_counts: [u32; 11],
    pub score_rank_counts: [u32; 9],
}

impl SelectFolderSummary {
    pub fn clear_type(&self) -> String {
        let index = self.lamp_counts.iter().position(|count| *count > 0).unwrap_or(0);
        clear_type_name_for_folder_lamp(index).to_string()
    }

    fn add_chart(&mut self, total_notes: u32, score: Option<&BestScoreSummary>) {
        let lamp_index =
            score.map(|score| folder_lamp_index_from_clear_type(&score.clear_type)).unwrap_or(0);
        self.lamp_counts[lamp_index] += 1;

        // The atlas starts with no score, followed by F through AAA.
        let score_index = score
            .filter(|score| score.numeric_score_available)
            .and_then(|score| bmz_core::score::score_rank_index(score.ex_score, total_notes))
            .map_or(0, |rank| 8 - rank);
        self.score_rank_counts[score_index] += 1;
    }
}

fn folder_lamp_index_from_clear_type(clear_type: &str) -> usize {
    usize::from(bmz_core::clear::ClearType::rank_from_label(clear_type))
}

fn clear_type_name_for_folder_lamp(index: usize) -> &'static str {
    match index {
        1 => "Failed",
        2 => "AssistEasy",
        3 => "LightAssistEasy",
        4 => "Easy",
        5 => "Normal",
        6 => "Hard",
        7 => "ExHard",
        8 => "FullCombo",
        9 => "Perfect",
        10 => "Max",
        _ => "",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectExecutableKind {
    RandomSelect,
    RandomMix,
    NewCourse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectExecutableRow {
    pub title: String,
    pub kind: SelectExecutableKind,
    pub chart_ids: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq)]
// SelectItem は長寿命の選曲リストに格納され、全 variant を頻繁に走査する。
// variant ごとの Box 化は行単位の割当とポインタ追跡を増やすため、連続配置を優先する。
#[expect(clippy::large_enum_variant, reason = "選曲リストの連続配置と走査局所性を優先する")]
pub enum SelectItem {
    Folder {
        path: String,
        name: String,
        kind: SelectRowKind,
        summary: Option<SelectFolderSummary>,
    },
    Chart(SelectChartRow),
    Course(SelectCourseRow),
    Executable(SelectExecutableRow),
    Config(ConfigSelectRow),
    AppConfig(AppConfigSelectRow),
    KeyBinding(KeyBindingSelectRow),
    SettingsHeader(&'static str),
    /// 設定カテゴリから 1 階層戻るアクション行。
    SettingsBack,
    /// 設定ルートを閉じるアクション行。
    SettingsClose,
    /// ゲーム内設定から egui の詳細設定ウィンドウを開くアクション行。
    AdvancedSettings,
    /// 保存済みの音声設定で出力を開き直すアクション行。
    ApplyAudioSettings,
}

impl SelectItem {
    pub fn display_name(&self) -> String {
        self.display_name_for_locale(AppLocale::DEFAULT)
    }

    pub fn display_name_for_locale(&self, locale: AppLocale) -> String {
        match self {
            Self::Folder { name, .. } => name.clone(),
            Self::Chart(row) => row.display_title().to_string(),
            Self::Course(row) => row.title.clone(),
            Self::Executable(row) => row.title.clone(),
            Self::Config(row) => row.label().to_string(),
            Self::AppConfig(row) => row.label().to_string(),
            Self::KeyBinding(row) => row.label(),
            Self::SettingsHeader(label_key) => Localizer::new(locale).text(label_key),
            Self::SettingsBack => Localizer::new(locale).text("select-back"),
            Self::SettingsClose => Localizer::new(locale).text("select-close"),
            Self::AdvancedSettings => Localizer::new(locale).text("select-advanced-settings"),
            Self::ApplyAudioSettings => Localizer::new(locale).text("settings-audio-apply"),
        }
    }
}

#[cfg(test)]
#[path = "select_model/tests.rs"]
mod tests;
