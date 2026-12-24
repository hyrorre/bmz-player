use super::*;

/// 鍵盤入力でハイスピードを変更する方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum HispeedDirectionConfig {
    Down,
    Up,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RivalConfig {
    pub active_rival: String,
    #[serde(default)]
    pub chart_replication_mode: ChartReplicationModeConfig,
    pub entries: Vec<RivalEntry>,
}

/// beatoraja `MusicSelector.ChartReplicationMode` のユーザー選択可能な3値と、
/// BMZ拡張の`RIVALCHART MIRROR`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChartReplicationModeConfig {
    #[serde(rename = "NONE")]
    None,
    #[default]
    #[serde(rename = "RIVALCHART")]
    RivalChart,
    /// RIVALCHARTの譜面を左右反転し、同じ譜面を出す通常のオプションとseedで保存する。
    #[serde(rename = "RIVALCHART MIRROR")]
    RivalChartMirror,
    #[serde(rename = "RIVALOPTION")]
    RivalOption,
}

impl ChartReplicationModeConfig {
    pub const CYCLE_ORDER: [Self; 4] =
        [Self::None, Self::RivalChart, Self::RivalChartMirror, Self::RivalOption];

    /// ライバルのseedや配置まで写すかどうか。
    pub const fn copies_chart(self) -> bool {
        matches!(self, Self::RivalChart | Self::RivalChartMirror)
    }

    pub fn cycle(self, forward: bool) -> Self {
        let index = Self::CYCLE_ORDER.iter().position(|mode| *mode == self).unwrap_or(0);
        let offset = if forward { 1 } else { Self::CYCLE_ORDER.len() - 1 };
        Self::CYCLE_ORDER[(index + offset) % Self::CYCLE_ORDER.len()]
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::RivalChart => "RIVALCHART",
            Self::RivalChartMirror => "RIVALCHART MIRROR",
            Self::RivalOption => "RIVALOPTION",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RivalEntry {
    pub id: String,
    pub display_name: String,
    pub source: RivalSourceConfig,
    pub profile_id: String,
    pub path: String,
    pub ir_service: String,
    pub ir_user_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum RivalSourceConfig {
    None,
    LocalProfile,
    ExternalFile,
    Ir,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ReplaySlotRule {
    #[serde(rename = "")]
    Disabled,
    Always,
    ScoreUpdate,
    BpUpdate,
    MaxComboUpdate,
    ClearUpdate,
}

impl ReplaySlotRule {
    pub const CYCLE_ORDER: [Self; 6] = [
        Self::Disabled,
        Self::Always,
        Self::ScoreUpdate,
        Self::BpUpdate,
        Self::MaxComboUpdate,
        Self::ClearUpdate,
    ];

    /// beatoraja `ReplayAutoSaveConstraint` / launcher autosave combo row for
    /// IndexType `autosave_replay1..4` image refs.
    pub fn image_index(self) -> i64 {
        match self {
            Self::Disabled => 0,
            Self::ScoreUpdate => 1,
            Self::BpUpdate => 3,
            Self::MaxComboUpdate => 5,
            Self::ClearUpdate => 7,
            Self::Always => 10,
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        let index = Self::CYCLE_ORDER.iter().position(|rule| *rule == self).unwrap_or(0);
        if forward {
            Self::CYCLE_ORDER[(index + 1) % Self::CYCLE_ORDER.len()]
        } else {
            Self::CYCLE_ORDER[(index + Self::CYCLE_ORDER.len() - 1) % Self::CYCLE_ORDER.len()]
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "",
            Self::Always => "Always",
            Self::ScoreUpdate => "ScoreUpdate",
            Self::BpUpdate => "BpUpdate",
            Self::MaxComboUpdate => "MaxComboUpdate",
            Self::ClearUpdate => "ClearUpdate",
        }
    }

    pub fn from_str_opt(value: &str) -> Option<Self> {
        match value {
            "" => Some(Self::Disabled),
            "Always" => Some(Self::Always),
            "ScoreUpdate" => Some(Self::ScoreUpdate),
            "BpUpdate" => Some(Self::BpUpdate),
            "MaxComboUpdate" => Some(Self::MaxComboUpdate),
            "ClearUpdate" => Some(Self::ClearUpdate),
            _ => None,
        }
    }
}

pub fn default_slot_rules() -> [ReplaySlotRule; 4] {
    [
        ReplaySlotRule::Always,
        ReplaySlotRule::ScoreUpdate,
        ReplaySlotRule::BpUpdate,
        ReplaySlotRule::Disabled,
    ]
}

pub fn replay_slot_rule_indices(rules: &[ReplaySlotRule; 4]) -> [i64; 4] {
    [rules[0].image_index(), rules[1].image_index(), rules[2].image_index(), rules[3].image_index()]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayConfig {
    pub auto_save: bool,
    #[serde(default = "default_slot_rules")]
    pub slot_rules: [ReplaySlotRule; 4],
}

impl ReplayConfig {
    pub(crate) fn auto_save_enabled(&self) -> bool {
        self.auto_save && self.slot_rules.iter().any(|rule| *rule != ReplaySlotRule::Disabled)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseCursorMode {
    AlwaysShow,
    #[default]
    AutoHide,
    HideDuringPlay,
}

impl MouseCursorMode {
    pub const ORDER: [Self; 3] = [Self::AlwaysShow, Self::AutoHide, Self::HideDuringPlay];

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::AlwaysShow => "settings-mouse-cursor-always-show",
            Self::AutoHide => "settings-mouse-cursor-auto-hide",
            Self::HideDuringPlay => "settings-mouse-cursor-hide-during-play",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(
        default = "default_profile_language",
        deserialize_with = "deserialize_profile_language",
        serialize_with = "serialize_profile_language"
    )]
    pub language: String,
    pub theme: String,
    /// OS の表示倍率に追加する egui UI 倍率 (%)。
    #[serde(default = "default_ui_scale_percent")]
    pub scale_percent: u32,
    pub show_fps: bool,
    #[serde(default)]
    pub mouse_cursor_mode: MouseCursorMode,
    pub confirm_on_exit: bool,
}

impl UiConfig {
    pub fn zoom_factor(&self) -> f32 {
        self.scale_percent.clamp(100, 200) as f32 / 100.0
    }

    /// 保存互換の String から、UI で利用する型付き locale を返す。
    pub fn locale(&self) -> AppLocale {
        AppLocale::profile_language(&self.language)
    }

    /// 言語 ComboBox などで選ばれた locale を canonical code で保持する。
    pub fn set_locale(&mut self, locale: AppLocale) {
        self.language = locale.code().to_owned();
    }

    /// alias や不明値を profile 保存用の canonical code へ正規化する。
    pub fn normalize_language(&mut self) -> AppLocale {
        let locale = self.locale();
        self.set_locale(locale);
        locale
    }

    pub(super) fn persisted_eq(&self, other: &Self) -> bool {
        let Self {
            language: _,
            theme,
            scale_percent,
            show_fps,
            mouse_cursor_mode,
            confirm_on_exit,
        } = self;
        self.locale() == other.locale()
            && *theme == other.theme
            && *scale_percent == other.scale_percent
            && *show_fps == other.show_fps
            && *mouse_cursor_mode == other.mouse_cursor_mode
            && *confirm_on_exit == other.confirm_on_exit
    }
}

fn default_profile_language() -> String {
    AppLocale::system_default().code().to_owned()
}

fn default_ui_scale_percent() -> u32 {
    100
}

fn deserialize_profile_language<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let language = String::deserialize(deserializer)?;
    Ok(AppLocale::profile_language(&language).code().to_owned())
}

fn serialize_profile_language<S>(language: &str, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(AppLocale::profile_language(language).code())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SongPreviewMode {
    Loop,
    #[default]
    Once,
    Off,
}

impl SongPreviewMode {
    pub const ORDER: [Self; 3] = [Self::Loop, Self::Once, Self::Off];

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Loop => "profile-preview-loop",
            Self::Once => "profile-preview-once",
            Self::Off => "profile-preview-off",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioMixConfig {
    #[serde(default)]
    pub mixer: bmz_core::audio_mixer::MixerSettings,
    #[serde(default)]
    pub normalize_chart_volume: bool,
    /// システム BGM (Select / Decide) の音量正規化を有効にする。
    #[serde(default = "default_normalize_system_bgm_volume")]
    pub normalize_system_bgm_volume: bool,
    /// マスターボリューム。0..=100 の整数で持ち、ランタイムでは /100 して扱う。
    pub master_volume: u32,
    /// キーボリューム。0..=100 の整数で持ち、ランタイムでは /100 して扱う。
    pub key_volume: u32,
    /// キー音自動再生モード。true なら押鍵時のキー音を鳴らさず、譜面の生タイミング
    /// (入力オフセット・表示オフセットの影響を受けない) でキー音を自動再生する。
    /// 音量は key_volume を使う。音ズレが気になる環境での練習向け。
    #[serde(default)]
    pub auto_keysound: bool,
    /// `auto_keysound` 有効時、空押し (判定候補が無かった押下) の代替キー音も
    /// 鳴らすかどうか。既定は false (自動再生モードでは入力非依存を優先)。
    #[serde(default)]
    pub auto_keysound_fallback: bool,
    /// `auto_keysound` 有効時、地雷命中時の譜面指定キー音も鳴らすかどうか。
    /// 既定は true (無効化すると地雷を踏んでもダメージのみで無音になる)。
    #[serde(default = "default_auto_keysound_mine")]
    pub auto_keysound_mine: bool,
    /// BGM ボリューム。0..=100 の整数で持ち、ランタイムでは /100 して扱う。
    pub bgm_volume: u32,
    /// 選曲プレビューのボリューム。0..=100 の整数で持ち、ランタイムでは /100 して扱う。
    pub preview_volume: u32,
    /// システム BGM (Select / Decide) のボリューム。0..=100 の整数。
    #[serde(default = "default_system_bgm_volume")]
    pub system_bgm_volume: u32,
    /// システム SE のボリューム。0..=100 の整数。
    #[serde(default = "default_system_se_volume")]
    pub system_se_volume: u32,
    #[serde(default)]
    pub song_preview_mode: SongPreviewMode,
}

pub fn default_auto_keysound_mine() -> bool {
    true
}

pub fn default_normalize_system_bgm_volume() -> bool {
    true
}

pub fn default_system_bgm_volume() -> u32 {
    50
}

pub fn default_system_se_volume() -> u32 {
    50
}

/// beatoraja 互換のシステム SE / BGM (選曲 BGM、フォルダ SE 等) の設定。
/// 旧来 `[audio]` (config.toml) ではなく、ユーザーごとに切り替えたい設定として
/// profile.toml の `[system_sound]` に配置する。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemSoundConfig {
    /// BGM探索ルート。対応する音源を直接含む最初のディレクトリをセットrootとする。
    /// Select / Decide / RESULT BGMと任意のSEをまとめる。保存キーは従来の`bgm_dir`を維持。
    /// 空文字列ならスキャンせず、`default_sound_dir` だけを参照する。
    /// 既定値のままセットが見つからない場合は、同梱スキンのサウンドセットを使う。
    /// キーが無い場合は`[system_sound]`自体が無い場合と同じく既定値とし、
    /// 明示的な空文字列だけを無効化として扱う。
    #[serde(default = "default_system_bgm_dir")]
    pub bgm_dir: String,
    /// システム SE セットのルート(`clear.wav` を含むディレクトリの親)。
    /// 空文字列ならスキャンせず、`default_sound_dir` だけを参照する。
    /// 既定値のままセットが見つからない場合は、同梱スキンのSEセットを使う。
    /// キーが無い場合は既定値とする。
    #[serde(default = "default_system_se_dir")]
    pub se_dir: String,
    /// 各システム音のフォールバック先(beatoraja 既定の `defaultsound/` 相当)。
    #[serde(default = "default_system_sound_default_dir")]
    pub default_sound_dir: String,
}

/// `bgm_dir` の既定値。データディレクトリ基準のパス参照として解決する。
pub const DEFAULT_SYSTEM_BGM_DIR: &str = "data/bgm";
/// `se_dir` の既定値。データディレクトリ基準のパス参照として解決する。
pub const DEFAULT_SYSTEM_SE_DIR: &str = "data/se";

pub fn default_system_bgm_dir() -> String {
    DEFAULT_SYSTEM_BGM_DIR.to_string()
}

pub fn default_system_se_dir() -> String {
    DEFAULT_SYSTEM_SE_DIR.to_string()
}

pub fn default_system_sound_default_dir() -> String {
    "data/defaultsound".to_string()
}

impl SystemSoundConfig {
    /// `bgm_dir` が既定値のままか。同梱サウンドセットで補完するかの判定に使う。
    pub fn uses_default_bgm_dir(&self) -> bool {
        self.bgm_dir.trim() == DEFAULT_SYSTEM_BGM_DIR
    }

    /// `se_dir` が既定値のままか。同梱SEセットで補完するかの判定に使う。
    pub fn uses_default_se_dir(&self) -> bool {
        self.se_dir.trim() == DEFAULT_SYSTEM_SE_DIR
    }
}

impl Default for SystemSoundConfig {
    fn default() -> Self {
        Self {
            bgm_dir: default_system_bgm_dir(),
            se_dir: default_system_se_dir(),
            default_sound_dir: default_system_sound_default_dir(),
        }
    }
}
