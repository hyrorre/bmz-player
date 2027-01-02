use anyhow::{Result, bail};
use bmz_audio::clock::AudioClock;
use bmz_audio::engine::AudioEngine;
use bmz_audio::ffmpeg_loader::FfmpegSampleLoader;
use bmz_audio::loader::{
    LoadedSampleReport, ParallelSampleDecode, SampleLoader, load_chart_samples,
};
use bmz_audio::loudness::{
    LoudnessAnalysis, analyze_chart_loudness, play_normalization_gain_for_analysis,
};
#[cfg(test)]
use bmz_chart::import::import_bms_chart;
use bmz_chart::import::{BmsRandomSource, ImportResult};
use bmz_chart::model::{
    LongNoteMode, LongNotePair, NoteEvent, NoteKind, PlayableChart, SoundEvent, TimingEventKind,
};
use bmz_chart::start_margin::apply_start_note_margin;
use bmz_core::clear::GaugeType;
use bmz_core::ids::NoteId;
use bmz_core::key_mode::{KeyTransformation, PlayKeyModes};
use bmz_core::key_mode::{RuleKeyMode, SourceKeyMode};
use bmz_core::lane::{KeyMode, LANE_COUNT, Lane};
use bmz_core::time::TimeUs;
use bmz_gameplay::autoplay::AutoplayController;
use bmz_gameplay::gauge::{
    GaugeAutoShiftMode, GaugeCarryValue, GaugeProperty, GaugeState, LegacyCourseType,
    gauge_total_for_chart_and_rule_mode,
};
use bmz_gameplay::hit_error::HitErrorRing;
use bmz_gameplay::input::backend::{InputBackend, NullInputBackend};
use bmz_gameplay::input::bounce::InputBounceFilter;
use bmz_gameplay::input::system::InputSystem;
use bmz_gameplay::input::translator::DefaultInputTranslator;
use bmz_gameplay::judge::engine::JudgeEngine;
use bmz_gameplay::judge::model::JudgeAlgorithm;
use bmz_gameplay::judge::window::{
    replay_judge_windows_for_keymode_and_rule_mode, scale_judge_windows_for_playback_rate,
};
use bmz_gameplay::replay::{ReplayPlayer, ReplayRecorder};
use bmz_gameplay::rule::RuleMode;
use bmz_gameplay::score::{ScoreState, scored_note_count};
use bmz_gameplay::session::{
    AssistRuntime, AutoKeysoundScheduler, BgmScheduler, FloatingPolicy, GameSession, HispeedMode,
    InputOffsetAutoAdjustState, PlaySkinOffset, PlayState, judge_percent_for_play,
};
use std::sync::Arc;

use crate::config::play::{
    audio_mix_from_profile, bottom_shiftable_gauge_from_config, gauge_auto_shift_from_config,
    gauge_type_from_config, input_bounce_config_from_profile, lane_binding_for_chart_with_slots,
    lane_unit_to_f32, play_offsets_from_profile_for_mode,
};
#[cfg(test)]
use crate::config::profile_config::LaneEffectConfig;
use crate::config::profile_config::{
    AssistOptionConfig, BaseHispeedConfig, BgaExpandConfig, BgaModeConfig, FloatingPolicyConfig,
    JudgeAlgorithmConfig, KeyModeConversionConfig, PlayModeConfig, ProfileConfig,
    SRandomCorrectionConfig, SevenToNinePattern, SevenToNineRuleMode, SevenToNineType,
};
use crate::input::gamepad::GamepadSlotMap;
use crate::ln_policy::{
    ChartLnProfile, LnPolicySetting, apply_score_ln_policy_to_chart, course_score_ln_policy,
    played_ln_mode,
};
use crate::random_option_seed::{JavaRandom, RandomOptionSeed, RandomOptionSeeds};
use crate::screens::practice::{
    PracticeGaugeType, PracticeProperty, apply_practice_property, apply_practice_start_gauge,
};
use crate::select_options::{
    ArrangeOption, DoubleOption, HsFixOption, ResolvedTarget, SessionMode, TargetOption,
};
use crate::skin_loader::play_skin_selection_for_session;
use crate::storage::library_db::ChartNormalizationAnalysis;
use crate::storage::library_db::LibraryDatabase;
use crate::storage::replay::{BeatorajaReplayLayout, RecordedBmzModifiers};
use crate::storage::score_db::ScoreKey;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SRandomScheme {
    /// BMZ's historical 40 ms correction, including its microsecond clock.
    Legacy40MsV1,
    /// Imported per-note shuffles use Java's integer millisecond clock,
    /// visible-note history and source/destination lane order.
    BeatorajaV1,
    #[default]
    Lm120HzV1,
    /// LR2: no interval threshold; only simultaneous notes and held long notes
    /// keep a lane busy.
    NoThresholdV1,
    /// OpenLR2's own placement (the S-RANDOM loop of `ParseBmsFile`), run by the chart loader
    /// from the replay's LR2 seed. The side is not arranged by BMZ: this value only records
    /// where its lanes came from, so a replay or a retry can ask for the same placement.
    OpenLr2V1,
}

/// Where the lane placement of a play under the LR2 rule comes from. A runtime value only: it is
/// not written to replays. Only [`Self::OpenLr2`] placements are sent to an IR.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Lr2PlacementOrigin {
    /// Not the LR2 rule, or the placement cannot be shown to be OpenLR2's.
    #[default]
    Unproven,
    /// A new play whose lanes are those OpenLR2 draws from the recorded `lr2_seed`.
    OpenLr2,
    /// A single-play chart with a 2P option other than NORMAL. OpenLR2 takes draws for it.
    SingleSecondOption,
    /// A single-play chart with notes on the 2P lanes, which OpenLR2 arranges and BMZ does not.
    SingleSecondNotes,
}

/// Whether a play takes OpenLR2's own S-RANDOM placement under the LR2 rule.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Lr2PlacementMode {
    /// A fresh play: every S-RANDOM side that can be placed as OpenLR2 does is, whatever the
    /// profile's S-RANDOM correction says. A side that cannot be keeps the correction's scheme.
    Auto,
    /// Only the sides whose recorded scheme is [`SRandomScheme::OpenLr2V1`] are placed;
    /// the others keep the scheme they were recorded with. The default, so that nothing
    /// that is not a fresh play changes.
    #[default]
    Recorded,
    /// The arrangement was copied from another play (a battle target): a recorded
    /// [`SRandomScheme::OpenLr2V1`] asks for the placement as in `Recorded`, but a play that
    /// cannot take it (a mirrored copy, another rule, a chart OpenLR2 cannot place) falls back
    /// to BMZ's own S-RANDOM with a warning instead of failing to start.
    Copied,
}

#[derive(Debug)]
pub(crate) struct UnsupportedSRandomScheme(String);

impl std::fmt::Display for UnsupportedSRandomScheme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unsupported S-RANDOM scheme: {}", self.0)
    }
}

impl std::error::Error for UnsupportedSRandomScheme {}

impl SRandomScheme {
    pub const LEGACY_40MS_V1: &'static str = "legacy_40ms_v1";
    pub const BEATORAJA_V1: &'static str = "beatoraja_v1";
    pub const LM_120HZ_V1: &'static str = "lm_120hz_v1";
    pub const NO_THRESHOLD_V1: &'static str = "no_threshold_v1";
    pub const OPENLR2_V1: &'static str = "openlr2_v1";

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Legacy40MsV1 => Self::LEGACY_40MS_V1,
            Self::BeatorajaV1 => Self::BEATORAJA_V1,
            Self::Lm120HzV1 => Self::LM_120HZ_V1,
            Self::NoThresholdV1 => Self::NO_THRESHOLD_V1,
            Self::OpenLr2V1 => Self::OPENLR2_V1,
        }
    }

    /// Scheme recorded by a fresh play for the profile's S-RANDOM correction.
    pub const fn from_correction(correction: SRandomCorrectionConfig) -> Self {
        match correction {
            SRandomCorrectionConfig::Lr2 => Self::NoThresholdV1,
            SRandomCorrectionConfig::Beatoraja => Self::Legacy40MsV1,
            SRandomCorrectionConfig::Lm120Hz => Self::Lm120HzV1,
        }
    }

    pub fn from_persistent_str(value: &str) -> Result<Self> {
        match value {
            Self::LEGACY_40MS_V1 => Ok(Self::Legacy40MsV1),
            Self::BEATORAJA_V1 => Ok(Self::BeatorajaV1),
            Self::LM_120HZ_V1 => Ok(Self::Lm120HzV1),
            Self::NO_THRESHOLD_V1 => Ok(Self::NoThresholdV1),
            Self::OPENLR2_V1 => Ok(Self::OpenLr2V1),
            _ => bail!(UnsupportedSRandomScheme(value.to_owned())),
        }
    }
}

/// LR2ルールのコースで使うゲージ。ほかのルールでは無視する。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lr2CourseGauge {
    pub course: LegacyCourseType,
    pub gauge: GaugeType,
}

#[derive(Debug, Clone)]
pub struct PlaySessionOptions {
    pub local_battle: Option<Box<crate::local_battle::Player2Options>>,
    /// LR2 course gauge for this stage. Other rules ignore it.
    pub lr2_course: Option<Lr2CourseGauge>,
    /// Gauge recorded in the replay being played.
    pub replay_gauge: Option<GaugeType>,
    pub compare_rules: bool,
    /// Preload workers read archive chart assets into memory. Other callers import only the
    /// chart, so the window thread never decodes an archive.
    pub read_archive_assets: bool,
    /// The authoritative launch mode. Practice-specific runtime state is
    /// derived from this value instead of being configured independently.
    pub session_mode: SessionMode,
    pub autoplay: bool,
    /// Requested key-mode conversion. It becomes effective only for a
    /// compatible source chart and is mutually exclusive with battle modes.
    pub key_mode_conversion: KeyModeConversionConfig,
    pub seven_to_nine_pattern: SevenToNinePattern,
    pub seven_to_nine_type: SevenToNineType,
    pub seven_to_nine_rule_mode: SevenToNineRuleMode,
    /// Imported placements differ from native BMZ scratch handling.
    pub beatoraja_replay_layout: Option<BeatorajaReplayLayout>,
    /// Explicitly disables score/lamp/replay/IR persistence without presenting
    /// the session as practice or autoplay.
    pub score_save_disabled: bool,
    /// Base chart rate for this session, clamped by `bmz-audio`.
    /// Fresh plays derive it from LR2 FREQ (50..=200). FREQ below 0 disables
    /// persistence, FREQ above 0 stays score eligible. Practice sets its own
    /// rate. Practice and Viewer never save scores.
    pub playback_rate_percent: u16,
    /// LR2 FREQ semitones behind `playback_rate_percent`. 0 for Practice and
    /// replays recorded before FREQ existed.
    pub freq_semitones: i8,
    pub freq_audio_mode: bmz_core::freq::FreqAudioMode,
    pub assist: AssistOptionConfig,
    pub bmz_modifier_seed: Option<i64>,
    /// 譜面変換時に確定した実効 assist。preload 後に内部で設定する。
    pub assist_runtime: AssistRuntime,
    pub replay_player: Option<ReplayPlayer>,
    /// External Viewer replay seeks are available independently of the in-game controls.
    pub viewer_replay_seek: bool,
    /// `SessionMode::GBattle` opponent. Preload builds a separately arranged
    /// opponent chart and gameplay advances this replay without taking over
    /// the primary input lanes.
    pub battle_opponent: Option<BattleOpponentOptions>,
    /// A local MYBEST can retain both DP lane seeds but lack the original LR2 branch seed.
    pub battle_uses_stored_flip_seeds: bool,
    /// An IR opponent with no usable seed cannot fall back to autoplay.
    pub require_battle_ghost: bool,
    /// Preload-only output consumed by `build_game_session*`.
    pub opponent_chart: Option<Arc<PlayableChart>>,
    pub player2_assist: Option<AssistRuntime>,
    pub sample_rate: u32,
    pub gauge_override: Option<GaugeType>,
    /// G-BATTLE opponent gauge reconstructed from the selected IR score.
    pub opponent_gauge_override: Option<GaugeType>,
    pub gauge_auto_shift: GaugeAutoShiftMode,
    pub bottom_shiftable_gauge: GaugeType,
    pub arrange: ArrangeOption,
    pub arrange_2p: ArrangeOption,
    pub double_option: DoubleOption,
    pub hs_fix: HsFixOption,
    pub target: TargetOption,
    pub resolved_target: Option<ResolvedTarget>,
    /// beatoraja-compatible 24-bit RANDOM option seed for the 1P side.
    pub arrange_seed: Option<i64>,
    /// beatoraja-compatible 24-bit RANDOM option seed for the 2P side.
    pub arrange_seed_2p: Option<i64>,
    /// Fresh play 用 Random Trainer seed。7K の通常 RANDOM だけで 1P seed より優先する。
    pub random_trainer_seed: Option<i64>,
    /// Replay v3 and older used one unrestricted i64 seed with SplitMix64.
    pub legacy_arrange_seed: bool,
    /// S-RANDOM algorithm generation, independent from the arrange RNG scheme.
    pub s_random_scheme: SRandomScheme,
    /// Optional 2P S-RANDOM generation for mixed ghost/replay arrangements.
    pub s_random_scheme_2p: Option<SRandomScheme>,
    /// H-RANDOM/ALL-SCR key-lane threshold. Fresh plays record
    /// [`DEFAULT_H_RANDOM_THRESHOLD_MS`]; `None` only comes from replays made
    /// before the value was recorded and keeps BMZ's historical 100 ms H-RANDOM.
    pub h_random_threshold_ms: Option<u32>,
    /// Independent seed used only while selecting BMS `#RANDOM` branches.
    pub bms_random_seed: Option<u64>,
    /// LR2 seed of a battle target. `#RANDOM` is resolved as LR2 does, and RANDOM
    /// takes its lanes from the same LR2 sequence when a pattern has not been recorded.
    pub lr2_seed: Option<u32>,
    /// Reflect the copied layout after resolving the LR2 branch and lane sequence.
    pub mirror_lr2_arrangement: bool,
    /// The arrangement is a copied one turned over (RIVALCHART MIRROR).
    pub mirrored_copy: bool,
    /// The seeds were given (`--seed`), not drawn for this play.
    pub seed_fixed: bool,
    /// Whether this play takes OpenLR2's S-RANDOM placement by itself (a fresh play) or only
    /// where the recorded scheme asks for it.
    pub lr2_placement: Lr2PlacementMode,
    /// Recorded `#RANDOM` decisions, in source order, for exact replay.
    pub bms_random_choices: Option<Vec<i32>>,
    /// Recorded `#SWITCH` decisions, in source order, for exact replay.
    pub bms_switch_choices: Option<Vec<u64>>,
    pub arrange_pattern: Option<Vec<u8>>,
    /// Reject a missing replay layout instead of drawing a new seed after LR2 resolution.
    pub require_recorded_arrangement: bool,
    /// Use the previously applied layout while still resolving the chart's branches.
    pub reuse_applied_arrangement: bool,
    /// A rescan can assign the same library ID to a different chart before retry.
    pub retry_chart_sha256: Option<[u8; 32]>,
    /// Reproduce the source reader used by the recording, including its clock and layout.
    pub lr2_read_version: bmz_chart::import::Lr2ReadVersion,
    /// When set, overrides the gauge's starting value.  Used to carry the
    /// gauge between charts during a course.
    pub initial_gauge_value: Option<f32>,
    /// Per-gauge starting values for course carry.  This preserves auto-shift
    /// gauges independently, so depleted higher gauges stay depleted.
    pub initial_gauge_values: Option<Vec<GaugeCarryValue>>,
    /// Course-mode combo carried from the previous chart. Score storage still
    /// starts from zero; this affects rendered combo/max combo only.
    pub initial_course_combo: Option<u32>,
    /// Course judge constraint forwarded from CourseJudgeConstraint.
    /// `NoGood` zeroes the good window, `NoGreat` zeroes great and good
    /// windows; the next judge band kicks in immediately.
    pub judge_constraint: bmz_core::course::CourseJudgeConstraint,
    /// Suppress the second setting only when it would change the shared PMS table.
    pub course_blocks_pms_second: bool,
    /// Course speed constraint. `NoSpeed` overrides the session-only lane
    /// presentation while preserving the player's saved lane settings.
    pub speed_constraint: bmz_core::course::CourseSpeedConstraint,
    /// Course-forced long-note mode (Ln/Cn/Hcn).  `None` keeps the chart's
    /// declared mode.
    pub ln_mode_override: Option<bmz_chart::model::LongNoteMode>,
    pub ln_policy_setting: LnPolicySetting,
    pub rule_mode: RuleMode,
    /// 段位ゲージ用の `GaugeProperty` 上書き。コース時に
    /// `apply_course_constraints` が `CourseGaugeConstraint::Lr2/Keys5/...` を
    /// 解釈して設定する。`None` の場合はチャートの `KeyMode` から自動推定する。
    pub gauge_property: Option<GaugeProperty>,
    /// 論理 `gamepad1`/`gamepad2` → 物理 gilrs id の対応。プレイ開始時に固定する。
    pub gamepad_slots: GamepadSlotMap,
}

#[derive(Debug, Clone)]
pub struct BattleOpponentOptions {
    pub bmz_chart_modifiers: Option<RecordedBmzModifiers>,
    pub ghost: Option<std::sync::Arc<[bmz_core::judge::Judge]>>,
    pub replay_player: Option<ReplayPlayer>,
    pub replay_judge_rate_percent: u16,
    pub gauge: Option<GaugeType>,
    pub arrange: ArrangeOption,
    pub arrange_2p: ArrangeOption,
    pub double_option: DoubleOption,
    pub arrange_seed: Option<i64>,
    pub arrange_seed_2p: Option<i64>,
    pub legacy_arrange_seed: bool,
    /// rianIR-compatible packed side seeds. Expanded after the source key mode
    /// is known during preload.
    pub packed_seed: Option<i64>,
    /// LR2 seed (`0..=0x7ffe`). See [`PlaySessionOptions::lr2_seed`].
    pub lr2_seed: Option<u32>,
    pub bms_random_choices: Option<Vec<i32>>,
    pub bms_switch_choices: Option<Vec<u64>>,
    pub arrange_pattern: Option<Vec<u8>>,
    pub s_random_scheme: SRandomScheme,
    pub s_random_scheme_2p: Option<SRandomScheme>,
    pub h_random_threshold_ms: Option<u32>,
    /// The opponent's own clock for a dynamic `#CONDITIONAL` chart: see
    /// `PlaySessionOptions::lr2_read_version`. From the opponent's replay.
    pub lr2_read_version: bmz_chart::import::Lr2ReadVersion,
}

/// The key options a play was prepared with, whether or not they apply to the keys of its chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RequestedKeyOptions {
    pub key_mode_conversion: KeyModeConversionConfig,
    pub seven_to_nine_pattern: SevenToNinePattern,
    pub seven_to_nine_type: SevenToNineType,
    pub seven_to_nine_rule_mode: SevenToNineRuleMode,
    pub double_option: DoubleOption,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppliedArrange {
    /// Original file mode captured before any conversion or battle expansion.
    /// Runtime provenance only; this is not added to existing replay formats.
    pub source_key_mode: Option<SourceKeyMode>,
    pub arrange: ArrangeOption,
    pub arrange_2p: ArrangeOption,
    pub double_option: DoubleOption,
    /// 1P option seed. New plays always use the beatoraja 24-bit range.
    pub seed: Option<i64>,
    /// Independent 2P option seed for DP charts.
    pub seed_2p: Option<i64>,
    /// True only when replaying the pre-v4 SplitMix64 seed format.
    pub legacy_seed: bool,
    /// S-RANDOM algorithm generation actually used for this chart.
    pub s_random_scheme: SRandomScheme,
    /// 2P generation for DP charts. `None` means this is an SP chart.
    pub s_random_scheme_2p: Option<SRandomScheme>,
    pub h_random_threshold_ms: Option<u32>,
    /// Seed of the LR2 resolver used to import the chart, including its branch semantics.
    pub lr2_seed: Option<u32>,
    /// Whether the lanes are OpenLR2's for `lr2_seed`.
    pub lr2_placement: Lr2PlacementOrigin,
    /// BMS `#RANDOM` decisions applied before the arrange modifier.
    pub bms_random_choices: Vec<i32>,
    /// BMS `#SWITCH` decisions applied before the arrange modifier.
    pub bms_switch_choices: Vec<u64>,
    pub pattern: Option<Vec<u8>>,
    /// Both SP permutations in DP display coordinates. Keep `pattern` in
    /// original SP coordinates for replay and same-layout retry.
    pub(crate) local_display_pattern: Option<Vec<u8>>,
    /// The lane pattern omits a DP side that was arranged per note.
    pub(crate) pattern_is_partial: bool,
    /// The second option of a single play affects the 1P lanes through RNG draws
    /// or the shared PMS table. Keep it when saving a battle replay.
    pub(crate) draws_for_2p: bool,
    /// AUTO SCRATCH played notes of this chart. Told to an arena room; not part of the replay.
    pub(crate) auto_scratch_applied: bool,
    /// What the play asked for, where the fields below hold what was applied. The library can list
    /// other keys than LR2 reads, and a start is prepared and keyed by the listed ones: a retry
    /// asks for the same again. A replay's own start is in here, not the selection behind it.
    pub(crate) requested_keys: Option<RequestedKeyOptions>,
    /// Key-mode conversion actually applied to the source chart.
    pub key_mode_conversion: KeyModeConversionConfig,
    pub seven_to_nine_pattern: SevenToNinePattern,
    pub seven_to_nine_type: SevenToNineType,
    pub seven_to_nine_rule_mode: SevenToNineRuleMode,
    pub beatoraja_replay_layout: Option<BeatorajaReplayLayout>,
    pub bmz_chart_modifiers: Option<RecordedBmzModifiers>,
    /// LR2 FREQ the session actually played at. Recorded into replays.
    pub freq_semitones: i8,
    pub freq_audio_mode: bmz_core::freq::FreqAudioMode,
}

impl AppliedArrange {
    pub(crate) fn display_pattern(&self) -> &[u8] {
        self.local_display_pattern.as_deref().or(self.pattern.as_deref()).unwrap_or_default()
    }

    pub(crate) fn skin_keys(&self, modes: PlayKeyModes) -> bmz_render::snapshot::SkinKeyState {
        bmz_render::snapshot::SkinKeyState::Resolved(bmz_render::snapshot::SkinPlayKeys {
            modes,
            flip: self.double_option == DoubleOption::Flip,
            seven_to_nine_pattern: self.seven_to_nine_pattern.value(),
            seven_to_nine_type: self.seven_to_nine_type.value(),
        })
    }

    /// Whether notes on 2P were arranged by `arrange_2p`. In a single play (a G-BATTLE too) the
    /// value is not the 2P option the play was started with: that one is not applied to notes,
    /// but still decides how 1P is placed (OpenLR2's draws, or none with a 2P RANDOM-EX).
    pub(crate) fn arranges_second_side(&self) -> bool {
        self.source_key_mode.is_none_or(SourceKeyMode::is_double)
            || self.double_option.is_battle()
            || self.key_mode_conversion == KeyModeConversionConfig::SpToDp
    }

    pub const fn key_mode_converted(&self) -> bool {
        !matches!(self.key_mode_conversion, KeyModeConversionConfig::Off)
    }

    pub const fn score_persistence_disabled(&self) -> bool {
        // Imported chart changes and pre-RANDOM scratch removal cannot
        // be published as native arrangements on retry.
        BeatorajaReplayLayout::disables_saving(self.beatoraja_replay_layout, self.double_option)
            || self.key_mode_conversion.score_persistence_disabled(self.seven_to_nine_rule_mode)
    }

    pub const fn seven_to_six(&self) -> bool {
        matches!(self.key_mode_conversion, KeyModeConversionConfig::SevenToSix)
    }

    pub const fn seven_to_eight(&self) -> bool {
        matches!(self.key_mode_conversion, KeyModeConversionConfig::SevenToEight)
    }
}

impl AppliedArrange {
    pub fn packed_beatoraja_seed_from_sides(&self) -> Option<i64> {
        // A fixed layout on just one side may be impossible to express as a seed.
        // Never turn an incomplete DP seed into an SP seed in course history or IR.
        if self.legacy_seed
            || (self.seed_2p.is_none()
                && (self.source_key_mode.is_some_and(SourceKeyMode::is_double)
                    || self.double_option.is_battle()))
        {
            return None;
        }
        let p1 = RandomOptionSeed::new(u32::try_from(self.seed?).ok()?)?;
        let seeds = if let Some(seed_2p) = self.seed_2p {
            let p2 = RandomOptionSeed::new(u32::try_from(seed_2p).ok()?)?;
            RandomOptionSeeds::double(p1, p2)
        } else {
            RandomOptionSeeds::single(p1)
        };
        i64::try_from(seeds.pack()).ok()
    }

    pub fn packed_beatoraja_seed(&self, key_mode: RuleKeyMode) -> Option<i64> {
        if self.legacy_seed {
            return None;
        }
        let packed = self.packed_beatoraja_seed_from_sides()?;
        let has_p2 = self.seed_2p.is_some();
        (has_p2 == key_mode.is_double()).then_some(packed)
    }
}

pub struct PreparedPlaySession {
    pub(crate) ir_source: Option<std::path::PathBuf>,
    pub(crate) assist_options: AssistOptionConfig,
    pub session: GameSession,
    pub(crate) seek_options: Option<Box<PlaySessionOptions>>,
    pub skin_attempt: bmz_render::snapshot::SkinAttemptState,
    pub source_ln_profile: ChartLnProfile,
    pub chart_length_ms: u64,
    pub audio: AudioEngine,
    pub sample_report: Vec<LoadedSampleReport>,
    pub render_snapshot_cache: crate::screens::play_snapshot::PlayRenderSnapshotCache,
    pub applied_arrange: AppliedArrange,
    pub score_key: ScoreKey,
    pub target_option: TargetOption,
    pub resolved_target: Option<ResolvedTarget>,
    pub practice_mode: bool,
    pub score_save_disabled: bool,
    pub playback_rate_percent: u16,
    /// In-memory entries of an archive chart. Held for the whole play so video BGA, which
    /// opens at its event, and retry read the same generation without touching the archive.
    pub archive_resources: Option<Arc<bmz_song_resource::SongResourceSet>>,
}

/// 譜面 parse・オプション適用までが完了し、WAV/BMP ロードを開始できる状態。
///
/// beatoraja の `BMSModel` と同様、メディアロード完了前から Play skin へ
/// 静的な譜面情報を供給するために main thread へ先行公開する。
#[derive(Debug, Clone)]
pub struct PreparedPlayChart {
    pub(crate) ir_source: Option<std::path::PathBuf>,
    pub chart: Arc<PlayableChart>,
    pub skin_attempt: bmz_render::snapshot::SkinAttemptState,
    pub source_ln_profile: ChartLnProfile,
    pub chart_length_ms: u64,
    pub render_snapshot_cache: crate::screens::play_snapshot::PlayRenderSnapshotCache,
    pub applied_arrange: AppliedArrange,
    pub score_key: ScoreKey,
    /// Inputs to chart transformation. The runtime mask alone cannot distinguish
    /// judge rates or whether scratch notes were moved to the background.
    pub(crate) assist_options: AssistOptionConfig,
    pub assist_runtime: AssistRuntime,
    pub score_save_disabled: bool,
    pub opponent_chart: Option<Arc<PlayableChart>>,
    pub player2_assist: Option<AssistRuntime>,
    /// In-memory entries of an archive chart. Held for the whole play so video BGA, which
    /// opens at its event, and retry read the same generation without touching the archive.
    pub archive_resources: Option<Arc<bmz_song_resource::SongResourceSet>>,
}

pub struct PreloadedPlaySession {
    pub(crate) ir_source: Option<std::path::PathBuf>,
    pub chart: Arc<PlayableChart>,
    pub skin_attempt: bmz_render::snapshot::SkinAttemptState,
    pub source_ln_profile: ChartLnProfile,
    pub chart_length_ms: u64,
    pub audio: AudioEngine,
    pub sample_report: Vec<LoadedSampleReport>,
    pub chart_normalization_gain: f32,
    pub render_snapshot_cache: crate::screens::play_snapshot::PlayRenderSnapshotCache,
    pub applied_arrange: AppliedArrange,
    pub score_key: ScoreKey,
    pub(crate) assist_options: AssistOptionConfig,
    pub assist_runtime: AssistRuntime,
    pub score_save_disabled: bool,
    pub opponent_chart: Option<Arc<PlayableChart>>,
    pub player2_assist: Option<AssistRuntime>,
    /// In-memory entries of an archive chart. Held for the whole play so video BGA, which
    /// opens at its event, and retry read the same generation without touching the archive.
    pub archive_resources: Option<Arc<bmz_song_resource::SongResourceSet>>,
}

impl PreparedPlayChart {
    /// A local play combines two native charts on the same DP board.
    pub(crate) fn key_modes(&self) -> PlayKeyModes {
        // Local play keeps each judge's chart in its native SP layout.
        // Other modes always use the actual chart, including after a re-read.
        if self.player2_assist.is_some()
            && let Some(modes) = self.skin_attempt.keys.modes()
        {
            return modes;
        }
        self.chart.metadata.key_modes
    }
}

impl PreloadedPlaySession {
    pub fn prepared_chart(&self) -> PreparedPlayChart {
        PreparedPlayChart {
            chart: Arc::clone(&self.chart),
            skin_attempt: self.skin_attempt,
            source_ln_profile: self.source_ln_profile,
            chart_length_ms: self.chart_length_ms,
            render_snapshot_cache: self.render_snapshot_cache.clone(),
            applied_arrange: self.applied_arrange.clone(),
            score_key: self.score_key,
            assist_options: self.assist_options,
            assist_runtime: self.assist_runtime,
            score_save_disabled: self.score_save_disabled,
            opponent_chart: self.opponent_chart.clone(),
            player2_assist: self.player2_assist,
            archive_resources: self.archive_resources.clone(),
            ir_source: self.ir_source.clone(),
        }
    }

    /// デコード済み PCM と変換済み譜面を共有し、再生状態だけを空にした
    /// 新しい preload を作る。Practice の反復開始で filesystem / FFmpeg の
    /// 再ロードを行わないための beatoraja `BMSResource` 相当の経路。
    pub fn clone_loaded_resources(&self) -> Self {
        Self {
            chart: Arc::clone(&self.chart),
            skin_attempt: self.skin_attempt,
            source_ln_profile: self.source_ln_profile,
            chart_length_ms: self.chart_length_ms,
            audio: self.audio.clone_loaded_samples(),
            sample_report: self.sample_report.clone(),
            chart_normalization_gain: self.chart_normalization_gain,
            render_snapshot_cache: self.render_snapshot_cache.clone(),
            applied_arrange: self.applied_arrange.clone(),
            score_key: self.score_key,
            assist_options: self.assist_options,
            assist_runtime: self.assist_runtime,
            score_save_disabled: self.score_save_disabled,
            opponent_chart: self.opponent_chart.clone(),
            player2_assist: self.player2_assist,
            archive_resources: self.archive_resources.clone(),
            ir_source: self.ir_source.clone(),
        }
    }
}

/// Only an imported layout may be converted. Preserve counts for direct chart
/// conversions too, even when there was no preload to capture them before assists.
fn prepare_key_transformation(
    chart: &mut PlayableChart,
    transformation: KeyTransformation,
) -> Option<PlayKeyModes> {
    if chart.metadata.key_modes.transformation() != KeyTransformation::Native {
        return None;
    }
    let modes = PlayKeyModes::try_new(chart.source_key_mode(), transformation)?;
    if chart.metadata.source_note_counts.is_none() {
        chart.metadata.source_note_counts = Some(bmz_gameplay::score::chart_note_counts(chart));
    }
    Some(modes)
}

impl PlaySessionOptions {
    fn playback_rule(&self, selected: RuleMode) -> RuleMode {
        self.replay_player.as_ref().and_then(|p| p.recorded_rule_mode).unwrap_or(selected)
    }

    pub(crate) fn chart_rule(&self) -> RuleMode {
        self.playback_rule(self.rule_mode)
    }
}

impl Default for PlaySessionOptions {
    fn default() -> Self {
        Self {
            local_battle: None,
            lr2_course: None,
            replay_gauge: None,
            compare_rules: false,
            read_archive_assets: false,
            session_mode: SessionMode::Normal,
            autoplay: false,
            key_mode_conversion: KeyModeConversionConfig::Off,
            seven_to_nine_pattern: SevenToNinePattern::default(),
            seven_to_nine_type: SevenToNineType::default(),
            seven_to_nine_rule_mode: SevenToNineRuleMode::default(),
            beatoraja_replay_layout: None,
            bmz_modifier_seed: None,
            score_save_disabled: false,
            playback_rate_percent: 100,
            freq_semitones: 0,
            freq_audio_mode: Default::default(),
            assist: AssistOptionConfig::default(),
            assist_runtime: AssistRuntime::default(),
            replay_player: None,
            viewer_replay_seek: false,
            battle_opponent: None,
            battle_uses_stored_flip_seeds: false,
            require_battle_ghost: false,
            opponent_chart: None,
            player2_assist: None,
            sample_rate: 48_000,
            gauge_override: None,
            opponent_gauge_override: None,
            gauge_auto_shift: GaugeAutoShiftMode::Off,
            bottom_shiftable_gauge: GaugeType::AssistEasy,
            arrange: ArrangeOption::Normal,
            arrange_2p: ArrangeOption::Normal,
            double_option: DoubleOption::Off,
            hs_fix: HsFixOption::Off,
            target: TargetOption::None,
            resolved_target: None,
            arrange_seed: None,
            arrange_seed_2p: None,
            random_trainer_seed: None,
            legacy_arrange_seed: false,
            s_random_scheme: SRandomScheme::default(),
            s_random_scheme_2p: None,
            h_random_threshold_ms: Some(DEFAULT_H_RANDOM_THRESHOLD_MS),
            bms_random_seed: None,
            lr2_seed: None,
            mirror_lr2_arrangement: false,
            mirrored_copy: false,
            seed_fixed: false,
            lr2_placement: Lr2PlacementMode::Recorded,
            bms_random_choices: None,
            bms_switch_choices: None,
            arrange_pattern: None,
            require_recorded_arrangement: false,
            reuse_applied_arrangement: false,
            retry_chart_sha256: None,
            lr2_read_version: Default::default(),
            initial_gauge_value: None,
            initial_gauge_values: None,
            initial_course_combo: None,
            judge_constraint: bmz_core::course::CourseJudgeConstraint::Normal,
            course_blocks_pms_second: false,
            speed_constraint: bmz_core::course::CourseSpeedConstraint::Free,
            ln_mode_override: None,
            ln_policy_setting: LnPolicySetting::AutoLn,
            rule_mode: RuleMode::Beatoraja,
            gauge_property: None,
            gamepad_slots: GamepadSlotMap::default(),
        }
    }
}

/// beatoraja's default `hranThresholdBPM = 120` expressed as
/// `ceil(15000 / BPM)` milliseconds. Fresh plays record this value so H-RANDOM,
/// ALL-SCR, 7K to 6K and 7K to 9K share one jack-avoidance threshold.
pub const DEFAULT_H_RANDOM_THRESHOLD_MS: u32 = 125;

/// H-RANDOM/ALL-SCR threshold for replays without a recorded value. Older BMZ
/// releases used 100 ms there, so the arrange must keep it to reproduce them.
pub(crate) const LEGACY_H_RANDOM_THRESHOLD_MS: u32 = 100;

#[path = "play_session/arrange/algorithm.rs"]
mod arrange_algorithm;
#[path = "play_session/arrange/lr2.rs"]
mod arrange_lr2;
#[path = "play_session/arrange/mirror.rs"]
mod arrange_mirror;
#[path = "play_session/arrange/permutation.rs"]
mod arrange_permutation;
#[path = "play_session/arrange/pipeline.rs"]
mod arrange_pipeline;
#[path = "play_session/arrange/rng.rs"]
mod arrange_rng;
mod build;
mod preload;
#[path = "play_session/seven_to_eight.rs"]
mod seven_to_eight;
#[path = "play_session/seven_to_nine.rs"]
mod seven_to_nine;
#[path = "play_session/seven_to_six.rs"]
mod seven_to_six;
#[path = "play_session/sp_to_dp.rs"]
mod sp_to_dp;

pub(crate) use arrange_mirror::{CopiedArrangement, mirror_copied_arrangement};
#[cfg(test)]
pub(crate) use arrange_pipeline::apply_double_option;
pub(crate) use arrange_pipeline::preview_arrange_pattern;
pub(crate) use arrange_pipeline::second_player_lane_mask;
#[cfg(test)]
pub(crate) fn expand_opponent_for_test(chart: &mut PlayableChart) {
    arrange_pipeline::apply_battle_double_option(chart, KeyTransformation::OpponentBattle);
    assert!(chart.metadata.key_modes.has_display_only_opponent());
}

pub use arrange_pipeline::{apply_arrange, apply_arrange_pair, generate_arrange_seed};
pub use build::{
    InitialSessionHispeed, apply_placeholder_session_visuals, build_game_session,
    build_game_session_with_input_backend, initial_session_hispeed,
};
pub(crate) use build::{
    beatoraja_chart_last_time, build_game_session_reusing_chart_index, judge_algorithm_from_config,
    main_bpm_for_chart,
};
pub(crate) use preload::arena_options;
pub use preload::{
    ScoredChartMetrics, build_audio_engine_for_chart, build_practice_prepared_from_preloaded,
    build_prepared_play_session_from_preloaded, load_game_session_for_chart,
    load_game_session_for_chart_with_input_backend, load_prepared_play_session_for_chart,
    load_prepared_play_session_for_chart_with_input_backend, load_source_chart_for_chart,
    preload_play_session_for_chart, preload_play_session_for_chart_with_callbacks,
    preload_play_session_for_chart_with_progress,
    preload_play_session_reloading_audio_with_progress, scored_chart_metrics_for_chart,
    scored_chart_metrics_from_prepared, scored_note_count_for_chart,
};
pub(crate) use preload::{
    load_play_session_for_chart_with_verified_bytes_and_callbacks,
    load_play_session_reloading_audio_with_progress,
    load_source_chart_for_chart_with_verified_bytes, preload_prepared_play_chart,
    prepare_play_chart, prepare_preloaded_play_audio,
};
pub use seven_to_eight::apply_seven_to_eight;
pub use seven_to_nine::{apply_seven_to_nine, seven_to_nine_replay_lane_projection};
pub use seven_to_six::{apply_seven_to_six, normalize_arrange_for_scratchless_conversion};
pub use sp_to_dp::apply_sp_to_dp;

use arrange_algorithm::*;
use arrange_lr2::*;
pub(crate) use arrange_lr2::{is_fixed_lr2_flip, is_lr2_s_random, supports_lr2_s_random};
pub(crate) use arrange_permutation::checked_lane_pattern;
use arrange_permutation::*;
use arrange_pipeline::*;
use arrange_rng::*;
#[cfg(test)]
use build::*;
#[cfg(test)]
use preload::*;

#[cfg(test)]
#[path = "play_session/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "play_session/archive_bench.rs"]
mod archive_bench;
