use std::sync::Arc;

use bmz_chart::model::LongNoteMode;
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::key_mode::{LayoutKeyMode, PlayKeyModes};
use bmz_core::lane::{LANE_COUNT, Lane};
use bmz_core::time::TimeUs;
use bmz_gameplay::session::SkinRuntimeEvent;

mod key_modes;
pub use key_modes::{SkinConversionButtons, SkinKeyState, SkinPlayKeys};

pub use crate::chart_graph::BpmGraphSegment;
use crate::skin_offset::SkinOffsetValues;

/// The `rule_mode_index` of the LR2 rule (the player's `skin_extension::rule_mode_index`).
pub const LR2_RULE_MODE_INDEX: usize = 3;

/// Play skin が fadeout 時間も timer=2 destination も持たない場合の黒フェード時間。
pub const DEFAULT_PLAY_FADEOUT_DURATION_MS: i32 = 500;

pub use bmz_skin_document::{
    KeyPressCounts, KeyPressTotals, ResultEarlyLateGraphBucket, ResultGaugeGraphPoint,
    ResultJudgeGraphBucket, ResultNoteGraphBucket, ResultTimingDistribution, ResultTimingPoint,
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DifficultyTableMembership {
    pub symbol: String,
    pub level: String,
    pub name: String,
    pub source_url: String,
}

/// The entries and their display text share the lifetime of the chart snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DifficultyTableMemberships(Option<Arc<DifficultyTableMembershipData>>);

#[derive(Debug, PartialEq, Eq)]
struct DifficultyTableMembershipData {
    entries: Vec<DifficultyTableMembership>,
    labels: Vec<String>,
    joined: String,
}

impl DifficultyTableMemberships {
    pub const EMPTY: Self = Self(None);

    pub fn new(entries: Vec<DifficultyTableMembership>) -> Self {
        if entries.is_empty() {
            return Self::EMPTY;
        }
        let labels: Vec<_> =
            entries.iter().map(|entry| format!("{}{}", entry.symbol, entry.level)).collect();
        let joined = labels.join(" ");
        Self(Some(Arc::new(DifficultyTableMembershipData { entries, labels, joined })))
    }

    pub fn entries(&self) -> &[DifficultyTableMembership] {
        self.0.as_deref().map_or(&[], |data| data.entries.as_slice())
    }

    pub fn label(&self, index: usize) -> &str {
        self.0.as_deref().and_then(|data| data.labels.get(index)).map_or("", String::as_str)
    }

    pub fn joined(&self) -> &str {
        self.0.as_deref().map_or("", |data| data.joined.as_str())
    }
}

pub const SKIN_SOURCE_LN_UNDEFINED_BIT: u8 = 1 << 0;
pub const SKIN_SOURCE_LN_DEFINED_LN_BIT: u8 = 1 << 1;
pub const SKIN_SOURCE_LN_DEFINED_CN_BIT: u8 = 1 << 2;
pub const SKIN_SOURCE_LN_DEFINED_HCN_BIT: u8 = 1 << 3;
pub const SKIN_SOURCE_LN_DEFINED_HLN_BIT: u8 = 1 << 4;

/// Options from the history row supplying the saved EX-score best.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkinBestScoreOptions {
    pub arrange_1p: usize,
    pub arrange_2p: usize,
    pub double_option: usize,
}

impl SkinBestScoreOptions {
    pub fn index(self, ref_id: i32) -> Option<usize> {
        use bmz_skin_document::*;
        match ref_id {
            SKIN_REF_BMZ_BEST_SCORE_ARRANGE_1P => Some(self.arrange_1p),
            SKIN_REF_BMZ_BEST_SCORE_ARRANGE_2P => Some(self.arrange_2p),
            SKIN_REF_BMZ_BEST_SCORE_DOUBLE_OPTION => Some(self.double_option),
            _ => None,
        }
    }

    pub fn label(self, ref_id: i32) -> &'static str {
        use bmz_skin_document::*;
        const ARRANGE: [&str; 12] = [
            "NORMAL",
            "MIRROR",
            "RANDOM",
            "R-RANDOM",
            "S-RANDOM",
            "SPIRAL",
            "H-RANDOM",
            "ALL-SCR",
            "RANDOM-EX",
            "S-RANDOM-EX",
            "F-RANDOM",
            "MF-RANDOM",
        ];
        let labels: &[&str] = match ref_id {
            SKIN_REF_BMZ_BEST_SCORE_ARRANGE_1P | SKIN_REF_BMZ_BEST_SCORE_ARRANGE_2P => &ARRANGE,
            SKIN_REF_BMZ_BEST_SCORE_DOUBLE_OPTION => &["OFF", "FLIP", "BATTLE", "BATTLE AS"],
            _ => return "",
        };
        self.index(ref_id).and_then(|index| labels.get(index).copied()).unwrap_or_default()
    }
}

/// Selectでは開始予定、Decide/Play/Resultでは試行に紐づくskin公開状態。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkinAttemptState {
    /// Comparison shown on Result. Other scenes and the primary result use the attempt rule.
    pub display_rule_index: Option<usize>,
    /// Select: selected saved best; Decide/Play: entry best; Result: pre-save best.
    /// None means no linked history, independently of score provenance.
    pub best_score_options: Option<SkinBestScoreOptions>,
    /// Play-only baseline. Like best_score_options, never overwritten by merge_known.
    pub chart_records: bmz_skin_document::SkinChartRecords,
    pub keys: SkinKeyState,
    /// [`SKIN_SOURCE_LN_UNDEFINED_BIT`] などのbit mask。Noneは譜面未確定。
    pub source_ln_profile_bits: Option<u8>,
    /// 0=NORMAL, 1=PRACTICE, 2=AUTOPLAY, 3=AUTO BATTLE, 4=G-BATTLE, 5=LOCAL BATTLE。
    pub session_mode_index: Option<usize>,
    pub ghost_display: u8,
    pub hsfix_index: Option<usize>,
    pub gauge_auto_shift_index: Option<usize>,
    pub bottom_shiftable_gauge_index: Option<usize>,
    pub judge_algorithm_index: Option<usize>,
    /// 0=LN, 1=CN, 2=HCN。Noneは譜面未確定。
    pub ln_mode_index: Option<usize>,
    /// SongDataBooleanProperty互換。Noneは譜面未選択・未確定。
    pub has_bga: Option<bool>,
    pub has_random_sequence: Option<bool>,
}

impl SkinAttemptState {
    /// Chart-only snapshot before arrangement details are attached.
    pub fn resolved(modes: PlayKeyModes) -> Self {
        Self { keys: SkinKeyState::Resolved(SkinPlayKeys::new(modes)), ..Default::default() }
    }

    /// 譜面preloadで確定した値を反映し、まだ取得できないprofile由来値は保持する。
    pub fn merge_known(&mut self, newer: Self) {
        // Keep our score baseline: chart preload / same-arrange retry caches can
        // carry an absent or older best, unrelated to this attempt's entry best.
        use SkinKeyState::{Planned, Resolved, Select, Unknown};
        match (self.keys, newer.keys) {
            // Keyless updates can still contain current profile or chart facts.
            (_, Unknown) => {}
            // Older phases carry other stale values too (e.g. the slot's HS-FIX).
            (Resolved(_), Select { .. } | Planned(_)) | (Planned(_), Select { .. }) => return,
            (_, keys) => self.keys = keys,
        }
        self.source_ln_profile_bits = newer.source_ln_profile_bits.or(self.source_ln_profile_bits);
        self.session_mode_index = newer.session_mode_index.or(self.session_mode_index);
        self.hsfix_index = newer.hsfix_index.or(self.hsfix_index);
        self.gauge_auto_shift_index = newer.gauge_auto_shift_index.or(self.gauge_auto_shift_index);
        self.bottom_shiftable_gauge_index =
            newer.bottom_shiftable_gauge_index.or(self.bottom_shiftable_gauge_index);
        self.judge_algorithm_index = newer.judge_algorithm_index.or(self.judge_algorithm_index);
        self.ln_mode_index = newer.ln_mode_index.or(self.ln_mode_index);
        self.has_bga = newer.has_bga.or(self.has_bga);
        self.has_random_sequence = newer.has_random_sequence.or(self.has_random_sequence);
    }
}

/// Upcoming BPM × SCROLL change on the lane clock, with STOP represented by zero.
/// Millisecond fields keep `RenderSnapshot` (held inline by the app) compact.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct UpcomingBpmChange {
    /// Real-time milliseconds until the change (playback rate applied).
    pub remaining_ms: i32,
    /// Signed effective BPM immediately before the change (SPEED excluded).
    pub from_bpm: f64,
    /// Signed effective BPM immediately after the change (SPEED excluded).
    pub to_bpm: f64,
}

/// Skin-independent BPM change facts. Skins choose the preview lead time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BpmChangePreviewSnapshot {
    pub next: Option<UpcomingBpmChange>,
    /// Real-time milliseconds since the latest change; `None` before the first change.
    pub since_last_change_ms: Option<i32>,
}

/// Select ESC hold-to-exit state (BMZ refs `19070..=19074`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExitHoldSnapshot {
    /// Milliseconds since ESC was pressed toward exit; `None` while not held.
    pub elapsed_ms: Option<i32>,
    /// Hold duration required to exit.
    pub duration_ms: i32,
}

impl ExitHoldSnapshot {
    /// Progress in `0.0..=1.0`; `0.0` while not held.
    pub fn progress(self) -> f32 {
        match self.elapsed_ms {
            Some(elapsed) if self.duration_ms > 0 => {
                (elapsed as f32 / self.duration_ms as f32).clamp(0.0, 1.0)
            }
            Some(_) => 1.0,
            None => 0.0,
        }
    }

    pub fn remaining_ms(self) -> i32 {
        self.elapsed_ms.map_or(0, |elapsed| self.duration_ms.saturating_sub(elapsed).max(0))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ResultTimingMetrics {
    pub initialized: bool,
    pub stats: Option<(f32, f32)>,
    pub judged_notes: u32,
    pub absolute_duration_us: u128,
}

impl ResultTimingMetrics {
    pub fn average_duration_us(self, total_notes: u32) -> Option<i64> {
        if total_notes == 0 || self.judged_notes > total_notes {
            return None;
        }
        const UNJUDGED_DURATION_US: u128 = 1_000_000;
        let unjudged_notes = total_notes - self.judged_notes;
        let total_duration = self
            .absolute_duration_us
            .saturating_add(u128::from(unjudged_notes).saturating_mul(UNJUDGED_DURATION_US));
        Some((total_duration / u128::from(total_notes)).min(i64::MAX as u128) as i64)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResultGaugeDeaths {
    pub last_measure: Option<u32>,
    pub points: [Option<ResultGaugeDeathPoint>; 6],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResultGaugeDeathPoint {
    pub past_notes: u32,
    pub measure: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResultGraphSnapshot {
    pub gauge_points: Vec<ResultGaugeGraphPoint>,
    pub gauge_deaths: ResultGaugeDeaths,
    pub timing_points: Vec<ResultTimingPoint>,
    pub timing_distribution: ResultTimingDistribution,
    pub timing_metrics: ResultTimingMetrics,
    pub judge_graph_buckets: Vec<ResultJudgeGraphBucket>,
    pub note_graph_buckets: Vec<ResultNoteGraphBucket>,
    pub early_late_graph_buckets: Vec<ResultEarlyLateGraphBucket>,
    pub judge_graph_density: Vec<u8>,
    pub bpm_graph_segments: Vec<BpmGraphSegment>,
    pub hit_error_ring: HitErrorRingSnapshot,
}

impl ResultGraphSnapshot {
    pub fn refresh_timing_metrics(&mut self) {
        let stats =
            self.timing_distribution.stats().or_else(|| timing_point_stats(&self.timing_points));
        self.timing_metrics = ResultTimingMetrics {
            initialized: true,
            stats,
            judged_notes: self.timing_points.len().min(u32::MAX as usize) as u32,
            absolute_duration_us: self
                .timing_points
                .iter()
                .map(|point| u128::from(point.delta_us.unsigned_abs()))
                .sum(),
        };
    }
}

fn timing_point_stats(points: &[ResultTimingPoint]) -> Option<(f32, f32)> {
    timing_offset_stats(points.iter().map(|point| point.delta_us))
}

/// Match Result's f32 accumulation when the timing histogram is empty.
/// Pass offsets in chart order so Play and Result truncate the same hundredths.
pub fn timing_offset_stats(
    offsets: impl ExactSizeIterator<Item = i64> + Clone,
) -> Option<(f32, f32)> {
    if offsets.len() == 0 {
        return None;
    }
    let count = offsets.len() as f32;
    let average_ms = offsets.clone().map(|us| us as f32 / 1_000.0).sum::<f32>() / count;
    let variance = offsets
        .map(|us| {
            let diff = us as f32 / 1_000.0 - average_ms;
            diff * diff
        })
        .sum::<f32>()
        / count;
    Some((average_ms, variance.sqrt()))
}

/// beatoraja の OPTION_COURSE_STAGE1..4 / OPTION_COURSE_STAGE_FINAL (280..283 / 289) に対応。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CourseStageMarker {
    Stage1,
    Stage2,
    Stage3,
    Stage4,
    Final,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverlaySnapshot {
    /// 左上に表示する通知またはバックグラウンド処理の進捗。
    pub system_message: String,
    /// プレイ中に本体が表示する通知。
    pub play_notice: String,
    /// 右下に常時表示する文字列。
    pub text: String,
    /// 右上に常時表示する FPS 文字列。
    pub fps_text: String,
    /// 対戦の部屋にいる間、左上に出し続ける行。通知と進捗はこの下へずらす。
    pub arena_lines: Vec<String>,
}

/// Display settings read by beatoraja / LR2 buttons 80 and 82.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkinDisplayOptions {
    pub exclusive_fullscreen: bool,
    pub vsync_off: bool,
}

impl SkinDisplayOptions {
    pub fn screen_mode_index(self) -> i32 {
        i32::from(!self.exclusive_fullscreen)
    }

    pub fn vsync_index(self) -> i32 {
        i32::from(!self.vsync_off)
    }

    /// The two screen buttons use 0 for exclusive or unsynced and 1 otherwise.
    pub fn button_indices(self) -> [(i32, i32); 2] {
        [(80, self.screen_mode_index()), (82, self.vsync_index())]
    }
}

/// BMZ skin extension logical inputs in E1/E2/E3/E4/UI Left/Right/Up/Down order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinLogicalInputSnapshot {
    pub held: [bool; bmz_skin_document::SKIN_BMZ_INPUT_COUNT],
    /// Held keyboard keys as a bit set of libGDX keycodes, for Lua `main_state.key_pressed`.
    pub keyboard: [u64; 4],
    pub lua_input: bmz_skin_document::SkinLuaInput,
    /// Current system / key / BGM volumes (0.0..=1.0), read by number 57..59 and
    /// Lua `main_state.volume_*` in every scene.
    pub audio_volumes: [f32; 3],
    pub mixer: bmz_core::audio_mixer::MixerSettings,
    pub mixer_supported: bool,
    /// Profile FREQ in semitones (-12..=12), read by LR2 number 66 / slider 26 in every scene.
    pub freq_semitones: i8,
    pub display: SkinDisplayOptions,
}

impl Default for SkinLogicalInputSnapshot {
    fn default() -> Self {
        Self {
            held: [false; bmz_skin_document::SKIN_BMZ_INPUT_COUNT],
            keyboard: [0; 4],
            lua_input: Default::default(),
            // The renderer's previous fixed value outside Select.
            audio_volumes: [1.0; 3],
            mixer: Default::default(),
            mixer_supported: false,
            freq_semitones: 0,
            display: SkinDisplayOptions::default(),
        }
    }
}

/// UI-facing state of the human second player, also available during selection.
/// Includes no profile path, user ID, credentials or input bindings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalBattleSnapshot {
    /// Numeric ordinary SP personal records, in seat order. Zero is a valid score.
    pub bests: [Option<u32>; 2],
    /// Second player's ordinary SP records for the Result panel.
    pub best_clear: Option<bmz_core::clear::ClearType>,
    pub best_bp: Option<u32>,
    pub name: String,
    pub guest: bool,
    pub fast_slow_threshold_enabled: bool,
    pub gauge_type: i32,
    pub gauge_auto_shift: i32,
    pub bottom_shiftable_gauge: i32,
    pub hsfix: i32,
    pub auto_scratch: bool,
    pub lane_cover: f32,
    pub hidden: f32,
    pub lift: f32,
    pub sudden_enabled: bool,
    pub hidden_enabled: bool,
    pub lift_enabled: bool,
    pub constant_enabled: bool,
    pub visual_offset_ms: i32,
    pub visual_offset_auto_adjust: bool,
    pub hispeed: f32,
    pub display_hispeed: f32,
    pub floating: bool,
    pub normal_hispeed_level: u8,
    pub normal_base: bool,
    pub target_green_number: u32,
    pub duration_ms: i32,
    pub now_bpm: f64,
    pub changing: bool,
    pub judge_area_key_y: [f32; 5],
    pub judge_area_scratch_y: [f32; 5],
    pub bar_lines: Vec<VisibleBarLine>,
    pub bpm_lines: Vec<VisibleBarLine>,
    pub stop_lines: Vec<VisibleBarLine>,
    pub time_lines: Vec<VisibleBarLine>,
    pub primary_auto_scratch: bool,
    pub primary_failed: bool,
    pub failed: bool,
    pub aborted: bool,
    pub clear: Option<bmz_core::clear::ClearType>,
    pub graph: Option<Arc<ResultGraphSnapshot>>,
}

impl RenderSnapshot {
    pub(crate) fn local_gauge_label(&self) -> &'static str {
        if self.opponent.as_ref().is_some_and(|o| o.local.is_some()) {
            LocalBattleSnapshot::GAUGE_LABELS
                .get(self.gauge_type as usize)
                .copied()
                .unwrap_or_default()
        } else {
            ""
        }
    }
}

impl LocalBattleSnapshot {
    /// Translate shared 1P skin refs. Explicit per-seat refs never change sides.
    pub fn score_ref(id: i32) -> Option<i32> {
        Some(match id {
            150 | 170 => 20740,
            121 | 151 | 271 => 20742,
            152 | 172 => 20744,
            108 | 128 | 153 => 20746,
            20740..=20747 => id,
            _ => return None,
        })
    }

    /// Select compares records. Once play starts TARGET follows the other seat live.
    pub fn score_number(&self, id: i32, scores: Option<[u32; 2]>) -> Option<i64> {
        let id = Self::score_ref(id)?;
        let side = (id & 1) as usize;
        let target = scores.map_or(self.bests[1 - side], |s| Some(s[1 - side]));
        match id {
            20740 | 20741 => self.bests[side].map(i64::from),
            20742 | 20743 => target.map(i64::from),
            20744 | 20745 => Some(i64::from(scores?[side]) - i64::from(self.bests[side]?)),
            20746 | 20747 => Some(i64::from(scores?[side]) - i64::from(target?)),
            _ => None,
        }
    }

    pub fn comparison_line(&self, side: usize, host: &str, scores: Option<[u32; 2]>) -> String {
        let name = if side == 0 { &self.name } else { host };
        let format_score = |id| {
            let Some(value) = self.score_number(id + side as i32, scores) else {
                return "---".to_owned();
            };
            if let Some(current) = scores {
                format!("{value} ({:+})", i64::from(current[side]) - value)
            } else {
                value.to_string()
            }
        };
        format!("MY BEST  {}    TARGET  {name}  {}", format_score(20740), format_score(20742))
    }

    pub(crate) const GAUGE_LABELS: [&'static str; 6] =
        ["A-EASY", "EASY", "NORMAL", "HARD", "EX-HARD", "HAZARD"];

    /// Option values shared by the load-time Lua VM and the draw-time resolver.
    pub fn skin_number(&self, id: i32) -> Option<i32> {
        let hs = (f64::from(self.display_hispeed) * 100.0).round().max(0.0) as i32;
        let units = |v: f32| (v.clamp(0.0, 1.0) * 1000.0).round() as i32;
        Some(match id {
            11 => hs,
            15 => units(self.effective_cover()),
            317 => self.duration_ms,
            3310 => hs / 100,
            3311 => hs % 100,
            3312 => self.duration_ms,
            3313 => crate::skin::duration_to_green_number_ms(self.duration_ms),
            3314 => units(self.effective_lift()),
            3316 => units(self.effective_cover() + self.effective_lift()),
            20710 => self.gauge_type,
            20711 => self.gauge_auto_shift,
            20712 => self.hsfix,
            20713 => i32::from(self.auto_scratch),
            20714 => i32::from(self.hidden_enabled) + 2 * i32::from(self.sudden_enabled),
            20715 => self.visual_offset_ms,
            20716 => i32::from(self.sudden_enabled),
            20717 => i32::from(self.lift_enabled),
            20718 => i32::from(self.hidden_enabled),
            20719 => i32::from(self.constant_enabled),
            20720 => i32::from(self.visual_offset_auto_adjust),
            20721 => self.bottom_shiftable_gauge,
            20722 => units(self.lane_cover),
            20723 => units(self.lift),
            20724 => units(self.hidden),
            20725 => self.target_green_number as i32,
            20726 => i32::from(self.normal_hispeed_level.clamp(1, 20)),
            20727 => i32::from(self.normal_base),
            20728 => i32::from(self.floating),
            _ => return None,
        })
    }

    pub fn skin_text(&self, id: i32) -> Option<String> {
        let value = self.skin_number(id)?;
        let labels: &[&str] = match id {
            20710 => &Self::GAUGE_LABELS,
            20711 => &["OFF", "CONTINUE", "HARD TO GROOVE", "BEST CLEAR", "SELECT TO UNDER"],
            20712 => &["OFF", "START BPM", "MAX BPM", "MAIN BPM", "MIN BPM"],
            20713 | 20716..=20720 => &["OFF", "ON"],
            20714 => &["OFF", "HIDDEN+", "SUDDEN+", "HID+SUD"],
            20715 => return Some(format!("{value:+} ms")),
            20721 => &["A-EASY", "EASY", "NORMAL"],
            20722..=20726 => return Some(value.to_string()),
            20727 => &["CLASSIC", "NORMAL"],
            20728 => &["OFF", "ON"],
            _ => return None,
        };
        labels.get(value as usize).map(|label| label.to_string())
    }

    pub fn effective_lift(&self) -> f32 {
        if self.lift_enabled { self.lift } else { 0.0 }
    }

    pub fn effective_cover(&self) -> f32 {
        if self.sudden_enabled { self.lane_cover } else { 0.0 }
    }
}

impl OpponentRenderSnapshot {
    pub fn for_local_player(player: LocalBattleSnapshot) -> Self {
        Self { gauge_type: player.gauge_type, local: Some(Box::new(player)), ..Default::default() }
    }

    /// Handicap charts with unequal maximum scores are exhibition games.
    pub fn local_outcome(&self, ex_score: u32, total_notes: u32) -> Option<std::cmp::Ordering> {
        (self.local.as_ref().is_some_and(|p| !p.aborted) && total_notes == self.total_notes)
            .then(|| ex_score.cmp(&self.ex_score))
    }
}

/// Battle session の表示専用2P状態。
///
/// 主プレイヤーの保存スコアとは分離し、beatoraja の rival ref と2P timerへ公開する。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpponentRenderSnapshot {
    pub fast_slow_counts: FastSlowJudgeCounts,
    pub local: Option<Box<LocalBattleSnapshot>>,
    pub combo: u32,
    pub max_combo: u32,
    pub ex_score: u32,
    pub total_notes: u32,
    pub past_notes: u32,
    pub judge_counts: DisplayJudgeCounts,
    pub gauge: f32,
    pub gauge_type: i32,
    pub gauge_max: f32,
    pub gauge_border: f32,
    pub full_combo_elapsed_ms: Option<i32>,
    pub end_of_note_elapsed_ms: Option<i32>,
    pub gauge_increase_elapsed_ms: Option<i32>,
    pub gauge_max_elapsed_ms: Option<i32>,
}

/// Note distribution graphs while playing. Revisions identify the contents, so
/// the renderer reuses its rectangles without hashing the buckets every frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayNoteGraphs {
    /// Live Result-compatible mean and population standard deviation, in ms.
    pub timing_stats: Option<(f32, f32)>,
    pub notes: Arc<[ResultNoteGraphBucket]>,
    pub judge: Arc<[ResultJudgeGraphBucket]>,
    pub early_late: Arc<[ResultEarlyLateGraphBucket]>,
    pub notes_revision: u64,
    pub judge_revision: u64,
}

/// Fixed-size lane data with a default for arrays larger than 32 elements.
/// Keep inline storage and ordinary slice/array access in render snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneArray<T>(pub [T; LANE_COUNT]);

impl<T: Default> Default for LaneArray<T> {
    fn default() -> Self {
        Self(std::array::from_fn(|_| T::default()))
    }
}

impl<T> From<[T; LANE_COUNT]> for LaneArray<T> {
    fn from(value: [T; LANE_COUNT]) -> Self {
        Self(value)
    }
}

impl<T> std::ops::Deref for LaneArray<T> {
    type Target = [T; LANE_COUNT];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for LaneArray<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RenderSnapshot {
    /// Actual output PCM, 32 logarithmic frequency bands normalized to 0..1.
    pub audio_spectrum: [f32; 32],
    /// Physical output dimensions injected by Renderer before skin evaluation.
    pub screen_size: [u32; 2],
    /// 表示オフセットを含まない譜面時刻。判定演出・BGA・skin timer の基準に使う。
    /// ノート等のレーン描画位置は app 側で表示オフセットを別途適用して構築する。
    pub time: TimeUs,
    /// beatoraja STRING_PLAYER (2) に渡す現在プロフィール名。
    pub player_name: String,
    /// beatoraja NUMBER_CURRENT_FPS (20)。
    pub current_fps: u32,
    /// プレイ画面に遷移してからの経過時間。
    /// timer 未指定 destination の通常アニメーション時刻の基準に使う。
    pub play_elapsed_time: TimeUs,
    /// アプリ起動後の経過時間 ms。
    /// beatoraja の NUMBER_OPERATING_TIME_HOUR/MINUTE/SECOND (27..29) に使う。
    pub operating_time_ms: i32,
    pub skin_input: SkinLogicalInputSnapshot,
    pub skin_attempt: SkinAttemptState,
    /// READY timer (TIMER_READY=40) elapsed time. None while READY is not active yet.
    pub ready_elapsed_time: Option<TimeUs>,
    /// Play sceneの時計を継続し、ロード表示とREADY timerを再始動しない入場。
    /// 常駐viewerの後続Playなど、見た目だけをseek相当にする経路で使う。
    pub seamless_play_entry: bool,
    /// 直近の小節線からの60 BPM換算拍時間 (TIMER_RHYTHM=140)。
    pub rhythm_timer_elapsed_ms: Option<i32>,
    /// 直近の4分拍からの実時間。PMS ノート拡縮に使い、TIMER_RHYTHM とは分けて扱う。
    pub quarter_note_elapsed_ms: Option<i32>,
    /// BMS リソース (WAV 等) のバックグラウンドロードが完了しているか。
    /// READY 遷移可否の判定に使う。op 80/81 の表現状態とは独立して保持する。
    /// preload 完了前の placeholder snapshot では false。
    pub resources_loaded: bool,
    /// Audio/BGA resource load progress in the beatoraja RateType 102 range (0.0..=1.0).
    pub resource_load_progress: f32,
    pub duration: TimeUs,
    /// Full transformed Play chart length, before Practice range changes.
    pub skin_chart_length_ms: Option<i64>,
    /// Original chart-file hashes for skin text 1030 / 1031.
    pub chart_md5: Option<[u8; 16]>,
    pub chart_sha256: Option<[u8; 32]>,
    pub difficulty_tables: DifficultyTableMemberships,
    pub title: String,
    pub subtitle: String,
    pub artist: String,
    pub subartist: String,
    pub genre: String,
    pub difficulty_name: String,
    pub judge_rank: Option<i32>,
    /// Effective note judge window in chart time; absent before a session exists.
    pub note_judge_window: Option<bmz_gameplay::judge::model::JudgeWindow>,
    pub play_level: String,
    /// 1P play option arrange label for skin ref 42/344.
    pub arrange: String,
    /// 2P play option arrange label for skin ref 43/345.
    pub arrange_2p: String,
    /// プレイ中に実際に適用されている固定レーン配置。
    /// `pattern[表示先レーン] = 元レーン`。動的ノート配置では空。
    pub lane_shuffle_pattern: Vec<u8>,
    /// Play target option id for skin string refs 1 / 3 / 200..=219.
    pub target: String,
    /// Display name of the adopted comparison target for text ref 1.
    pub effective_target_name: Option<String>,
    pub combo: u32,
    pub max_combo: u32,
    pub ex_score: u32,
    pub total_notes: u32,
    /// beatoraja NUMBER_SONGGAUGE_TOTAL / FLOAT_CHART_TOTALGAUGE (368)。
    pub chart_total_gauge: f32,
    pub past_notes: u32,
    pub judge_counts: DisplayJudgeCounts,
    pub fast_slow_counts: FastSlowJudgeCounts,
    pub gauge: f32,
    pub gauge_type: i32,
    /// Per-gauge values captured from the running play state for result gaugegraph switching.
    pub gauge_graph_points: Vec<ResultGaugeGraphPoint>,
    /// Gauge Auto Shift が有効なプレイかどうか。
    pub gauge_auto_shift: bool,
    /// 現在ゲージの上限 (beatoraja `GaugeElementProperty.max`)。
    pub gauge_max: f32,
    /// 現在ゲージの合格ライン (beatoraja `GaugeElementProperty.border`)。
    pub gauge_border: f32,
    pub opponent: Option<OpponentRenderSnapshot>,
    pub hispeed: f32,
    /// skinに表示するHS値。Classic + HS-FIXではBPM150基準の値。`None` は `hispeed` と同じ。
    pub hispeed_display: Option<f32>,
    /// BMZ extension: current hispeed mode for play skin refs. 0=base, 1=Floating.
    pub hispeed_mode_index: i32,
    /// BMZ extension: configured base hispeed. 0=Classic, 1=Normal.
    pub base_hispeed_index: i32,
    /// BMZ extension: selected Normal hispeed level (1..=20).
    pub normal_hispeed_level: u8,
    /// BMZ extension: five-choice hispeed configuration index.
    pub hispeed_config_index: i32,
    /// BMZ extension: target green number used by Floating.
    pub target_green_number: u32,
    pub lift: f32,
    pub lane_cover: f32,
    pub lane_cover_changing: bool,
    /// beatoraja `OPTION_LANECOVER1_ON` (271)。
    pub lanecover_enabled: bool,
    /// beatoraja `OPTION_LIFT1_ON` (272)。
    pub lift_enabled: bool,
    /// beatoraja `OPTION_HIDDEN1_ON` (273)。
    pub hidden_enabled: bool,
    /// beatoraja image/index ref 342。
    pub hispeed_auto_adjust: bool,
    pub note_display_duration_ms: i32,
    pub hidden_cover: f32,
    pub skin_offsets: SkinOffsetValues,
    /// Visual clock and input phase used by explicit skin.scratchangle.
    pub scratch_motion: Option<(TimeUs, bmz_gameplay::session::ScratchMotion)>,
    /// Per-side (signed rotation, absolute travel) in device-calibrated degrees.
    pub analog_rotation: [(f64, f64); 2],
    pub now_bpm: f64,
    /// Current chart-clock rate when a Play session supplies the snapshot.
    pub playback_rate_percent: Option<u16>,
    pub min_bpm: f64,
    pub max_bpm: f64,
    pub has_bga: bool,
    /// beatoraja OPTION_NO_LN / OPTION_LN (172/173) 用。
    /// None は開始譜面をまだ特定できない placeholder。
    pub has_long_notes: Option<bool>,
    pub has_bpm_stop: bool,
    /// BMZ BPM change preview refs `19060..=19069`.
    pub bpm_change_preview: BpmChangePreviewSnapshot,
    pub bga_enabled: bool,
    pub bga_base: Option<DisplayBgaFrame>,
    pub bga_layer: Option<DisplayBgaFrame>,
    pub bga_layer2: Option<DisplayBgaFrame>,
    pub bga_poor: Option<DisplayBgaFrame>,
    pub bga_stretch: i32,
    pub best_ex_score: Option<u32>,
    pub projected_best_ex_score: Option<u32>,
    pub target_ex_score: Option<u32>,
    pub judge_timing_offset_ms: i32,
    pub judge_timing_auto_adjust: bool,
    /// beatoraja `NUMBER_MAINBPM` (92) 用の代表 BPM。
    pub main_bpm: f64,
    /// beatoraja `event_index(BUTTON_HSFIX=55)`。
    pub hsfix_index: i32,
    /// Rm-skin F/S threshold 表示 (ms)。
    pub fs_threshold_ms: i32,
    /// HSFIX 連動の adjusted hidden cover (0..1)。
    pub adjusted_cover_progress: Option<f32>,
    /// HSFIX 連動の BPM 比率 (0..1)。
    pub adjusted_rate: Option<f32>,
    /// HSFIX 連動の BPM 比率 ×100 整数部。
    pub adjusted_rate_adot: Option<i32>,
    /// プレイ用 judgegraph (1 秒単位ノーツ密度)。
    pub judge_graph_density: Arc<[u8]>,
    /// プレイ用 bpmgraph 線分。
    pub bpm_graph_segments: Arc<[BpmGraphSegment]>,
    /// プレイ用 judgegraph (ノート種別・判定・FAST/SLOW)。
    pub play_note_graphs: PlayNoteGraphs,
    /// OPTION_AUTOPLAYON (33) / OPTION_AUTOPLAYOFF (32) 用。
    pub autoplay: bool,
    /// Partial autoplay lanes use LR2 AUTO sprites; full autoplay keeps normal sprites.
    pub auto_note_lanes: LaneArray<bool>,
    /// 2P判定列から生成したレーン。キー演出と判定はあるが、入力時差は持たない。
    pub battle_ghost_lanes: LaneArray<bool>,
    /// 複製レーンの未入力判定から独立した、ゴーストの見逃し落下用の判定。
    pub battle_ghost_misses: Option<Arc<bmz_gameplay::session::BattleGhostMisses>>,
    /// リプレイ再生中かどうか。プレイ中 FAST/SLOW 表示など、入力由来の表示制御に使う。
    pub replay_playback: bool,
    /// BMZ extension: frozen scoring rule mode index for Decide/Play.
    pub rule_mode_index: usize,
    /// BMZ extension: normalized LN policy index stored in the score key.
    pub ln_score_policy_index: Option<usize>,
    /// プラクティス再生中かどうか。beatoraja OPTION_PRACTICE (1080) 用。
    pub practice_mode: bool,
    /// プラクティスの設定中プレビューか。秒線/BPMガイドはこの間だけ表示する。
    pub practice_preview: bool,
    /// beatoraja assist button 301..307 の選択状態。
    pub assist_flags: [bool; 7],
    pub assist_extra_note_depth: u8,
    pub assist_mine_mode: i64,
    pub assist_scroll_mode: i64,
    pub assist_long_note_mode: i64,
    /// beatoraja event/index 343。
    pub guide_se_enabled: bool,
    /// beatoraja event/index/option 400。
    pub constant_enabled: bool,
    pub constant_fade_ms: i32,
    /// 描画専用アシスト。判定・譜面変換とは独立して renderer が参照する。
    pub judge_area: bool,
    pub mark_processed_note: bool,
    pub bpm_guide: bool,
    /// JUDGE AREA のPGREAT/GREAT/GOOD/BAD/POOR外縁（判定ラインからの進捗）。
    pub judge_area_key_y: [f32; 5],
    pub judge_area_scratch_y: [f32; 5],
    /// このプレイがスコア保存対象か。beatoraja OPTION_SCORE_SAVE_ENABLED (61) 用。
    pub score_save_enabled: bool,
    /// OPTION_MODE_COURSE (290) とステージ別 op (280..283 / 289) 用。未対応時は None。
    pub course_stage: Option<CourseStageMarker>,
    /// beatoraja STRING_COURSE1_TITLE..10_TITLE (150..159) 用。
    pub course_titles: [String; 10],
    /// beatoraja `TEXT_TABLE1` (1001): 難易度表名 (例: `Insane`)。
    pub table_text_primary: String,
    /// beatoraja `TEXT_TABLE2` (1002): 表内レベル (例: `★12`)。
    pub table_text_secondary: String,
    /// beatoraja `TEXT_TABLE3` (1003): 表内レベル + 表名。
    pub table_text_fallback: String,
    pub visible_notes: LaneArray<Vec<VisibleNote>>,
    /// Mine ノーツ。スコア対象外で、専用のスプライト（赤系）で描く。
    pub visible_mines: LaneArray<Vec<VisibleMine>>,
    pub visible_potions: LaneArray<Vec<VisibleMine>>,
    pub visible_free_zones: Vec<VisibleFreeZone>,
    pub visible_long_notes: Vec<VisibleLongNote>,
    pub recent_inputs: Vec<DisplayInput>,
    pub recent_judgements: Vec<DisplayJudgement>,
    /// 判定詳細のFAST/SLOW文字表示で、閾値フィルタ後のPGREATを表示する。
    pub fast_slow_threshold_enabled: bool,
    /// このフレームで発生した key logger 等の skin runtime 向けイベント。
    pub skin_events: Vec<SkinRuntimeEvent>,
    /// Profile-wide totals including manual presses from this play.
    pub key_press_totals: Option<Arc<KeyPressTotals>>,
    /// HitErrorVisualizer 用の直近判定タイミング (ms)。
    pub hit_error_ring: HitErrorRingSnapshot,
    /// Full combo timer elapsed ms (skin timer 48/49). None while inactive.
    pub full_combo_elapsed_ms: Option<i32>,
    /// End-of-note timer elapsed ms (skin timer 143/144). None while inactive.
    pub end_of_note_elapsed_ms: Option<i32>,
    /// Scene fadeout timer elapsed ms (skin timer 2). None while inactive.
    pub fadeout_elapsed_ms: Option<i32>,
    /// Failed/close timer elapsed ms (skin timer 3). None while inactive.
    pub failed_elapsed_ms: Option<i32>,
    /// Music end timer elapsed ms (skin timer 908). None while inactive.
    pub music_end_elapsed_ms: Option<i32>,
    /// Natural result settlement elapsed ms (BMZ skin timer 19075). OFF on abort/failure.
    pub result_settled_elapsed_ms: Option<i32>,
    /// Gauge increase timer elapsed ms (skin timer 42/43). None while inactive.
    pub gauge_increase_elapsed_ms: Option<i32>,
    /// Gauge max timer elapsed ms (skin timer 44/45). None while inactive.
    pub gauge_max_elapsed_ms: Option<i32>,
    pub bar_lines: Vec<VisibleBarLine>,
    pub bpm_lines: Vec<VisibleBarLine>,
    pub stop_lines: Vec<VisibleBarLine>,
    pub time_lines: Vec<VisibleBarLine>,
    /// 各レーンのキー押下開始からの経過 ms(押下中のみ Some)。skin timer 100..=107 に渡る。
    pub keyon_ms: LaneArray<Option<i32>>,
    /// 各レーンのキー解放からの経過 ms(離した直後のみ Some)。skin timer 120..=127 に渡る。
    pub keyoff_ms: LaneArray<Option<i32>>,
    /// Input timer identities in their source clock, independent of render/scene time.
    pub keyon_started_at: LaneArray<Option<TimeUs>>,
    pub keyoff_started_at: LaneArray<Option<TimeUs>>,
    /// 各レーンの LN ホールド開始からの経過 ms(ホールド中のみ Some)。
    /// beatoraja の TIMER_HOLD (skin timer 70..=77 / 80..=87) に渡る。
    pub hold_ms: LaneArray<Option<i32>>,
    /// LN モードでも終端 (tail) キャップを描画するか。既定 OFF (beatoraja 準拠)。
    pub show_ln_tail_cap: bool,
    /// 不可視ノーツをプレイフィールドへ投影するか。
    pub show_hidden_notes: bool,
    /// 各レーンの HCN ACTIVE(回復中) タイマー経過 ms。
    /// beatoraja の TIMER_HCN_ACTIVE (skin timer 250..=257 / 260..=267) に渡る。
    pub hcn_active_ms: LaneArray<Option<i32>>,
    /// 各レーンの HCN DAMAGE(減衰中) タイマー経過 ms。
    /// beatoraja の TIMER_HCN_DAMAGE (skin timer 270..=277 / 280..=287) に渡る。
    pub hcn_damage_ms: LaneArray<Option<i32>>,
    /// 右下に常時表示するオーバーレイ文字列。
    pub overlay: OverlaySnapshot,
    /// `#STAGEFILE` テクスチャがロード済みなら true。
    pub stagefile_background: bool,
    /// ロード済み `#STAGEFILE` の画像サイズ。
    pub stagefile_image_size: Option<crate::skin::SkinImageSize>,
    /// Play中だけruntime image 100を置き換える画像。他のシーンは `#STAGEFILE` のまま。
    pub stagefile_override: Option<crate::skin::SkinBgaFrame>,
    /// `#BACKBMP` テクスチャがロード済みなら true (BGA より下に描画)。
    pub backbmp_background: bool,
    /// BMS `#TEXT` / チャネル #99 で表示する譜面テキスト (BMZ text 20100)。
    /// 毎フレームの snapshot 複製で文字列を複製しないよう譜面のイベントと共有する。
    pub chart_text: std::sync::Arc<str>,
    /// 直近のチャネル #99 イベントからの譜面時間 ms (BMZ timer 20102)。最初のイベント前は None。
    pub chart_text_event_elapsed_ms: Option<i32>,
    /// BMS `#TEXT00` のミス表示文字列 (BMZ text 20103)。未定義なら空。
    pub chart_miss_text: std::sync::Arc<str>,
    /// ミス表示開始からの経過 ms (BMZ timer 20105)。表示中だけ Some (option 20104)。
    /// 表示中は `chart_text` がミス表示文字列になる。
    pub chart_miss_text_elapsed_ms: Option<i32>,
    /// true なら、プレイスキンが譜面テキストを表示しないとき `chart_text` を左上の
    /// 汎用メッセージ欄へ出す。判定は同じフレームのスキン評価後に行う。
    pub chart_text_overlay: bool,
}

impl RenderSnapshot {
    /// A chartless placeholder needs a lane board, but has no source identity.
    pub fn layout_key_mode(&self) -> LayoutKeyMode {
        self.skin_attempt.keys.layout_key_mode()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitErrorRingSnapshot {
    pub values: [i64; bmz_gameplay::hit_error::HIT_ERROR_RING_LEN],
    pub times_ms: [i64; bmz_gameplay::hit_error::HIT_ERROR_RING_LEN],
    pub details: [bmz_gameplay::hit_error::HitDetail; bmz_gameplay::hit_error::HIT_ERROR_RING_LEN],
    pub sequence: u64,
    pub index: usize,
}

impl Default for HitErrorRingSnapshot {
    fn default() -> Self {
        Self {
            values: [bmz_gameplay::hit_error::HIT_ERROR_EMPTY;
                bmz_gameplay::hit_error::HIT_ERROR_RING_LEN],
            times_ms: [0; bmz_gameplay::hit_error::HIT_ERROR_RING_LEN],
            details: [bmz_gameplay::hit_error::HitDetail::default();
                bmz_gameplay::hit_error::HIT_ERROR_RING_LEN],
            sequence: 0,
            index: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DisplayJudgeCounts {
    pub pgreat: u32,
    pub great: u32,
    pub good: u32,
    pub bad: u32,
    pub poor: u32,
    pub empty_poor: u32,
}

/// リザルト画面の Fast/Slow 内訳。
/// beatoraja の result.json で `ref` 410-424（fast/slow split）を埋めるために使う。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FastSlowJudgeCounts {
    pub fast_pgreat: u32,
    pub slow_pgreat: u32,
    pub fast_great: u32,
    pub slow_great: u32,
    pub fast_good: u32,
    pub slow_good: u32,
    pub fast_bad: u32,
    pub slow_bad: u32,
    pub fast_poor: u32,
    pub slow_poor: u32,
    pub fast_empty_poor: u32,
    pub slow_empty_poor: u32,
}

impl FastSlowJudgeCounts {
    pub fn fast_total(self) -> u32 {
        self.fast_great
            .saturating_add(self.fast_good)
            .saturating_add(self.fast_bad)
            .saturating_add(self.fast_poor)
            .saturating_add(self.fast_empty_poor)
    }

    pub fn slow_total(self) -> u32 {
        self.slow_great
            .saturating_add(self.slow_good)
            .saturating_add(self.slow_bad)
            .saturating_add(self.slow_poor)
            .saturating_add(self.slow_empty_poor)
    }
}

/// [`VisibleNote`] の種別。描画に使う画像を切り替えるために使う。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteVisualKind {
    Tap,
    LnStart,
    LnEnd,
    Invisible,
    /// The recorded press is independent of the chart note under its outline.
    ReplayInput(Option<(Judge, TimingSide)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisibleNote {
    pub lane: Lane,
    pub time: TimeUs,
    pub y: f32,
    pub alpha: f32,
    pub kind: NoteVisualKind,
    /// beatoraja の `Note.state` 相当。判定済みでも本来の時刻までは描画に残す。
    pub processed_judge: Option<Judge>,
    /// PMS の見逃しノーツ。判定時刻を過ぎた未判定/BAD/POOR の Tap で、
    /// 落下開始からの小節数 (0 以上。落下開始前は 0) を持つ。
    /// 描画は skin の `DST_NOTE2` で決め、`y` は既定 skin 用に `-fall` を入れる。
    pub pms_miss_fall: Option<f32>,
}

/// 画面上に見えている Mine ノーツ。座標系は [`VisibleNote`] と同じ。
#[derive(Debug, Clone, PartialEq)]
pub struct VisibleMine {
    pub lane: Lane,
    pub time: TimeUs,
    pub y: f32,
    pub alpha: f32,
    pub damage: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisibleFreeZone {
    pub lane: Lane,
    pub head_y: f32,
    pub tail_y: f32,
    pub alpha: f32,
}

/// ロングノート胴体の表示状態。beatoraja `drawLongNote` の longImage 選択に対応。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongBodyState {
    /// 非アクティブ（接近中など）。longImage\[3\] (LN/CN) / \[7\] (HCN)。
    Inactive,
    /// HEAD 判定済みで処理中 (`processing == pair`)。longImage\[2\] / \[6\]。
    Processing,
    /// HCN passing 中で inclease（押下していて回復中）。longImage\[8\]。
    HcnActive,
    /// HCN passing 中で離している（減衰中）。longImage\[9\]。
    HcnDamage,
}

impl LongBodyState {
    /// LN/CN 用の 2 状態（押下中か否か）に縮退させる。
    pub fn is_processing(self) -> bool {
        self == Self::Processing
    }
}

/// 画面上に見えているロングノートの胴体。
/// `head_y` は判定ライン側（手前）、`tail_y` は終端側（奥）。
/// どちらも `VisibleNote::y` と同じ正規化座標（0.0=判定ライン, 1.0=最奥）で、
/// 可視範囲 [0.0, 1.0] にクランプ済み。`head_y <= tail_y` が保証される。
#[derive(Debug, Clone, PartialEq)]
pub struct VisibleLongNote {
    pub lane: Lane,
    pub mode: LongNoteMode,
    pub head_y: f32,
    pub tail_y: f32,
    /// CONSTANT の表示境界で胴体を打ち切り、実際の終端がまだ見えていない。
    pub tail_clipped: bool,
    pub alpha: f32,
    /// 胴体の表示状態。胴体画像の切り替えに使う。
    pub body_state: LongBodyState,
}

impl VisibleLongNote {
    pub(crate) fn show_tail_cap(&self, show_ln_tail: bool) -> bool {
        !self.tail_clipped
            && self.tail_y < 1.0
            && (show_ln_tail || !matches!(self.mode, LongNoteMode::Ln | LongNoteMode::Hln))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayJudgement {
    pub lane: Lane,
    pub judge: Judge,
    /// `None` = FAST/SLOW 表示なし（Auto・閾値以内の PGREAT、入力時差のない判定列）。
    pub side: Option<TimingSide>,
    pub text: String,
    pub combo: u32,
    pub delta_us: i64,
    /// 判定表示・コンボ・ボムの開始時刻。実入力の判定用オフセットを含まない。
    pub time: TimeUs,
    /// ノートを押さずに通過した見逃し判定（Poor）。
    /// このとき「打鍵」は発生していないのでキービームやボム演出は不要。
    pub is_miss: bool,
    /// PGREAT の閾値以内、または入力時差のない判定列では ±ms 表示 (ref 525..527) を隠す。
    pub timing_ms_suppressed: bool,
}

impl DisplayJudgement {
    /// FAST/SLOW表示に使う方向。判定詳細、Scratch／鍵盤別、ref 19170で共有する。
    /// 採点上はジャストにも side が割り当てられるが、誤差0 µsのPGREATは方向なしとする。
    pub fn display_timing_sign(&self) -> Option<i8> {
        if self.judge == Judge::PGreat && self.delta_us == 0 {
            return None;
        }
        self.side.map(|side| match side {
            TimingSide::Fast => 1,
            TimingSide::Slow => -1,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayInput {
    pub lane: Lane,
    pub time: TimeUs,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisibleBarLine {
    pub time: TimeUs,
    pub y: f32,
    pub alpha: f32,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayBgaFrame {
    pub texture_id: u32,
    pub width: f32,
    pub height: f32,
    pub tint_r: f32,
    pub tint_g: f32,
    pub tint_b: f32,
    pub tint_a: f32,
    /// 動画 BGA フレームかどうか。beatoraja は動画 Layer に対して
    /// `layer.frag` (黒クロマキー) ではなく `ffmpeg.frag` を使うため、
    /// Layer/Layer2 でも動画ならクロマキーを適用しない。
    pub is_video: bool,
}

impl DisplayBgaFrame {
    pub fn opaque(texture_id: u32, width: f32, height: f32) -> Self {
        Self {
            texture_id,
            width,
            height,
            tint_r: 1.0,
            tint_g: 1.0,
            tint_b: 1.0,
            tint_a: 1.0,
            is_video: false,
        }
    }

    pub fn opaque_video(texture_id: u32, width: f32, height: f32) -> Self {
        Self { is_video: true, ..Self::opaque(texture_id, width, height) }
    }
}
