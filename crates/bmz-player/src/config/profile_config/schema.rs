use super::skin_ir::default_true;
use super::*;
use bmz_core::key_mode::InputKeyMode;
use bmz_core::key_mode::{KeyTransformation, PlayKeyModes, SourceKeyMode};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileConfig {
    #[serde(skip)]
    pub disk_revision: crate::config::save::ConfigRevision,
    #[serde(skip)]
    pub cli_play: Option<Box<(crate::cli::PlayOverrides, crate::cli::PlayOverrides)>>,
    pub version: u32,
    pub id: String,
    pub display_name: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub play: PlayDefaultsConfig,
    pub judge: JudgeConfig,
    pub lane: LaneViewConfig,
    /// Key-mode-specific play presentation settings. Lowercase keys match
    /// `InputKeyMode::play_map_key()` (`4k`, `5k`, ..., `14k`).
    #[serde(default)]
    pub play_mode: BTreeMap<String, PlayModeConfig>,
    /// `play` / `judge` / `lane` contain the editable mirror for this mode.
    /// Runtime-only so legacy callers can keep using the existing fields.
    #[serde(skip)]
    pub active_play_mode: InputKeyMode,
    /// Scoring follows the original chart even when the input layout changes.
    #[serde(default)]
    pub source_options: BTreeMap<String, SourceOptions>,
    #[serde(skip, default = "default_source_mode")]
    pub active_source_mode: SourceKeyMode,
    pub input: ProfileInputConfig,
    pub rival: RivalConfig,
    pub replay: ReplayConfig,
    #[serde(default)]
    pub ir: IrConfig,
    pub ui: UiConfig,
    pub audio_mix: AudioMixConfig,
    #[serde(default)]
    pub system_sound: SystemSoundConfig,
    #[serde(default)]
    pub skin: SkinConfig,
    #[serde(default)]
    pub select: SelectStateConfig,
    #[serde(default)]
    pub statistics: StatisticsConfig,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatisticsConfig {
    /// Local hour at which BMZ starts a new statistics day (0..=23).
    #[serde(default)]
    pub day_start_hour: u8,
}

/// 選曲画面の表示状態。キーモード・譜面難易度フィルターとソートを永続化する。
/// 値は app 層の各 enum の `as_str()` を文字列で保持し、
/// 読込時に未知の値なら既定へフォールバックする。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectStateConfig {
    /// Zero exits on a fresh ESC press at the select root.
    #[serde(default = "default_select_exit_hold_ms")]
    pub exit_hold_ms: u32,
    #[serde(default = "default_select_mode_filter")]
    pub mode_filter: String,
    #[serde(default = "default_select_difficulty_filter")]
    pub difficulty_filter: String,
    #[serde(default = "default_select_sort")]
    pub sort: String,
    /// Hours after registration during which LR2 skins use BAR_TITLE 1. Zero disables it.
    #[serde(default = "default_new_title_hours")]
    pub new_title_hours: u32,
    /// 難易度表のレベルフォルダ内で、表のレベルと譜面本来のレベルの
    /// どちらを選曲表示へ使うか。
    #[serde(default)]
    pub difficulty_table_level_display: DifficultyTableLevelDisplay,
    #[serde(default)]
    pub random_select: bool,
    #[serde(default)]
    pub random_select_no_play: bool,
    #[serde(default)]
    pub random_select_failed: bool,
    #[serde(default)]
    pub random_select_not_easy: bool,
    #[serde(default)]
    pub random_select_not_clear: bool,
    #[serde(default)]
    pub random_select_not_hard: bool,
    #[serde(default)]
    pub random_select_not_ex_hard: bool,
    #[serde(default)]
    pub random_select_not_full_combo: bool,
    #[serde(default)]
    pub random_mix: RandomMixConfig,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DifficultyTableLevelDisplay {
    #[default]
    Table,
    Chart,
}

/// LR2-style RANDOM MIX generation constraints.
///
/// Zero disables a bound. `stages = 0` selects 2..=4 stages randomly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RandomMixConfig {
    #[serde(default)]
    pub target_level: u32,
    #[serde(default)]
    pub max_level: u32,
    #[serde(default)]
    pub min_level: u32,
    #[serde(default = "default_random_mix_bpm_range")]
    pub bpm_range: u32,
    #[serde(default)]
    pub max_bpm: u32,
    #[serde(default)]
    pub min_bpm: u32,
    #[serde(default = "default_random_mix_stages")]
    pub stages: u32,
}

pub const fn default_random_mix_bpm_range() -> u32 {
    10
}

pub const fn default_random_mix_stages() -> u32 {
    5
}

impl Default for RandomMixConfig {
    fn default() -> Self {
        Self {
            target_level: 0,
            max_level: 0,
            min_level: 0,
            bpm_range: default_random_mix_bpm_range(),
            max_bpm: 0,
            min_bpm: 0,
            stages: default_random_mix_stages(),
        }
    }
}

pub fn default_select_mode_filter() -> String {
    "ALL".to_string()
}

pub fn default_select_sort() -> String {
    "TITLE".to_string()
}

pub const fn default_new_title_hours() -> u32 {
    24
}

pub fn default_select_difficulty_filter() -> String {
    "ALL".to_string()
}

impl SelectStateConfig {
    pub fn random_select_flags(&self) -> [bool; 8] {
        [
            self.random_select,
            self.random_select_no_play,
            self.random_select_failed,
            self.random_select_not_easy,
            self.random_select_not_clear,
            self.random_select_not_hard,
            self.random_select_not_ex_hard,
            self.random_select_not_full_combo,
        ]
    }
}

impl Default for SelectStateConfig {
    fn default() -> Self {
        Self {
            exit_hold_ms: default_select_exit_hold_ms(),
            mode_filter: default_select_mode_filter(),
            difficulty_filter: default_select_difficulty_filter(),
            sort: default_select_sort(),
            new_title_hours: default_new_title_hours(),
            difficulty_table_level_display: DifficultyTableLevelDisplay::default(),
            random_select: false,
            random_select_no_play: false,
            random_select_failed: false,
            random_select_not_easy: false,
            random_select_not_clear: false,
            random_select_not_hard: false,
            random_select_not_ex_hard: false,
            random_select_not_full_combo: false,
            random_mix: RandomMixConfig::default(),
        }
    }
}

pub const fn default_select_exit_hold_ms() -> u32 {
    1_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayDefaultsConfig {
    #[serde(default)]
    pub rule_mode: RuleMode,
    /// Explicit checkbox choices, including any choice masked by the current primary.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_rules: Vec<RuleMode>,
    #[serde(default)]
    pub ln_mode_policy: LnPolicySetting,
    /// Key-mode conversion applied before play. Unsupported source modes leave
    /// the chart unchanged and remain score-eligible.
    #[serde(default)]
    pub key_mode_conversion: KeyModeConversionConfig,
    /// Event 356 remembers the DOUBLE MIRROR scratch setting even when conversion is off.
    #[serde(default, skip_serializing_if = "is_false")]
    pub double_mirror_auto_scratch: bool,
    /// beatoraja `sevenToNinePattern` (1..=6). OFF is represented by
    /// `key_mode_conversion = "Off"`, so this value always remembers the last
    /// active placement.
    #[serde(default)]
    pub seven_to_nine_pattern: SevenToNinePattern,
    /// beatoraja `sevenToNineType` (0..=2).
    #[serde(default)]
    pub seven_to_nine_type: SevenToNineType,
    /// 7K to 9K conversion scoring rules. `7K` keeps the source chart's
    /// judgement/gauge rules and remains score eligible; `9K` uses PMS rules
    /// and disables every persistence path.
    #[serde(default)]
    pub seven_to_nine_rule_mode: SevenToNineRuleMode,
    /// Legacy BMZ profile migration field. New profiles use
    /// `key_mode_conversion = "SevenToSix"` and omit this field.
    #[serde(default, skip_serializing_if = "is_false")]
    pub seven_to_six: bool,
    pub gauge: GaugeTypeConfig,
    #[serde(default)]
    pub gauge_auto_shift: GaugeAutoShiftConfig,
    #[serde(default)]
    pub bottom_shiftable_gauge: BottomShiftableGaugeConfig,
    pub random: RandomOptionConfig,
    #[serde(default)]
    pub random2: RandomOptionConfig,
    /// Jack correction applied by S-RANDOM / S-RANDOM-EX on fresh plays.
    /// Replays keep the scheme they were recorded with.
    #[serde(default)]
    pub s_random_correction: SRandomCorrectionConfig,
    /// LR2 FREQ in semitones (`FREQ_SEMITONES_MIN..=FREQ_SEMITONES_MAX`).
    /// Negative values disable score persistence; DAN courses force 0.
    #[serde(default)]
    pub freq_semitones: i8,
    #[serde(default)]
    pub freq_audio_mode: bmz_core::freq::FreqAudioMode,
    #[serde(default)]
    pub double_option: DoubleOptionConfig,
    #[serde(default)]
    pub hs_fix: HsFixConfig,
    #[serde(default)]
    pub target: TargetOptionConfig,
    pub lane_effect: LaneEffectConfig,
    #[serde(default)]
    pub assist: AssistOptionConfig,
    /// beatoraja `PlayerConfig.guideSE` 相当。判定時に guide-*.wav を再生する。
    #[serde(default)]
    pub guide_se: bool,
    /// lr2oraja-endlessdream `PlayerConfig.noteretention` 相当。
    /// 未処理の通常ノートを判定ラインへ滞留させる。
    #[serde(default)]
    pub note_retention: bool,
    /// 選曲画面で選んだセッション全体のモード。
    ///
    /// 旧 profile の `auto_play` を読み込めるよう Option とし、None の場合だけ
    /// `auto_play` から Normal / Autoplay を復元する。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_mode: Option<SessionMode>,
    /// v0.1 系 profile / 設定 UI との互換用ミラー。
    /// 新規保存では `session_mode.primary_autoplay()` と同期する。
    pub auto_play: bool,
    #[serde(default = "default_bga_mode")]
    pub bga: BgaModeConfig,
    #[serde(default = "default_bga_expand")]
    pub bga_expand: BgaExpandConfig,
    /// Skin ghost display choice (OFF / A / B / C), independent of score ghosts.
    #[serde(default)]
    pub ghost_display: u8,
    #[serde(default = "default_misslayer_duration_ms")]
    pub misslayer_duration_ms: u32,
    /// Wait until five seconds after the last chart BGM/BGA placement.
    #[serde(default)]
    pub wait_all_notes_result: bool,
    #[serde(default)]
    pub hide_misslayer_on_good: bool,
    #[serde(default)]
    pub play_keysound_on_miss: bool,
    #[serde(default)]
    pub assist_easy_equal_damage: bool,
    /// E1+E2 長押し強制終了までの時間(ms)。beatoraja 既定 1000ms。
    #[serde(default = "default_play_exit_hold_ms")]
    pub play_exit_hold_ms: u32,
    /// LN / HLN モードでも終端 (tail) キャップを描画するか。
    /// beatoraja は LN モードで tail キャップを描画しないため既定 OFF。
    #[serde(default)]
    pub show_ln_tail_cap: bool,
    #[serde(default)]
    pub show_hidden_notes: bool,
    #[serde(default)]
    pub show_replay_inputs: bool,
    #[serde(default)]
    pub hide_auto_scratch_notes: bool,
    #[serde(default)]
    pub playback_seek_controls: bool,
    /// Before READY, a fresh E3 press aborts and rearranges (DifferentArrange quick retry).
    #[serde(default)]
    pub pre_start_e3_quick_retry: bool,
}

impl PlayDefaultsConfig {
    /// AUTO SCRATCH を切り替える。DP OPTION の BATTLE は AUTO SCRATCH 併用時に
    /// BATTLE AS として扱うため、LR2 の D-BATTLE と同じく両者を連動させる。
    pub fn set_auto_scratch(&mut self, enabled: bool) {
        self.assist.auto_scratch = enabled;
        self.double_option = self.double_option.with_auto_scratch(enabled);
    }
}

impl DoubleOptionConfig {
    /// BATTLE / BATTLE AS を AUTO SCRATCH の有無に合わせる。それ以外は変えない。
    pub const fn with_auto_scratch(self, auto_scratch: bool) -> Self {
        match self {
            Self::Battle | Self::BattleAutoScratch if auto_scratch => Self::BattleAutoScratch,
            Self::Battle | Self::BattleAutoScratch => Self::Battle,
            other => other,
        }
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum KeyModeConversionConfig {
    #[default]
    Off,
    SpToDp,
    SevenToNine,
    SevenToSix,
    /// Experimental 7K to 8K conversion that moves the scratch onto a free key lane.
    SevenToEight,
}

impl KeyModeConversionConfig {
    pub const VALUES: [Self; 5] =
        [Self::Off, Self::SpToDp, Self::SevenToNine, Self::SevenToSix, Self::SevenToEight];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::SpToDp => "SP TO DP",
            Self::SevenToNine => "7K TO 9K",
            Self::SevenToSix => "7K TO 6K",
            Self::SevenToEight => "7K TO 8K",
        }
    }

    pub(crate) const fn resolve(
        self,
        source: SourceKeyMode,
        rule: SevenToNineRuleMode,
    ) -> Option<PlayKeyModes> {
        let transformation = match self {
            Self::Off => return None,
            Self::SpToDp => KeyTransformation::SpToDp,
            Self::SevenToNine => KeyTransformation::SevenToNine {
                keep_seven_key_rules: matches!(rule, SevenToNineRuleMode::Keys7),
            },
            Self::SevenToSix => KeyTransformation::SevenToSix,
            Self::SevenToEight => KeyTransformation::SevenToEight,
        };
        PlayKeyModes::try_new(source, transformation)
    }

    pub const fn applies_to(self, source: SourceKeyMode) -> bool {
        self.resolve(source, SevenToNineRuleMode::Keys7).is_some()
    }

    pub const fn score_persistence_disabled(
        self,
        seven_to_nine_rule_mode: SevenToNineRuleMode,
    ) -> bool {
        match self {
            Self::Off => false,
            Self::SevenToNine => matches!(seven_to_nine_rule_mode, SevenToNineRuleMode::Keys9),
            Self::SpToDp | Self::SevenToSix | Self::SevenToEight => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum SevenToNinePattern {
    Sc1Key2To8 = 1,
    Sc1Key3To9 = 2,
    Sc2Key3To9 = 3,
    Sc8Key1To7 = 4,
    #[default]
    Sc9Key1To7 = 5,
    Sc9Key2To8 = 6,
}

impl SevenToNinePattern {
    pub const VALUES: [Self; 6] = [
        Self::Sc1Key2To8,
        Self::Sc1Key3To9,
        Self::Sc2Key3To9,
        Self::Sc8Key1To7,
        Self::Sc9Key1To7,
        Self::Sc9Key2To8,
    ];

    pub const fn value(self) -> u8 {
        self as u8
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sc1Key2To8 => "SC1 KEY2-8",
            Self::Sc1Key3To9 => "SC1 KEY3-9",
            Self::Sc2Key3To9 => "SC2 KEY3-9",
            Self::Sc8Key1To7 => "SC8 KEY1-7",
            Self::Sc9Key1To7 => "SC9 KEY1-7",
            Self::Sc9Key2To8 => "SC9 KEY2-8",
        }
    }
}

impl TryFrom<u8> for SevenToNinePattern {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::VALUES
            .into_iter()
            .find(|pattern| pattern.value() == value)
            .ok_or_else(|| format!("sevenToNinePattern must be in 1..=6, got {value}"))
    }
}

impl From<SevenToNinePattern> for u8 {
    fn from(value: SevenToNinePattern) -> Self {
        value.value()
    }
}

/// How S-RANDOM avoids same-lane repeats on fresh plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SRandomCorrectionConfig {
    /// LR2: no interval threshold. Only simultaneous notes and held long
    /// notes keep a lane busy.
    Lr2,
    /// beatoraja `SRAN_THRESHOLD`: avoid repeats of 40 ms or less.
    Beatoraja,
    /// BMZ LM-approximation 120 Hz logical-frame correction.
    #[default]
    Lm120Hz,
}

impl SRandomCorrectionConfig {
    pub const VALUES: [Self; 3] = [Self::Lr2, Self::Beatoraja, Self::Lm120Hz];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lr2 => "OFF (LR2)",
            Self::Beatoraja => "40MS (BEATORAJA)",
            Self::Lm120Hz => "LM 120HZ",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum SevenToNineType {
    #[default]
    Fixed = 0,
    NoMashing = 1,
    Alternation = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SevenToNineRuleMode {
    #[default]
    #[serde(rename = "7K")]
    Keys7,
    #[serde(rename = "9K")]
    Keys9,
}

impl SevenToNineRuleMode {
    pub const VALUES: [Self; 2] = [Self::Keys7, Self::Keys9];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Keys7 => "7K",
            Self::Keys9 => "9K (NO SAVE)",
        }
    }
}

impl SevenToNineType {
    pub const VALUES: [Self; 3] = [Self::Fixed, Self::NoMashing, Self::Alternation];

    pub const fn value(self) -> u8 {
        self as u8
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fixed => "FIXED",
            Self::NoMashing => "NO MASHING",
            Self::Alternation => "ALTERNATION",
        }
    }

    pub const fn next(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::Fixed, true) | (Self::Alternation, false) => Self::NoMashing,
            (Self::NoMashing, true) | (Self::Fixed, false) => Self::Alternation,
            (Self::Alternation, true) | (Self::NoMashing, false) => Self::Fixed,
        }
    }
}

impl TryFrom<u8> for SevenToNineType {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::VALUES
            .into_iter()
            .find(|kind| kind.value() == value)
            .ok_or_else(|| format!("sevenToNineType must be in 0..=2, got {value}"))
    }
}

impl From<SevenToNineType> for u8 {
    fn from(value: SevenToNineType) -> Self {
        value.value()
    }
}

pub const PLAY_EXIT_HOLD_MIN_MS: u32 = 0;
pub const PLAY_EXIT_HOLD_MAX_MS: u32 = 5_000;

pub fn default_play_exit_hold_ms() -> u32 {
    1_000
}

pub fn default_bga_mode() -> BgaModeConfig {
    BgaModeConfig::On
}

pub fn default_bga_expand() -> BgaExpandConfig {
    BgaExpandConfig::KeepAspect
}

pub fn default_misslayer_duration_ms() -> u32 {
    500
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum BgaModeConfig {
    On,
    Auto,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum BgaExpandConfig {
    Full,
    KeepAspect,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GaugeTypeConfig {
    AssistEasy,
    Easy,
    Normal,
    Hard,
    ExHard,
    /// Legacy in-development value. New configs should use `gauge_auto_shift`.
    AutoShift,
    Hazard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GaugeAutoShiftConfig {
    #[default]
    Off,
    Continue,
    HardToGroove,
    BestClear,
    SelectToUnder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum BottomShiftableGaugeConfig {
    #[default]
    AssistEasy,
    Easy,
    Normal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum RandomOptionConfig {
    #[default]
    Off,
    Mirror,
    Random,
    RRandom,
    SRandom,
    Spiral,
    HRandom,
    AllScratch,
    RandomEx,
    SRandomEx,
    FRandom,
    MFRandom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum DoubleOptionConfig {
    #[default]
    Off,
    Flip,
    Battle,
    #[serde(alias = "BattleAssist")]
    BattleAutoScratch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum HsFixConfig {
    #[default]
    Off,
    StartBpm,
    MinBpm,
    MaxBpm,
    MainBpm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TargetOptionConfig {
    #[default]
    None,
    RankA,
    RankAaMinus,
    RankAa,
    RankAaaMinus,
    RankAaa,
    RankMaxMinus,
    Max,
    RankNext,
    IrTop,
    IrNext,
    RivalTop,
    RivalNext,
    RivalIndex(u8),
}

impl TargetOptionConfig {
    pub fn as_persistent_str(self) -> String {
        match self {
            Self::None => "None".to_string(),
            Self::RankA => "RANK_A".to_string(),
            Self::RankAaMinus => "RANK_AA-".to_string(),
            Self::RankAa => "RANK_AA".to_string(),
            Self::RankAaaMinus => "RANK_AAA-".to_string(),
            Self::RankAaa => "RANK_AAA".to_string(),
            Self::RankMaxMinus => "RANK_MAX-".to_string(),
            Self::Max => "MAX".to_string(),
            Self::RankNext => "RANK_NEXT".to_string(),
            Self::IrTop => "IR_TOP".to_string(),
            Self::IrNext => "IR_NEXT".to_string(),
            Self::RivalTop => "RIVAL_TOP".to_string(),
            Self::RivalNext => "RIVAL_NEXT".to_string(),
            Self::RivalIndex(index) => format!("RIVAL_{index}"),
        }
    }

    fn from_persistent_str(value: &str) -> Self {
        match value {
            "None" | "NONE" | "Off" | "OFF" => Self::None,
            "RANK_A" | "A" => Self::RankA,
            "RANK_AA-" | "AA-" => Self::RankAaMinus,
            "RANK_AA" | "AA" | "Aa" => Self::RankAa,
            "RANK_AAA-" | "AAA-" => Self::RankAaaMinus,
            "RANK_AAA" | "AAA" | "Aaa" => Self::RankAaa,
            "RANK_MAX-" | "MAX-" => Self::RankMaxMinus,
            "MAX" | "Max" => Self::Max,
            "RANK_NEXT" | "RankNext" => Self::RankNext,
            "IR_TOP" | "IrTop" => Self::IrTop,
            "IR_NEXT" | "IrNext" => Self::IrNext,
            "RIVAL_TOP" | "RIVAL TOP" | "Rival" | "RivalTop" => Self::RivalTop,
            "RIVAL_NEXT" | "RIVAL NEXT" | "RivalNext" => Self::RivalNext,
            "B" | "C" | "D" | "E" => Self::RankA,
            other => other
                .strip_prefix("RIVAL_")
                .and_then(|index| index.parse::<u8>().ok())
                .filter(|&index| index > 0)
                .map(Self::RivalIndex)
                .unwrap_or_default(),
        }
    }
}

impl Serialize for TargetOptionConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.as_persistent_str())
    }
}

impl<'de> Deserialize<'de> for TargetOptionConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Ok(Self::from_persistent_str(&value))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum LaneEffectConfig {
    #[default]
    Off,
    Hidden,
    Sudden,
    HiddenSudden,
}

impl LaneEffectConfig {
    pub const fn sudden_enabled(self) -> bool {
        matches!(self, Self::Sudden | Self::HiddenSudden)
    }

    pub const fn hidden_enabled(self) -> bool {
        matches!(self, Self::Hidden | Self::HiddenSudden)
    }

    pub const fn from_enabled(sudden_enabled: bool, hidden_enabled: bool) -> Self {
        match (sudden_enabled, hidden_enabled) {
            (false, false) => Self::Off,
            (false, true) => Self::Hidden,
            (true, false) => Self::Sudden,
            (true, true) => Self::HiddenSudden,
        }
    }

    pub const fn with_sudden_enabled(self, enabled: bool) -> Self {
        Self::from_enabled(enabled, self.hidden_enabled())
    }

    pub const fn with_hidden_enabled(self, enabled: bool) -> Self {
        Self::from_enabled(self.sudden_enabled(), enabled)
    }
}

pub const EXTRA_NOTE_MAX_DEPTH: u8 = 16;

/// beatoraja `PlayerConfig` のアシスト設定。
///
/// 選曲画面の7トグルは同時に有効化できるため、旧来の単一 enum ではなく
/// 独立フラグと汎用 modifier mode を保持する。旧 profile の `None` /
/// `AutoScratch` / `LegacyNote` 文字列も [`Deserialize`] で受け付ける。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct AssistOptionConfig {
    #[serde(default)]
    pub expand_judge: bool,
    #[serde(default)]
    pub judge_area: bool,
    #[serde(default)]
    pub mark_note: bool,
    #[serde(default)]
    pub bpm_guide: bool,
    #[serde(default)]
    pub scroll_mode: AssistScrollMode,
    #[serde(default)]
    pub long_note_mode: AssistLongNoteMode,
    #[serde(default)]
    pub mine_mode: AssistMineMode,
    #[serde(default = "default_assist_judge_pgreat_rate")]
    pub key_pgreat_rate: u16,
    #[serde(default = "default_assist_judge_great_rate")]
    pub key_great_rate: u16,
    #[serde(default = "default_assist_judge_good_rate")]
    pub key_good_rate: u16,
    #[serde(default = "default_assist_judge_pgreat_rate")]
    pub scratch_pgreat_rate: u16,
    #[serde(default = "default_assist_judge_great_rate")]
    pub scratch_great_rate: u16,
    #[serde(default = "default_assist_judge_good_rate")]
    pub scratch_good_rate: u16,
    #[serde(default = "default_assist_long_note_margin_rate")]
    pub long_note_margin_rate: u16,
    #[serde(default = "default_assist_scroll_section")]
    pub scroll_section: u16,
    #[serde(default = "default_assist_scroll_rate")]
    pub scroll_rate: f64,
    #[serde(default = "default_assist_long_note_rate")]
    pub long_note_rate: f64,
    #[serde(default)]
    pub extra_note_type: u8,
    #[serde(default)]
    pub extra_note_depth: u8,
    #[serde(default)]
    pub extra_note_scratch: bool,
    /// LR2 / LR2oraja Endless Dream の AUTO SCRATCH。全譜面オプション適用後の
    /// スクラッチレーンを自動演奏する。
    #[serde(default)]
    pub auto_scratch: bool,
}

impl AssistOptionConfig {
    /// Replay playback can use these overlays independently of the recorded chart and judgement.
    pub(crate) fn replay_display_options(self) -> Self {
        Self { mark_note: self.mark_note, judge_area: self.judge_area, ..Self::default() }
    }

    pub fn flags(self) -> [bool; 7] {
        [
            self.expand_judge,
            self.scroll_mode == AssistScrollMode::Remove,
            self.judge_area,
            self.long_note_mode == AssistLongNoteMode::Remove,
            self.mark_note,
            self.bpm_guide,
            self.mine_mode == AssistMineMode::Remove,
        ]
    }

    pub fn any_enabled(self) -> bool {
        self.flags().into_iter().any(|enabled| enabled)
            || self.scroll_mode != AssistScrollMode::Off
            || self.long_note_mode != AssistLongNoteMode::Off
            || self.mine_mode != AssistMineMode::Off
            || self.extra_note_depth > 0
    }

    pub fn toggle_beatoraja_button(&mut self, button_id: i32) -> bool {
        match button_id {
            301 => self.expand_judge = !self.expand_judge,
            302 => {
                self.scroll_mode = if self.scroll_mode == AssistScrollMode::Remove {
                    AssistScrollMode::Off
                } else {
                    AssistScrollMode::Remove
                };
            }
            303 => self.judge_area = !self.judge_area,
            304 => {
                self.long_note_mode = if self.long_note_mode == AssistLongNoteMode::Remove {
                    AssistLongNoteMode::Off
                } else {
                    AssistLongNoteMode::Remove
                };
            }
            305 => self.mark_note = !self.mark_note,
            306 => self.bpm_guide = !self.bpm_guide,
            307 => {
                self.mine_mode = if self.mine_mode == AssistMineMode::Remove {
                    AssistMineMode::Off
                } else {
                    AssistMineMode::Remove
                };
            }
            _ => return false,
        }
        true
    }
}

impl Default for AssistOptionConfig {
    fn default() -> Self {
        Self {
            expand_judge: false,
            judge_area: false,
            mark_note: false,
            bpm_guide: false,
            scroll_mode: AssistScrollMode::Off,
            long_note_mode: AssistLongNoteMode::Off,
            mine_mode: AssistMineMode::Off,
            key_pgreat_rate: default_assist_judge_pgreat_rate(),
            key_great_rate: default_assist_judge_great_rate(),
            key_good_rate: default_assist_judge_good_rate(),
            scratch_pgreat_rate: default_assist_judge_pgreat_rate(),
            scratch_great_rate: default_assist_judge_great_rate(),
            scratch_good_rate: default_assist_judge_good_rate(),
            long_note_margin_rate: default_assist_long_note_margin_rate(),
            scroll_section: default_assist_scroll_section(),
            scroll_rate: default_assist_scroll_rate(),
            long_note_rate: default_assist_long_note_rate(),
            extra_note_type: 0,
            extra_note_depth: 0,
            extra_note_scratch: false,
            auto_scratch: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum AssistScrollMode {
    #[default]
    Off,
    Remove,
    Add,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum AssistLongNoteMode {
    #[default]
    Off,
    Remove,
    AddLn,
    AddCn,
    AddHcn,
    AddAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum AssistMineMode {
    #[default]
    Off,
    Remove,
    AddRandom,
    AddNear,
    AddBlank,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AssistOptionConfigRepr {
    Legacy(LegacyAssistOptionConfig),
    Current(AssistOptionConfigFields),
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
enum LegacyAssistOptionConfig {
    None,
    AutoScratch,
    LegacyNote,
}

#[derive(Deserialize, Default)]
struct AssistOptionConfigFields {
    #[serde(default)]
    expand_judge: bool,
    #[serde(default)]
    judge_area: bool,
    #[serde(default)]
    mark_note: bool,
    #[serde(default)]
    bpm_guide: bool,
    #[serde(default)]
    scroll_mode: AssistScrollMode,
    #[serde(default)]
    long_note_mode: AssistLongNoteMode,
    #[serde(default)]
    mine_mode: AssistMineMode,
    #[serde(default = "default_assist_judge_pgreat_rate")]
    key_pgreat_rate: u16,
    #[serde(default = "default_assist_judge_great_rate")]
    key_great_rate: u16,
    #[serde(default = "default_assist_judge_good_rate")]
    key_good_rate: u16,
    #[serde(default = "default_assist_judge_pgreat_rate")]
    scratch_pgreat_rate: u16,
    #[serde(default = "default_assist_judge_great_rate")]
    scratch_great_rate: u16,
    #[serde(default = "default_assist_judge_good_rate")]
    scratch_good_rate: u16,
    #[serde(default = "default_assist_long_note_margin_rate")]
    long_note_margin_rate: u16,
    #[serde(default = "default_assist_scroll_section")]
    scroll_section: u16,
    #[serde(default = "default_assist_scroll_rate")]
    scroll_rate: f64,
    #[serde(default = "default_assist_long_note_rate")]
    long_note_rate: f64,
    #[serde(default)]
    extra_note_type: u8,
    #[serde(default)]
    extra_note_depth: u8,
    #[serde(default)]
    extra_note_scratch: bool,
    #[serde(default)]
    auto_scratch: bool,
}

impl<'de> Deserialize<'de> for AssistOptionConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let repr = AssistOptionConfigRepr::deserialize(deserializer)?;
        Ok(match repr {
            AssistOptionConfigRepr::Legacy(LegacyAssistOptionConfig::LegacyNote) => {
                Self { long_note_mode: AssistLongNoteMode::Remove, ..Self::default() }
            }
            AssistOptionConfigRepr::Legacy(LegacyAssistOptionConfig::AutoScratch) => {
                Self { auto_scratch: true, ..Self::default() }
            }
            AssistOptionConfigRepr::Legacy(LegacyAssistOptionConfig::None) => Self::default(),
            AssistOptionConfigRepr::Current(fields) => Self {
                expand_judge: fields.expand_judge,
                judge_area: fields.judge_area,
                mark_note: fields.mark_note,
                bpm_guide: fields.bpm_guide,
                scroll_mode: fields.scroll_mode,
                long_note_mode: fields.long_note_mode,
                mine_mode: fields.mine_mode,
                key_pgreat_rate: fields.key_pgreat_rate.clamp(25, 400),
                key_great_rate: fields.key_great_rate.min(400),
                key_good_rate: fields.key_good_rate.min(400),
                scratch_pgreat_rate: fields.scratch_pgreat_rate.clamp(25, 400),
                scratch_great_rate: fields.scratch_great_rate.min(400),
                scratch_good_rate: fields.scratch_good_rate.min(400),
                long_note_margin_rate: fields.long_note_margin_rate.min(400),
                scroll_section: fields.scroll_section.clamp(1, 1024),
                scroll_rate: if fields.scroll_rate.is_finite() {
                    fields.scroll_rate.clamp(0.0, 1.0)
                } else {
                    default_assist_scroll_rate()
                },
                long_note_rate: if fields.long_note_rate.is_finite() {
                    fields.long_note_rate.clamp(0.0, 1.0)
                } else {
                    default_assist_long_note_rate()
                },
                extra_note_type: fields.extra_note_type,
                extra_note_depth: fields.extra_note_depth.min(EXTRA_NOTE_MAX_DEPTH),
                extra_note_scratch: fields.extra_note_scratch,
                auto_scratch: fields.auto_scratch,
            },
        })
    }
}

pub const fn default_assist_judge_pgreat_rate() -> u16 {
    400
}

pub const fn default_assist_judge_great_rate() -> u16 {
    400
}

pub const fn default_assist_judge_good_rate() -> u16 {
    100
}

pub const fn default_assist_long_note_margin_rate() -> u16 {
    100
}

pub const fn default_assist_scroll_section() -> u16 {
    4
}

pub const fn default_assist_scroll_rate() -> f64 {
    0.5
}

pub const fn default_assist_long_note_rate() -> f64 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JudgeConfig {
    pub input_offset_us: i64,
    #[serde(default)]
    pub visual_offset_us: i64,
    #[serde(default)]
    pub visual_offset_auto_adjust: bool,
    /// Which offset automatic timing adjustment moves.
    #[serde(default)]
    pub auto_adjust_target: AutoAdjustTarget,
    pub judge_algorithm: JudgeAlgorithmConfig,
    /// PGREATのFAST/SLOWを表示する最小誤差(ms)。0なら早い・遅い打鍵をすべて表示。
    #[serde(default)]
    pub fast_slow_display_threshold_ms: u32,
    /// FAST/SLOW を表示する判定範囲。PGREAT を除外するなど。
    #[serde(default)]
    pub fast_slow_display_scope: FastSlowDisplayScope,
}

/// 自動判定調整で動かすオフセット。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum AutoAdjustTarget {
    #[default]
    Visual,
    Input,
}

/// FAST/SLOW 表示モード。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum FastSlowDisplayScope {
    /// beatoraja 準拠。PGREAT は FAST/SLOW を表示せず、GREAT 以下は常時表示。
    /// fast_slow_display_threshold_ms は無視される。
    #[default]
    Auto,
    /// PGREAT は早い・遅い方向があり、誤差の絶対値が閾値以上のときに表示。
    /// 閾値0でも誤差0のPGREATは方向なし。GREAT以下は閾値の対象外。
    ThresholdMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum JudgeAlgorithmConfig {
    Combo,
    #[serde(alias = "Score")]
    Duration,
    Lowest,
}

impl JudgeAlgorithmConfig {
    /// beatoraja skin / launcher order.
    pub const ORDER: [Self; 3] = [Self::Combo, Self::Duration, Self::Lowest];

    pub const fn beatoraja_name(self) -> &'static str {
        match self {
            Self::Combo => "Combo",
            Self::Duration => "Duration",
            Self::Lowest => "Lowest",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaneViewConfig {
    /// Real-time ease-out movement duration after a hispeed change.
    #[serde(default = "default_hispeed_transition_ms")]
    pub hispeed_transition_ms: u32,
    #[serde(rename = "classic_hispeed", alias = "hispeed")]
    pub hispeed: f32,
    #[serde(default = "default_base_hispeed")]
    pub base_hispeed: BaseHispeedConfig,
    #[serde(default = "default_floating_policy")]
    pub floating_policy: FloatingPolicyConfig,
    #[serde(default = "default_normal_hispeed_level")]
    pub normal_hispeed_level: u8,
    /// Classic のプレイ中 HS 変更刻み。0.05..=1.0 の範囲で持つ。
    #[serde(default = "default_classic_hispeed_step", alias = "hispeed_step_nhs")]
    pub classic_hispeed_step: f32,
    /// Floating のプレイ中 HS 変更刻み。0.05..=1.0 の範囲で持つ。
    #[serde(default = "default_floating_hispeed_step", alias = "hispeed_step_fhs")]
    pub floating_hispeed_step: f32,
    /// プレイ中のE1+鍵盤によるHS変更の方式。Fixedは上の固定刻み、
    /// Ratioはプレイ開始時のHSに `hispeed_change_ratio` を掛けた量で変更する。
    #[serde(default)]
    pub hispeed_change_type: HispeedChangeTypeConfig,
    /// Ratio方式の比率。Classic / Floatingで共有し、0.01..=10.0の範囲で持つ。
    #[serde(default = "default_hispeed_change_ratio")]
    pub hispeed_change_ratio: f32,
    /// SUDDEN+ レーンカバー量。0..=1000 の整数で持ち、ランタイムでは /1000 して扱う。
    pub sudden: u32,
    /// LIFT 量。0..=1000 の整数で持ち、ランタイムでは /1000 して扱う。
    pub lift: u32,
    /// beatoraja `PlayConfig.enablelift` 相当。古いprofileは従来挙動を保つため有効扱い。
    #[serde(default = "default_true")]
    pub lift_enabled: bool,
    /// beatoraja `PlayConfig.hispeedautoadjust` 相当。
    #[serde(default = "default_true")]
    pub hispeed_auto_adjust: bool,
    /// HIDDEN レーンカバー量。0..=1000 の整数で持ち、ランタイムでは /1000 して扱う。
    pub hidden: u32,
    #[serde(rename = "floating_target_green", alias = "target_green_number")]
    pub target_green_number: u32,
    #[serde(default)]
    pub constant_enabled: bool,
    #[serde(default = "default_constant_fade_ms")]
    pub constant_fade_ms: i32,
}

impl LaneViewConfig {
    pub const fn hispeed_config(&self) -> HispeedConfigPreset {
        HispeedConfigPreset::from_parts(self.base_hispeed, self.floating_policy)
    }

    pub fn set_hispeed_config(&mut self, preset: HispeedConfigPreset) {
        (self.base_hispeed, self.floating_policy) = preset.parts();
    }
}

pub const fn default_hispeed_transition_ms() -> u32 {
    150
}

/// HS変更時のアニメーション時間の上限。
pub const HISPEED_TRANSITION_MS_MAX: u32 = 1000;

fn default_source_mode() -> SourceKeyMode {
    SourceKeyMode::K7
}

/// Keep source lookups allocation-free when rendering a mixed-mode song list.
/// On disk the choices use the same list of rule names as play.additional_rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<RuleMode>", into = "Vec<RuleMode>")]
pub struct AdditionalRules([bool; RuleMode::ALL.len()]);

impl AdditionalRules {
    pub(super) fn from_choices(rules: &[RuleMode]) -> Self {
        Self(RuleMode::ALL.map(|rule| rules.contains(&rule)))
    }

    pub(crate) fn iter(self) -> impl Iterator<Item = RuleMode> {
        RuleMode::ALL.into_iter().zip(self.0).filter_map(|(rule, checked)| checked.then_some(rule))
    }
}

impl From<Vec<RuleMode>> for AdditionalRules {
    fn from(rules: Vec<RuleMode>) -> Self {
        Self::from_choices(&rules)
    }
}

impl From<AdditionalRules> for Vec<RuleMode> {
    fn from(rules: AdditionalRules) -> Self {
        rules.iter().collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceOptions {
    pub rule_mode: RuleMode,
    /// None denotes an older profile. An explicit empty list disables comparisons.
    #[serde(default)]
    pub additional_rules: Option<AdditionalRules>,
    pub judge_algorithm: JudgeAlgorithmConfig,
    pub ln_mode_policy: LnPolicySetting,
    pub target: TargetOptionConfig,
    pub gauge_auto_shift: GaugeAutoShiftConfig,
    pub bottom_shiftable_gauge: BottomShiftableGaugeConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ModeAdjustments {
    pub classic_hispeed_step: f32,
    pub floating_hispeed_step: f32,
    pub hispeed_change_type: HispeedChangeTypeConfig,
    pub hispeed_change_ratio: f32,
    pub lane_cover_step: u32,
    pub lane_cover_hold_delay_ms: u32,
    pub lane_cover_hold_step: u32,
    pub lane_cover_wheel_step: u32,
}

/// Timing and feedback follow the input layout, independently of the scoring algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeJudgeConfig {
    pub input_offset_us: i64,
    pub visual_offset_auto_adjust: bool,
    #[serde(default)]
    pub auto_adjust_target: AutoAdjustTarget,
    pub fast_slow_display_scope: FastSlowDisplayScope,
    pub fast_slow_display_threshold_ms: u32,
}

impl From<&JudgeConfig> for ModeJudgeConfig {
    fn from(judge: &JudgeConfig) -> Self {
        Self {
            input_offset_us: judge.input_offset_us,
            visual_offset_auto_adjust: judge.visual_offset_auto_adjust,
            auto_adjust_target: judge.auto_adjust_target,
            fast_slow_display_scope: judge.fast_slow_display_scope,
            fast_slow_display_threshold_ms: judge.fast_slow_display_threshold_ms,
        }
    }
}

/// Presentation and controls follow the actual input layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayModeConfig {
    /// Older profiles already have lane settings but no per-mode steps.
    #[serde(default)]
    pub adjustments: Option<ModeAdjustments>,
    /// Missing in profiles that only stored visual_offset_us per mode.
    #[serde(default)]
    pub judge: Option<ModeJudgeConfig>,
    #[serde(default = "default_mode_hispeed", rename = "classic_hispeed", alias = "hispeed")]
    pub hispeed: f32,
    #[serde(default = "default_base_hispeed")]
    pub base_hispeed: BaseHispeedConfig,
    #[serde(default = "default_floating_policy")]
    pub floating_policy: FloatingPolicyConfig,
    #[serde(default = "default_normal_hispeed_level")]
    pub normal_hispeed_level: u8,
    #[serde(default)]
    pub hs_fix: HsFixConfig,
    #[serde(default)]
    pub lane_effect: LaneEffectConfig,
    #[serde(default)]
    pub sudden: u32,
    #[serde(default)]
    pub lift: u32,
    #[serde(default = "default_true")]
    pub lift_enabled: bool,
    #[serde(default = "default_true")]
    pub hispeed_auto_adjust: bool,
    #[serde(default)]
    pub hidden: u32,
    #[serde(
        default = "default_target_green_number",
        rename = "floating_target_green",
        alias = "target_green_number"
    )]
    pub target_green_number: u32,
    #[serde(default)]
    pub constant_enabled: bool,
    #[serde(default = "default_constant_fade_ms")]
    pub constant_fade_ms: i32,
    #[serde(default)]
    pub visual_offset_us: i64,
}

impl Default for PlayModeConfig {
    fn default() -> Self {
        Self {
            adjustments: None,
            judge: None,
            hispeed: default_mode_hispeed(),
            base_hispeed: default_base_hispeed(),
            floating_policy: default_floating_policy(),
            normal_hispeed_level: default_normal_hispeed_level(),
            hs_fix: HsFixConfig::Off,
            lane_effect: LaneEffectConfig::Off,
            sudden: DEFAULT_LANE_COVER_AMOUNT,
            lift: DEFAULT_LANE_COVER_AMOUNT,
            lift_enabled: false,
            hispeed_auto_adjust: true,
            hidden: DEFAULT_LANE_COVER_AMOUNT,
            target_green_number: default_target_green_number(),
            constant_enabled: false,
            constant_fade_ms: default_constant_fade_ms(),
            visual_offset_us: 0,
        }
    }
}

impl PlayModeConfig {
    pub fn judge_settings(&self, legacy: &JudgeConfig) -> ModeJudgeConfig {
        self.judge.unwrap_or_else(|| legacy.into())
    }

    pub const fn hispeed_config(&self) -> HispeedConfigPreset {
        HispeedConfigPreset::from_parts(self.base_hispeed, self.floating_policy)
    }
}

pub const fn default_mode_hispeed() -> f32 {
    2.0
}

/// SUDDEN+・HIDDEN+・LIFT の既定量。0では有効か無効か分かりづらいため0にしない。
pub const DEFAULT_LANE_COVER_AMOUNT: u32 = 150;

/// `ProfileConfig.version` の現行値。読込時の一度だけの移行に使う。
/// - 2: 旧既定 (LIFT有効・量0) をLIFT無効へ移行済み。
pub const PROFILE_CONFIG_VERSION: u32 = 2;

pub const fn default_target_green_number() -> u32 {
    300
}

pub const fn default_constant_fade_ms() -> i32 {
    100
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum BaseHispeedConfig {
    Normal,
    Classic,
    /// Classicと同じ直接倍率。HS-FIXがOFF以外ではLR2と同じく、倍率をBPM150基準の値として扱う。
    Lr2,
}

pub(super) const fn default_base_hispeed() -> BaseHispeedConfig {
    BaseHispeedConfig::Classic
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum FloatingPolicyConfig {
    Disabled,
    Toggle,
    Locked,
}

pub(super) const fn default_floating_policy() -> FloatingPolicyConfig {
    FloatingPolicyConfig::Toggle
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HispeedConfigPreset {
    Normal,
    Classic,
    Floating,
    NormalFloating,
    ClassicFloating,
    Lr2,
}

impl HispeedConfigPreset {
    pub const ORDER: [Self; 6] = [
        Self::Normal,
        Self::Classic,
        Self::Floating,
        Self::NormalFloating,
        Self::ClassicFloating,
        Self::Lr2,
    ];

    pub const fn from_parts(base: BaseHispeedConfig, floating: FloatingPolicyConfig) -> Self {
        match (base, floating) {
            (_, FloatingPolicyConfig::Locked) => Self::Floating,
            (BaseHispeedConfig::Normal, FloatingPolicyConfig::Disabled) => Self::Normal,
            (BaseHispeedConfig::Classic, FloatingPolicyConfig::Disabled) => Self::Classic,
            (BaseHispeedConfig::Normal, FloatingPolicyConfig::Toggle) => Self::NormalFloating,
            (BaseHispeedConfig::Classic, FloatingPolicyConfig::Toggle) => Self::ClassicFloating,
            // LR2はFloatingを持たない。
            (BaseHispeedConfig::Lr2, _) => Self::Lr2,
        }
    }

    pub const fn parts(self) -> (BaseHispeedConfig, FloatingPolicyConfig) {
        match self {
            Self::Normal => (BaseHispeedConfig::Normal, FloatingPolicyConfig::Disabled),
            Self::Classic => (BaseHispeedConfig::Classic, FloatingPolicyConfig::Disabled),
            Self::Floating => (BaseHispeedConfig::Classic, FloatingPolicyConfig::Locked),
            Self::NormalFloating => (BaseHispeedConfig::Normal, FloatingPolicyConfig::Toggle),
            Self::ClassicFloating => (BaseHispeedConfig::Classic, FloatingPolicyConfig::Toggle),
            Self::Lr2 => (BaseHispeedConfig::Lr2, FloatingPolicyConfig::Disabled),
        }
    }

    pub const fn index(self) -> i32 {
        match self {
            Self::Normal => 0,
            Self::Classic => 1,
            Self::Floating => 2,
            Self::NormalFloating => 3,
            Self::ClassicFloating => 4,
            Self::Lr2 => 5,
        }
    }

    pub const fn supports_normal(self) -> bool {
        matches!(self, Self::Normal | Self::NormalFloating)
    }

    pub const fn supports_classic(self) -> bool {
        matches!(self, Self::Classic | Self::ClassicFloating | Self::Lr2)
    }

    pub const fn supports_floating(self) -> bool {
        matches!(self, Self::Floating | Self::NormalFloating | Self::ClassicFloating)
    }
}

pub const fn default_normal_hispeed_level() -> u8 {
    18
}

/// Classic / LR2のHS変更刻みは0.01単位で0.01まで下げられる。
pub const CLASSIC_HISPEED_STEP_MIN: f32 = 0.01;
pub const CLASSIC_HISPEED_STEP_UNIT: f32 = 0.01;
/// FloatingのHS変更刻みは0.05単位。
pub const FLOATING_HISPEED_STEP_MIN: f32 = 0.05;
pub const FLOATING_HISPEED_STEP_UNIT: f32 = 0.05;
pub const HISPEED_STEP_MAX: f32 = 1.0;

/// プレイ中のE1+鍵盤によるHS変更の方式。beatoraja の「HI-SPEED変化間隔」を
/// HS-FIX有効時に基準HSへの比率として扱う挙動を、HS-FIXと独立に選べるようにしたもの。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum HispeedChangeTypeConfig {
    /// `classic_hispeed_step` / `floating_hispeed_step` の固定量で変更する。
    #[default]
    Fixed,
    /// プレイ開始時のHSに `hispeed_change_ratio` を掛けた量で変更する。
    Ratio,
}

impl HispeedChangeTypeConfig {
    pub const ORDER: [Self; 2] = [Self::Fixed, Self::Ratio];
}

pub const HISPEED_CHANGE_RATIO_MIN: f32 = 0.01;
pub const HISPEED_CHANGE_RATIO_MAX: f32 = 10.0;
pub const HISPEED_CHANGE_RATIO_UNIT: f32 = 0.01;

pub fn default_hispeed_change_ratio() -> f32 {
    0.25
}

pub fn normalize_hispeed_change_ratio(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(HISPEED_CHANGE_RATIO_MIN, HISPEED_CHANGE_RATIO_MAX)
    } else {
        default_hispeed_change_ratio()
    }
}

pub fn default_classic_hispeed_step() -> f32 {
    0.25
}

pub fn default_floating_hispeed_step() -> f32 {
    0.50
}

pub fn normalize_classic_hispeed_step(value: f32) -> f32 {
    normalize_hispeed_step(value, CLASSIC_HISPEED_STEP_MIN, default_classic_hispeed_step())
}

pub fn normalize_floating_hispeed_step(value: f32) -> f32 {
    normalize_hispeed_step(value, FLOATING_HISPEED_STEP_MIN, default_floating_hispeed_step())
}

fn normalize_hispeed_step(value: f32, min: f32, default: f32) -> f32 {
    if value.is_finite() { value.clamp(min, HISPEED_STEP_MAX) } else { default }
}

pub(super) fn persisted_f32_eq(a: f32, b: f32) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

fn persisted_f64_eq(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

impl ProfileConfig {
    /// シリアライズ対象の永続設定だけを直接比較する。
    /// `#[serde(skip)]` / `#[serde(skip_serializing)]` フィールドは対象外。
    pub(crate) fn persisted_eq(&self, other: &Self) -> bool {
        let Self {
            disk_revision: _,
            cli_play: _,
            version,
            id,
            display_name,
            created_at,
            updated_at,
            play,
            judge,
            lane,
            play_mode,
            active_play_mode: _,
            active_source_mode: _,
            source_options,
            input,
            rival,
            replay,
            ir,
            ui,
            audio_mix,
            system_sound,
            skin,
            select,
            statistics,
        } = self;
        let play_mode_eq = play_mode.len() == other.play_mode.len()
            && play_mode
                .iter()
                .zip(other.play_mode.iter())
                .all(|((ka, va), (kb, vb))| ka == kb && va.persisted_eq(vb));
        *version == other.version
            && *id == other.id
            && *display_name == other.display_name
            && *created_at == other.created_at
            && *updated_at == other.updated_at
            && play.persisted_eq(&other.play)
            && *judge == other.judge
            && lane.persisted_eq(&other.lane)
            && *source_options == other.source_options
            && play_mode_eq
            && input.persisted_eq(&other.input)
            && *rival == other.rival
            && *replay == other.replay
            && *ir == other.ir
            && ui.persisted_eq(&other.ui)
            && *audio_mix == other.audio_mix
            && *system_sound == other.system_sound
            && skin.persisted_eq(&other.skin)
            && *select == other.select
            && *statistics == other.statistics
    }
}

impl PlayDefaultsConfig {
    fn persisted_eq(&self, other: &Self) -> bool {
        let Self {
            rule_mode,
            additional_rules,
            ln_mode_policy,
            key_mode_conversion,
            double_mirror_auto_scratch,
            seven_to_nine_pattern,
            seven_to_nine_type,
            seven_to_nine_rule_mode,
            seven_to_six,
            gauge,
            gauge_auto_shift,
            bottom_shiftable_gauge,
            random,
            random2,
            s_random_correction,
            freq_semitones,
            freq_audio_mode,
            double_option,
            hs_fix,
            target,
            lane_effect,
            assist,
            guide_se,
            note_retention,
            session_mode,
            auto_play,
            bga,
            bga_expand,
            ghost_display,
            misslayer_duration_ms,
            wait_all_notes_result,
            hide_misslayer_on_good,
            play_keysound_on_miss,
            assist_easy_equal_damage,
            play_exit_hold_ms,
            show_ln_tail_cap,
            show_hidden_notes,
            show_replay_inputs,
            hide_auto_scratch_notes,
            playback_seek_controls,
            pre_start_e3_quick_retry,
        } = self;
        *rule_mode == other.rule_mode
            && *additional_rules == other.additional_rules
            && *ln_mode_policy == other.ln_mode_policy
            && *key_mode_conversion == other.key_mode_conversion
            && *double_mirror_auto_scratch == other.double_mirror_auto_scratch
            && *seven_to_nine_pattern == other.seven_to_nine_pattern
            && *seven_to_nine_type == other.seven_to_nine_type
            && *seven_to_nine_rule_mode == other.seven_to_nine_rule_mode
            && *seven_to_six == other.seven_to_six
            && *gauge == other.gauge
            && *gauge_auto_shift == other.gauge_auto_shift
            && *bottom_shiftable_gauge == other.bottom_shiftable_gauge
            && *random == other.random
            && *random2 == other.random2
            && *s_random_correction == other.s_random_correction
            && *freq_semitones == other.freq_semitones
            && *freq_audio_mode == other.freq_audio_mode
            && *double_option == other.double_option
            && *hs_fix == other.hs_fix
            && *target == other.target
            && *lane_effect == other.lane_effect
            && assist.persisted_eq(&other.assist)
            && *guide_se == other.guide_se
            && *note_retention == other.note_retention
            && *session_mode == other.session_mode
            && *auto_play == other.auto_play
            && *bga == other.bga
            && *bga_expand == other.bga_expand
            && *ghost_display == other.ghost_display
            && *misslayer_duration_ms == other.misslayer_duration_ms
            && *wait_all_notes_result == other.wait_all_notes_result
            && *hide_misslayer_on_good == other.hide_misslayer_on_good
            && *play_keysound_on_miss == other.play_keysound_on_miss
            && *assist_easy_equal_damage == other.assist_easy_equal_damage
            && *play_exit_hold_ms == other.play_exit_hold_ms
            && *show_ln_tail_cap == other.show_ln_tail_cap
            && *show_hidden_notes == other.show_hidden_notes
            && *show_replay_inputs == other.show_replay_inputs
            && *hide_auto_scratch_notes == other.hide_auto_scratch_notes
            && *playback_seek_controls == other.playback_seek_controls
            && *pre_start_e3_quick_retry == other.pre_start_e3_quick_retry
    }
}

impl AssistOptionConfig {
    fn persisted_eq(&self, other: &Self) -> bool {
        let Self {
            expand_judge,
            judge_area,
            mark_note,
            bpm_guide,
            scroll_mode,
            long_note_mode,
            mine_mode,
            key_pgreat_rate,
            key_great_rate,
            key_good_rate,
            scratch_pgreat_rate,
            scratch_great_rate,
            scratch_good_rate,
            long_note_margin_rate,
            scroll_section,
            scroll_rate,
            long_note_rate,
            extra_note_type,
            extra_note_depth,
            extra_note_scratch,
            auto_scratch,
        } = self;
        *expand_judge == other.expand_judge
            && *judge_area == other.judge_area
            && *mark_note == other.mark_note
            && *bpm_guide == other.bpm_guide
            && *scroll_mode == other.scroll_mode
            && *long_note_mode == other.long_note_mode
            && *mine_mode == other.mine_mode
            && *key_pgreat_rate == other.key_pgreat_rate
            && *key_great_rate == other.key_great_rate
            && *key_good_rate == other.key_good_rate
            && *scratch_pgreat_rate == other.scratch_pgreat_rate
            && *scratch_great_rate == other.scratch_great_rate
            && *scratch_good_rate == other.scratch_good_rate
            && *long_note_margin_rate == other.long_note_margin_rate
            && *scroll_section == other.scroll_section
            && persisted_f64_eq(*scroll_rate, other.scroll_rate)
            && persisted_f64_eq(*long_note_rate, other.long_note_rate)
            && *extra_note_type == other.extra_note_type
            && *extra_note_depth == other.extra_note_depth
            && *extra_note_scratch == other.extra_note_scratch
            && *auto_scratch == other.auto_scratch
    }
}

impl LaneViewConfig {
    fn persisted_eq(&self, other: &Self) -> bool {
        let Self {
            hispeed_transition_ms,
            hispeed,
            base_hispeed,
            floating_policy,
            normal_hispeed_level,
            classic_hispeed_step,
            floating_hispeed_step,
            hispeed_change_type,
            hispeed_change_ratio,
            sudden,
            lift,
            lift_enabled,
            hispeed_auto_adjust,
            hidden,
            target_green_number,
            constant_enabled,
            constant_fade_ms,
        } = self;
        *hispeed_transition_ms == other.hispeed_transition_ms
            && persisted_f32_eq(*hispeed, other.hispeed)
            && *base_hispeed == other.base_hispeed
            && *floating_policy == other.floating_policy
            && *normal_hispeed_level == other.normal_hispeed_level
            && persisted_f32_eq(*classic_hispeed_step, other.classic_hispeed_step)
            && persisted_f32_eq(*floating_hispeed_step, other.floating_hispeed_step)
            && *hispeed_change_type == other.hispeed_change_type
            && persisted_f32_eq(*hispeed_change_ratio, other.hispeed_change_ratio)
            && *sudden == other.sudden
            && *lift == other.lift
            && *lift_enabled == other.lift_enabled
            && *hispeed_auto_adjust == other.hispeed_auto_adjust
            && *hidden == other.hidden
            && *target_green_number == other.target_green_number
            && *constant_enabled == other.constant_enabled
            && *constant_fade_ms == other.constant_fade_ms
    }
}

impl ModeAdjustments {
    fn persisted_eq(&self, other: &Self) -> bool {
        persisted_f32_eq(self.classic_hispeed_step, other.classic_hispeed_step)
            && persisted_f32_eq(self.floating_hispeed_step, other.floating_hispeed_step)
            && persisted_f32_eq(self.hispeed_change_ratio, other.hispeed_change_ratio)
            && self.hispeed_change_type == other.hispeed_change_type
            && self.lane_cover_step == other.lane_cover_step
            && self.lane_cover_hold_delay_ms == other.lane_cover_hold_delay_ms
            && self.lane_cover_hold_step == other.lane_cover_hold_step
            && self.lane_cover_wheel_step == other.lane_cover_wheel_step
    }
}

impl PlayModeConfig {
    fn persisted_eq(&self, other: &Self) -> bool {
        let Self {
            adjustments,
            judge,
            hispeed,
            base_hispeed,
            floating_policy,
            normal_hispeed_level,
            hs_fix,
            lane_effect,
            sudden,
            lift,
            lift_enabled,
            hispeed_auto_adjust,
            hidden,
            target_green_number,
            constant_enabled,
            constant_fade_ms,
            visual_offset_us,
        } = self;
        persisted_f32_eq(*hispeed, other.hispeed)
            && *base_hispeed == other.base_hispeed
            && *floating_policy == other.floating_policy
            && *normal_hispeed_level == other.normal_hispeed_level
            && *hs_fix == other.hs_fix
            && *lane_effect == other.lane_effect
            && *sudden == other.sudden
            && *lift == other.lift
            && *lift_enabled == other.lift_enabled
            && *hispeed_auto_adjust == other.hispeed_auto_adjust
            && *hidden == other.hidden
            && *target_green_number == other.target_green_number
            && *constant_enabled == other.constant_enabled
            && *constant_fade_ms == other.constant_fade_ms
            && match (adjustments, &other.adjustments) {
                (Some(a), Some(b)) => a.persisted_eq(b),
                (None, None) => true,
                _ => false,
            }
            && *judge == other.judge
            && *visual_offset_us == other.visual_offset_us
    }
}
