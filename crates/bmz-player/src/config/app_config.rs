use std::collections::{BTreeMap, HashMap};

use bmz_core::lane::KeyMode;
use serde::{Deserialize, Serialize};

use crate::difficulty_table::TableUrlSet;
use crate::paths::normalize_library_path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(skip)]
    pub disk_revision: super::save::ConfigRevision,
    #[serde(skip)]
    pub cli_window_baseline: Option<Box<(crate::cli::WindowOverrides, VideoConfig)>>,
    pub version: u32,
    pub active_profile: String,
    pub songs: SongPathsConfig,
    pub scan: ScanConfig,
    pub audio: AudioConfig,
    pub video: VideoConfig,
    #[serde(default)]
    pub screenshot: ScreenshotConfig,
    #[serde(default)]
    pub obs: ObsConfig,
    #[serde(default)]
    pub select: MusicSelectConfig,
    pub input: GlobalInputConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
    #[serde(default)]
    pub tables: DifficultyTablesConfig,
    #[serde(default)]
    pub downloads: ChartDownloadsConfig,
    #[serde(default = "UpdatesConfig::before_launch_records")]
    pub updates: UpdatesConfig,
    #[serde(default)]
    pub discord: DiscordConfig,
    #[serde(default)]
    pub oraja_helper_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongPathsConfig {
    pub roots: Vec<PathEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathEntry {
    pub path: String,
    pub enabled: bool,
    pub recursive: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disable_ir: bool,
}

pub(crate) fn normalized_song_root_spelling(path: &str) -> String {
    let key = normalize_library_path(path);
    let trimmed = key.trim_end_matches('/');
    if !key.is_empty() && trimmed.is_empty() {
        return "/".to_owned();
    }
    #[cfg(windows)]
    if trimmed.len() == 2 && trimmed.ends_with(':') && key.ends_with('/') {
        return format!("{trimmed}/");
    }
    trimmed.to_owned()
}

pub(crate) fn song_root_config_key(path: &str) -> String {
    let key = normalized_song_root_spelling(path);
    #[cfg(windows)]
    return key.to_lowercase();
    #[cfg(not(windows))]
    key
}

/// Whether the root names only a drive's current directory, rather than its root.
pub(crate) fn is_drive_relative_root(key: &str) -> bool {
    cfg!(windows) && key.len() == 2 && key.ends_with(':')
}

/// 曲ルートを正規化し、区切り文字やWindows拡張パス接頭辞だけが異なる重複を取り除く。
///
/// 同一パスでは先頭の設定を残し、IR禁止はいずれかの設定が有効なら残す。
pub fn normalize_song_root_paths(roots: &mut Vec<PathEntry>) -> bool {
    let mut changed = false;
    for root in roots.iter_mut() {
        let normalized = normalize_library_path(&root.path);
        if root.path != normalized {
            root.path = normalized;
            changed = true;
        }
    }

    let mut seen = HashMap::<String, usize>::with_capacity(roots.len());
    let mut duplicates = Vec::new();
    for index in 0..roots.len() {
        let key = song_root_config_key(&roots[index].path);
        match seen.entry(key) {
            std::collections::hash_map::Entry::Occupied(first) => {
                let disabled = roots[index].disable_ir;
                roots[*first.get()].disable_ir |= disabled;
                duplicates.push(index);
            }
            std::collections::hash_map::Entry::Vacant(first) => {
                first.insert(index);
            }
        }
    }
    if !duplicates.is_empty() {
        let mut index = 0;
        roots.retain(|_| {
            let keep = duplicates.binary_search(&index).is_err();
            index += 1;
            keep
        });
        changed = true;
    }
    changed
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanConfig {
    pub follow_symlinks: bool,
    // `skip_hidden` was removed: like beatoraja, scans no longer consult hidden
    // attributes. An old config's key is ignored when loading and dropped on save.
    /// Windows の Everything インデックスを曲ファイル探索に使用する。
    /// 利用できない場合は通常のファイルシステム探索へフォールバックする。
    #[serde(default)]
    pub use_everything: bool,
    pub auto_rescan_on_startup: bool,
    pub rescan_missing_files: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "AudioConfigWire")]
pub struct AudioConfig {
    pub backend: AudioBackend,
    /// OS の通常共有出力、Windows の IAudioClient3 低遅延共有出力、または WASAPI 排他出力。
    #[serde(default)]
    pub output_mode: AudioOutputMode,
    pub output_device: String,
    /// `sample_rate_mode` が `Fixed` のときに要求するサンプルレート(Hz)。
    pub sample_rate: u32,
    /// サンプルレートの決定方法。`Auto` はドライバ / OS 既定を使用。
    #[serde(default)]
    pub sample_rate_mode: AudioSampleRateMode,
    pub buffer_size_mode: AudioBufferSizeMode,
    pub buffer_size: u32,
    pub asio_driver: String,
    /// 出力するステレオチャンネルペア(0 始まり)。0 = 1-2ch, 1 = 3-4ch, 2 = 5-6ch …。
    /// Babyface など多チャンネル出力デバイスで出力先ペアを選ぶ。デバイスの
    /// チャンネル数を超える指定はストリーム生成時にクランプされる。
    #[serde(default)]
    pub output_channel_pair: u32,
}

/// `exclusive_mode` は output mode 導入前の設定との読み込み互換にだけ使用する。
#[derive(Deserialize)]
struct AudioConfigWire {
    backend: AudioBackend,
    #[serde(default)]
    output_mode: Option<AudioOutputMode>,
    output_device: String,
    sample_rate: u32,
    #[serde(default)]
    sample_rate_mode: AudioSampleRateMode,
    buffer_size_mode: AudioBufferSizeMode,
    buffer_size: u32,
    #[serde(default)]
    exclusive_mode: bool,
    asio_driver: String,
    #[serde(default)]
    output_channel_pair: u32,
}

impl From<AudioConfigWire> for AudioConfig {
    fn from(value: AudioConfigWire) -> Self {
        let output_mode = value.output_mode.unwrap_or({
            if value.exclusive_mode { AudioOutputMode::Exclusive } else { AudioOutputMode::Shared }
        });
        Self {
            backend: value.backend,
            output_mode,
            output_device: value.output_device,
            sample_rate: value.sample_rate,
            sample_rate_mode: value.sample_rate_mode,
            buffer_size_mode: value.buffer_size_mode,
            buffer_size: value.buffer_size,
            asio_driver: value.asio_driver,
            output_channel_pair: value.output_channel_pair,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum AudioBackend {
    Auto,
    Wasapi,
    Asio,
    CoreAudio,
    CoreAudioIoProc,
    Alsa,
    Pulse,
    PipeWire,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum AudioOutputMode {
    #[default]
    Shared,
    SharedLowLatency,
    Exclusive,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum AudioBufferSizeMode {
    Auto,
    Fixed,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum AudioSampleRateMode {
    /// ドライバ / OS が返す既定サンプルレートを使う。ASIO でドライバ側レートと
    /// 食い違って無音になるのを避けるための既定。
    #[default]
    Auto,
    /// `AudioConfig::sample_rate` の値を要求する。
    Fixed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoConfig {
    pub mode: WindowMode,
    /// フルスクリーン時に使用するモニター。空文字列はプライマリモニターを意味する。
    #[serde(default)]
    pub monitor_name: String,
    pub width: u32,
    pub height: u32,
    /// 内部描画にウィンドウ解像度を使うか、現在シーンのスキン解像度を使うか。
    #[serde(default)]
    pub internal_resolution: InternalResolutionModeConfig,
    pub vsync_mode: VsyncModeConfig,
    /// Surfaceに許可するin-flight frame数の決定方法。
    #[serde(default)]
    pub frame_latency_mode: FrameLatencyModeConfig,
    /// 目標 FPS。0 はフレームペーサーによる待機を行わず、無制限を意味する。
    pub target_fps: u32,
    pub frame_limit_in_background: u32,
    pub renderer: RendererBackend,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MusicSelectConfig {
    /// Opt-in two-panel UI. Missing values in existing configs remain disabled.
    #[serde(default)]
    pub experimental_detail_options: bool,
    #[serde(default = "default_scroll_duration_low_ms")]
    pub scroll_duration_low_ms: u32,
    #[serde(default = "default_scroll_duration_high_ms")]
    pub scroll_duration_high_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotConfig {
    #[serde(default = "default_screenshot_dir")]
    pub dir: String,
    #[serde(default = "default_true")]
    pub copy_to_clipboard: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub filename_templates: BTreeMap<ScreenshotScene, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotScene {
    Select,
    Decide,
    Play,
    Result,
    CourseResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_obs_host")]
    pub host: String,
    #[serde(default = "default_obs_port")]
    pub port: u16,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_obs_record_stop_wait_ms")]
    pub record_stop_wait_ms: u64,
    #[serde(default)]
    pub recording_mode: ObsRecordingMode,
    #[serde(default)]
    pub scenes: BTreeMap<String, String>,
    #[serde(default)]
    pub actions: BTreeMap<String, ObsActionConfig>,
    /// None uses legacy mappings; Some(empty) deliberately disables all commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<ObsRule>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ObsTrigger {
    MainStart,
    MainEnd,
    #[serde(rename = "MUSICSELECT_START")]
    MusicSelectStart,
    #[serde(rename = "MUSICSELECT_END")]
    MusicSelectEnd,
    DecideStart,
    DecideEnd,
    PlayStart,
    PlayEnd,
    ResultStart,
    ResultEnd,
    #[serde(rename = "COURSERESULT_START")]
    CourseResultStart,
    #[serde(rename = "COURSERESULT_END")]
    CourseResultEnd,
}

impl ObsTrigger {
    pub fn supports_key_mode(self) -> bool {
        matches!(self, Self::PlayStart | Self::PlayEnd)
    }

    pub const ALL: [Self; 12] = [
        Self::MainStart,
        Self::MainEnd,
        Self::MusicSelectStart,
        Self::MusicSelectEnd,
        Self::DecideStart,
        Self::DecideEnd,
        Self::PlayStart,
        Self::PlayEnd,
        Self::ResultStart,
        Self::ResultEnd,
        Self::CourseResultStart,
        Self::CourseResultEnd,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsRule {
    pub trigger: ObsTrigger,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "obs_key_mode")]
    pub key_mode: Option<KeyMode>,
    #[serde(flatten)]
    pub action: ObsRuleAction,
}

impl ObsRule {
    pub(crate) fn has_unsupported_key_mode(&self) -> bool {
        self.key_mode.is_some() && !self.trigger.supports_key_mode()
    }
}

// Keep OBS rules readable as "7K" without changing KeyMode's shared wire format.
mod obs_key_mode {
    use super::*;

    pub fn serialize<S: serde::Serializer>(
        mode: &Option<KeyMode>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        mode.map(KeyMode::as_str).serialize(serializer)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<KeyMode>, D::Error> {
        let value = String::deserialize(deserializer)?;
        KeyMode::from_str_opt(&value)
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown OBS key mode: {value}")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action")]
pub enum ObsRuleAction {
    SwitchScene { scene_name: String },
    ShowSource { scene_name: String, source_name: String },
    HideSource { scene_name: String, source_name: String },
    StartRecord,
    StopRecord,
}

impl ObsRuleAction {
    pub fn is_visual(&self) -> bool {
        matches!(self, Self::SwitchScene { .. } | Self::ShowSource { .. } | Self::HideSource { .. })
    }

    pub fn is_valid(&self) -> bool {
        match self {
            Self::SwitchScene { scene_name } => !scene_name.trim().is_empty(),
            Self::ShowSource { scene_name, source_name }
            | Self::HideSource { scene_name, source_name } => {
                !scene_name.trim().is_empty() && !source_name.trim().is_empty()
            }
            Self::StartRecord | Self::StopRecord => true,
        }
    }
}

impl ObsConfig {
    pub fn effective_rules(&self) -> Vec<ObsRule> {
        if let Some(rules) = &self.rules {
            return rules.clone();
        }
        let mut rules = Vec::new();
        for (key, trigger) in [
            ("MUSICSELECT", ObsTrigger::MusicSelectStart),
            ("DECIDE", ObsTrigger::DecideStart),
            ("PLAY", ObsTrigger::PlayStart),
            ("PLAY_ENDED", ObsTrigger::PlayEnd),
            ("RESULT", ObsTrigger::ResultStart),
            ("COURSERESULT", ObsTrigger::CourseResultStart),
        ] {
            if let Some(scene) = self.scenes.get(key).filter(|scene| !scene.trim().is_empty()) {
                rules.push(ObsRule {
                    trigger,
                    key_mode: None,
                    action: ObsRuleAction::SwitchScene { scene_name: scene.trim().to_owned() },
                });
            }
            let action = match self.actions.get(key).copied().unwrap_or_default() {
                ObsActionConfig::None => continue,
                ObsActionConfig::StartRecord => ObsRuleAction::StartRecord,
                ObsActionConfig::StopRecord => ObsRuleAction::StopRecord,
            };
            rules.push(ObsRule { trigger, key_mode: None, action });
        }
        rules
    }

    pub fn migrate_rules(&mut self) -> &mut Vec<ObsRule> {
        if self.rules.is_none() {
            self.rules = Some(self.effective_rules());
        }
        self.rules.as_mut().expect("rules initialized above")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum ObsRecordingMode {
    #[default]
    KeepAll,
    OnScreenshot,
    OnReplay,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum ObsActionConfig {
    #[default]
    None,
    StartRecord,
    StopRecord,
}

impl Default for ObsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: default_obs_host(),
            port: default_obs_port(),
            password: String::new(),
            record_stop_wait_ms: default_obs_record_stop_wait_ms(),
            recording_mode: ObsRecordingMode::KeepAll,
            scenes: BTreeMap::new(),
            actions: BTreeMap::new(),
            rules: None,
        }
    }
}

fn default_obs_host() -> String {
    "localhost".to_string()
}

fn default_obs_port() -> u16 {
    4455
}

fn default_obs_record_stop_wait_ms() -> u64 {
    5000
}

impl Default for ScreenshotConfig {
    fn default() -> Self {
        Self {
            dir: default_screenshot_dir(),
            copy_to_clipboard: true,
            filename_templates: BTreeMap::new(),
        }
    }
}

pub fn default_screenshot_dir() -> String {
    "screenshots".to_string()
}

impl Default for MusicSelectConfig {
    fn default() -> Self {
        Self {
            experimental_detail_options: false,
            scroll_duration_low_ms: default_scroll_duration_low_ms(),
            scroll_duration_high_ms: default_scroll_duration_high_ms(),
        }
    }
}

pub fn default_scroll_duration_low_ms() -> u32 {
    300
}

pub fn default_scroll_duration_high_ms() -> u32 {
    50
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum WindowMode {
    Windowed,
    BorderlessFullscreen,
    ExclusiveFullscreen,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum RendererBackend {
    Auto,
    Vulkan,
    Metal,
    Dx12,
    Gl,
}

/// 内部描画の解像度の決定方法。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum InternalResolutionModeConfig {
    /// 現在のウィンドウ解像度で内部描画する。
    #[default]
    Native,
    /// 現在のシーンの `SkinDocument` が宣言する幅・高さで内部描画する。
    Skin,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "PascalCase")]
pub enum VsyncModeConfig {
    #[default]
    Vsync,
    AdaptiveVsync,
    VsyncOff,
    FastVsync,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum FrameLatencyModeConfig {
    /// macOSのImmediateだけ2、それ以外は1を使う。
    #[default]
    Auto,
    /// 常に1を使い、入力から表示までの待ちを優先する。
    LowLatency,
    /// 常に2を使い、フレームペーシングの安定を優先する。
    Stable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalInputConfig {
    #[serde(default)]
    pub midi: MidiInputConfig,
    #[serde(default)]
    pub linux_evdev_devices: Vec<String>,
    pub backend: InputBackendKind,
    #[serde(default)]
    pub gamepad_backend: GamepadBackendKind,
    pub keyboard_enabled: bool,
    pub gamepad_enabled: bool,
    /// 論理スロット `gamepad1` / `gamepad2` に割り当てるbackend非依存のデバイスID。
    #[serde(
        default,
        skip_serializing_if = "gamepad_stable_slots_unassigned",
        serialize_with = "serialize_gamepad_stable_slots",
        deserialize_with = "deserialize_gamepad_stable_slots"
    )]
    pub gamepad_slot_device_ids: [Option<String>; 2],
    /// 旧設定との互換用gilrs `GamepadId`。stable IDへ移行後は保存しない。
    #[serde(
        default = "default_gamepad_slot_gilrs_ids",
        skip_serializing_if = "gamepad_slots_unassigned"
    )]
    pub gamepad_slot_gilrs_ids: [Option<u32>; 2],
    /// プレイ開始時に解決したbmz-gameplayのDeviceId。設定ファイルには保存しない。
    #[serde(skip)]
    pub gamepad_slot_runtime_device_ids: [Option<u32>; 2],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MidiPortChoice {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MidiInputConfig {
    pub enabled: bool,
    /// None selects all input ports. A missing selected ID never falls back to all ports.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<MidiPortChoice>,
    /// 0 listens to all channels, 1..=16 select the channel as shown on a keyboard.
    pub channel: u8,
}

fn default_gamepad_slot_gilrs_ids() -> [Option<u32>; 2] {
    [None, None]
}

fn gamepad_slots_unassigned(slots: &[Option<u32>; 2]) -> bool {
    slots.iter().all(|slot| slot.is_none())
}

fn gamepad_stable_slots_unassigned(slots: &[Option<String>; 2]) -> bool {
    slots.iter().all(|slot| slot.is_none())
}

// TOML has no null array element. An empty string represents an unassigned
// slot while preserving a saved assignment in the other slot.
fn serialize_gamepad_stable_slots<S: serde::Serializer>(
    slots: &[Option<String>; 2],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    slots.each_ref().map(|id| id.as_deref().unwrap_or("")).serialize(serializer)
}
fn deserialize_gamepad_stable_slots<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<[Option<String>; 2], D::Error> {
    let slots = <[Option<String>; 2]>::deserialize(deserializer)?;
    Ok(slots.map(|id| id.filter(|id| !id.is_empty())))
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "PascalCase")]
pub enum GamepadBackendKind {
    Auto,
    #[default]
    Gilrs,
    RawInput,
    /// 既存configの読み込み互換と実験ビルド用にのみ保持する。
    GameInput,
    /// Foreground GameController capture on macOS 11+.
    GameController,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum InputBackendKind {
    Auto,
    Winit,
    /// Opt-in native Linux X11 keyboard capture; unavailable routes use winit.
    LinuxEvdev,
    RawInput,
    /// Opt-in macOS IOHID capture, compiled only with the `macos-iohid` feature.
    MacOsHid,
    /// Permission-free foreground keyboard capture on macOS 11+.
    MacOsGameController,
    /// 旧configの読み込み互換用。load時にAutoへ移行する。
    Hid,
    /// 旧configの読み込み互換用。load時にAutoへ移行する。
    Midi,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingConfig {
    #[serde(default)]
    pub level: LogLevel,
    #[serde(default = "default_true")]
    pub file_logging: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self { level: LogLevel::Info, file_logging: true }
    }
}

const STELLA_TABLE_URL: &str = "https://stellabms.xyz/st/table.html";
const SATELLITE_TABLE_URL: &str = "https://stellabms.xyz/sl/table.html";
const SUPERNOVA_TABLE_URL: &str = "https://stellabms.xyz/sn/table.html";
const SOLAR_TABLE_URL: &str = "https://stellabms.xyz/so/table.html";
const STARLIGHT_TABLE_URL: &str = "https://stellabms.xyz/sr/table.html";

// (Introduced revision, URL) in fresh-install display order. Use the next
// revision for new tables, even when inserting them between older defaults.
pub(super) const DEFAULT_DIFFICULTY_TABLE_SOURCES: &[(usize, &str)] = &[
    (1, "https://darksabun.club/table/archive/normal1/"),
    (1, "https://darksabun.club/table/archive/insane1/"),
    (1, "https://rattoto10.jounin.jp/table.html"),
    (1, "https://rattoto10.jounin.jp/table_insane.html"),
    (1, "https://rattoto10.jounin.jp/table_overjoy.html"),
    (1, STELLA_TABLE_URL),
    (1, SATELLITE_TABLE_URL),
    (1, SUPERNOVA_TABLE_URL),
    (1, SOLAR_TABLE_URL),
    (3, STARLIGHT_TABLE_URL),
    (1, "https://mplwtch.github.io/Solomon/"),
    (2, "https://monibms.github.io/Dystopia/dystopia.html"),
    (1, crate::difficulty_table::LN_HEADER_URL),
    (1, "https://ladymade-star.github.io/luminous/"),
    (1, "http://minddnim.web.fc2.com/sara/3rd_hard/bms_sara_3rd_hard.html"),
    (1, "https://egret9.github.io/Scramble/"),
    (2, "https://deltabms.yaruki0.net/table/data/dpdelta_head.json"),
    (2, "https://deltabms.yaruki0.net/table/data/insane_head.json"),
    (2, "https://stellabms.xyz/dpst/table.html"),
    (2, "https://stellabms.xyz/dp/table.html"),
    (2, "https://pmsdifficulty.xxxxxxxx.jp/PMSdifficulty.html"),
    (2, "https://pmsdifficulty.xxxxxxxx.jp/insane_PMSdifficulty.html"),
    (2, "https://pmsdifficulty.xxxxxxxx.jp/_pastoral_insane_table.html"),
    (2, "https://pmsdifficulty.xxxxxxxx.jp/_pastoral_upper.html"),
    (1, "https://hibyethere.github.io/table/"),
    (1, "https://classmaterma.github.io/4UE/table.html"),
    (1, "https://classmaterma.github.io/UE/table.html"),
    (1, "https://classmaterma.github.io/8UE/table.html"),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DifficultyTablesConfig {
    #[serde(default)]
    pub sources: Vec<DifficultyTableSource>,
    #[serde(default)]
    pub auto_fetch_on_startup: bool,
    #[serde(default)]
    pub defaults_revision: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DifficultyTableSource {
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChartDownloadsConfig {
    #[serde(default)]
    pub http_source: super::download_sources::HttpDownloadPreset,
    #[serde(default = "default_download_parallelism")]
    pub http_parallelism: u8,
    #[serde(default)]
    pub http_keep_archive: bool,
    #[serde(default)]
    pub merge_existing: bool,
    #[serde(default, deserialize_with = "deserialize_preferred_roots")]
    pub merge_prefer_roots: Vec<std::path::PathBuf>,
    #[serde(default)]
    pub ipfs_enabled: bool,
    #[serde(default)]
    pub ipfs_api_url: String,
    #[serde(default)]
    pub http_enabled: bool,
    #[serde(default)]
    pub http_api_url: String,
    /// IPFSで取得した譜面の保存先。空なら `data/songs/ipfs`、相対パスは `data/` を基準にする。
    #[serde(default)]
    pub ipfs_save_dir: String,
    /// HTTPで取得した譜面の保存先。空なら `data/songs/http`、相対パスは `data/` を基準にする。
    #[serde(default)]
    pub http_save_dir: String,
    /// 旧形式の保存先。方式別フォルダの親を指す。読み込み時に方式別の設定へ移す。
    #[serde(default, rename = "save_dir", skip_serializing)]
    pub legacy_save_dir: String,
}

fn default_download_parallelism() -> u8 {
    3
}

impl Default for ChartDownloadsConfig {
    fn default() -> Self {
        Self {
            http_source: Default::default(),
            http_parallelism: 3,
            http_keep_archive: false,
            merge_existing: false,
            merge_prefer_roots: Vec::new(),
            ipfs_enabled: false,
            ipfs_api_url: String::new(),
            http_enabled: false,
            http_api_url: String::new(),
            ipfs_save_dir: String::new(),
            http_save_dir: String::new(),
            legacy_save_dir: String::new(),
        }
    }
}

pub(crate) fn validate_preferred_root(path: &std::path::Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        path.is_absolute(),
        "preferred merge root must be an absolute path: {}",
        path.display()
    );
    Ok(())
}

fn deserialize_preferred_roots<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<std::path::PathBuf>, D::Error> {
    let value = toml::Value::deserialize(deserializer)?;
    let Some(entries) = value.as_array() else {
        tracing::warn!(
            "ignoring downloads.merge_prefer_roots: expected an array of absolute paths"
        );
        return Ok(Vec::new());
    };
    let mut roots = Vec::new();
    for entry in entries {
        let Some(path) = entry.as_str().map(std::path::Path::new) else {
            tracing::warn!("ignoring non-string entry in downloads.merge_prefer_roots");
            continue;
        };
        if let Err(error) = validate_preferred_root(path) {
            tracing::warn!(%error, "ignoring invalid downloads.merge_prefer_roots entry");
        } else {
            roots.push(path.to_owned());
        }
    }
    Ok(roots)
}

impl ChartDownloadsConfig {
    /// IPFSで取得した譜面の保存先フォルダを返す。
    pub fn ipfs_save_path(&self, data_dir: &std::path::Path) -> std::path::PathBuf {
        resolve_save_dir(&self.ipfs_save_dir, data_dir, DEFAULT_IPFS_SAVE_DIR)
    }

    /// HTTPで取得した譜面の保存先フォルダを返す。
    pub fn http_save_path(&self, data_dir: &std::path::Path) -> std::path::PathBuf {
        resolve_save_dir(&self.http_save_dir, data_dir, DEFAULT_HTTP_SAVE_DIR)
    }

    /// 旧 `save_dir`（方式別フォルダの親）を方式別の保存先へ移す。
    /// 方式別の値が既にあればそちらを優先する。
    pub fn migrate_legacy_save_dir(&mut self) {
        let legacy = std::mem::take(&mut self.legacy_save_dir);
        if legacy.trim().is_empty() {
            return;
        }
        let base = std::path::Path::new(&legacy);
        for (target, name) in [(&mut self.ipfs_save_dir, "ipfs"), (&mut self.http_save_dir, "http")]
        {
            if target.trim().is_empty() {
                *target = base.join(name).to_string_lossy().into_owned();
            }
        }
    }

    pub fn effective_http_api_url(&self) -> &str {
        if self.http_api_url.trim().is_empty() {
            self.http_source.api_url()
        } else {
            self.http_api_url.trim()
        }
    }
}

/// 譜面取得の保存先の既定値（`data/` 基準）。
pub const DEFAULT_IPFS_SAVE_DIR: &str = "songs/ipfs";
pub const DEFAULT_HTTP_SAVE_DIR: &str = "songs/http";

pub(crate) fn resolve_save_dir(
    value: &str,
    data_dir: &std::path::Path,
    default: &str,
) -> std::path::PathBuf {
    // 空白だけの値は未設定として扱い、それ以外は前後の空白も含めてフォルダ名として扱う。
    if value.trim().is_empty() { data_dir.join(default) } else { data_dir.join(value) }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatesConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub channel: UpdateChannelConfig,
    #[serde(default = "default_update_check_on_startup")]
    pub check_on_startup: bool,
    #[serde(default)]
    pub skipped_version: String,
    /// The version of the last window launch, to tell the player once after an update.
    /// Configs from versions without this key read it as empty, which counts as an older version.
    #[serde(default)]
    pub last_run_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscordConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub show_song_details: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum UpdateChannelConfig {
    #[default]
    Stable,
    Prerelease,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            channel: UpdateChannelConfig::Stable,
            check_on_startup: default_update_check_on_startup(),
            skipped_version: String::new(),
            // A new config belongs to a first launch, not to an update.
            last_run_version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }
}

impl UpdatesConfig {
    /// The settings of a saved config that has no `[updates]` section. It was written by a version
    /// from before the launch records, like a section without `last_run_version`.
    fn before_launch_records() -> Self {
        Self { last_run_version: String::new(), ..Self::default() }
    }
}

impl Default for DiscordConfig {
    fn default() -> Self {
        Self { enabled: false, show_song_details: true }
    }
}

impl Default for DifficultyTablesConfig {
    fn default() -> Self {
        let mut config =
            Self { sources: Vec::new(), auto_fetch_on_startup: false, defaults_revision: 0 };
        config.apply_default_sources(DEFAULT_DIFFICULTY_TABLE_SOURCES);
        config
    }
}

impl DifficultyTablesConfig {
    pub(super) fn apply_default_sources(&mut self, defaults: &[(usize, &str)]) {
        let mut pending: Vec<_> = defaults
            .iter()
            .copied()
            .filter(|&(revision, _)| revision > self.defaults_revision)
            .collect();
        // Keep fresh-install display order, but finish older migrations before placing Starlight.
        let upgrading = self.defaults_revision > 0;
        if upgrading {
            pending.sort_by_key(|&(revision, _)| revision);
        }
        let mut configured =
            TableUrlSet::new(self.sources.iter().map(|source| source.url.as_str()));
        for (revision, url) in pending {
            self.defaults_revision = self.defaults_revision.max(revision);
            if !configured.insert(url) {
                continue;
            }
            let source = DifficultyTableSource { url: url.to_owned(), enabled: true };
            if upgrading && url == STARLIGHT_TABLE_URL {
                self.insert_starlight(source);
            } else {
                self.sources.push(source);
            }
        }
    }

    fn insert_starlight(&mut self, source: DifficultyTableSource) {
        let pair = self.sources.windows(2).position(|pair| {
            matches!(
                (pair[0].url.as_str(), pair[1].url.as_str()),
                (SOLAR_TABLE_URL, SUPERNOVA_TABLE_URL) | (SUPERNOVA_TABLE_URL, SOLAR_TABLE_URL)
            )
        });
        let index = if let Some(start) = pair {
            if self.sources[start].url == SOLAR_TABLE_URL {
                self.sources.swap(start, start + 1);
            }
            start + 2
        } else {
            let related =
                [STELLA_TABLE_URL, SATELLITE_TABLE_URL, SUPERNOVA_TABLE_URL, SOLAR_TABLE_URL];
            self.sources
                .iter()
                .rposition(|s| related.contains(&s.url.as_str()))
                .map_or(self.sources.len(), |last| last + 1)
        };
        self.sources.insert(index, source);
    }
}

fn default_true() -> bool {
    true
}

fn default_update_check_on_startup() -> bool {
    !cfg!(debug_assertions)
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    #[default]
    Info,
    Warn,
    Error,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            disk_revision: Default::default(),
            cli_window_baseline: None,
            version: 1,
            active_profile: "default".to_string(),
            songs: SongPathsConfig { roots: Vec::new() },
            scan: ScanConfig {
                follow_symlinks: true,
                use_everything: false,
                auto_rescan_on_startup: false,
                rescan_missing_files: true,
            },
            audio: AudioConfig {
                backend: AudioBackend::Auto,
                output_mode: AudioOutputMode::Shared,
                output_device: String::new(),
                sample_rate: 48_000,
                sample_rate_mode: AudioSampleRateMode::Auto,
                buffer_size_mode: AudioBufferSizeMode::Fixed,
                buffer_size: 256,
                asio_driver: String::new(),
                output_channel_pair: 0,
            },
            video: VideoConfig {
                mode: WindowMode::Windowed,
                monitor_name: String::new(),
                width: 1280,
                height: 720,
                internal_resolution: InternalResolutionModeConfig::Native,
                vsync_mode: VsyncModeConfig::Vsync,
                frame_latency_mode: FrameLatencyModeConfig::Auto,
                target_fps: 240,
                frame_limit_in_background: 60,
                renderer: RendererBackend::Auto,
            },
            screenshot: ScreenshotConfig::default(),
            obs: ObsConfig::default(),
            select: MusicSelectConfig::default(),
            input: GlobalInputConfig {
                midi: MidiInputConfig::default(),
                linux_evdev_devices: Vec::new(),
                backend: InputBackendKind::Auto,
                gamepad_backend: GamepadBackendKind::Gilrs,
                keyboard_enabled: true,
                gamepad_enabled: true,
                gamepad_slot_device_ids: [None, None],
                gamepad_slot_gilrs_ids: default_gamepad_slot_gilrs_ids(),
                gamepad_slot_runtime_device_ids: [None, None],
            },
            logging: LoggingConfig::default(),
            tables: DifficultyTablesConfig::default(),
            downloads: ChartDownloadsConfig::default(),
            updates: UpdatesConfig::default(),
            discord: DiscordConfig::default(),
            oraja_helper_enabled: false,
        }
    }
}

impl AppConfig {
    /// シリアライズ対象の永続設定だけを直接比較する。
    /// `#[serde(skip)]` / `#[serde(skip_serializing)]` フィールドは対象外。
    pub(crate) fn persisted_eq(&self, other: &Self) -> bool {
        let Self {
            disk_revision: _,
            cli_window_baseline: _,
            version,
            active_profile,
            songs,
            scan,
            audio,
            video,
            screenshot,
            obs,
            select,
            input,
            logging,
            tables,
            downloads,
            updates,
            discord,
            oraja_helper_enabled,
        } = self;
        *version == other.version
            && *active_profile == other.active_profile
            && *songs == other.songs
            && *scan == other.scan
            && *audio == other.audio
            && *video == other.video
            && *screenshot == other.screenshot
            && *obs == other.obs
            && *select == other.select
            && input.persisted_eq(&other.input)
            && *logging == other.logging
            && *tables == other.tables
            && downloads.persisted_eq(&other.downloads)
            && *updates == other.updates
            && *discord == other.discord
            && *oraja_helper_enabled == other.oraja_helper_enabled
    }
}

impl GlobalInputConfig {
    fn persisted_eq(&self, other: &Self) -> bool {
        let Self {
            midi,
            linux_evdev_devices,
            backend,
            gamepad_backend,
            keyboard_enabled,
            gamepad_enabled,
            gamepad_slot_device_ids,
            gamepad_slot_gilrs_ids,
            gamepad_slot_runtime_device_ids: _,
        } = self;
        let stable_slots_eq = gamepad_slot_device_ids
            .iter()
            .zip(other.gamepad_slot_device_ids.iter())
            .all(|(a, b)| a.as_deref().unwrap_or("") == b.as_deref().unwrap_or(""));
        *midi == other.midi
            && *linux_evdev_devices == other.linux_evdev_devices
            && *backend == other.backend
            && *gamepad_backend == other.gamepad_backend
            && *keyboard_enabled == other.keyboard_enabled
            && *gamepad_enabled == other.gamepad_enabled
            && stable_slots_eq
            && *gamepad_slot_gilrs_ids == other.gamepad_slot_gilrs_ids
    }
}

impl ChartDownloadsConfig {
    fn persisted_eq(&self, other: &Self) -> bool {
        let Self {
            http_source,
            http_parallelism,
            http_keep_archive,
            merge_existing,
            merge_prefer_roots,
            ipfs_enabled,
            ipfs_api_url,
            http_enabled,
            http_api_url,
            ipfs_save_dir,
            http_save_dir,
            legacy_save_dir: _,
        } = self;
        *http_source == other.http_source
            && *http_parallelism == other.http_parallelism
            && *http_keep_archive == other.http_keep_archive
            && *merge_existing == other.merge_existing
            && *merge_prefer_roots == other.merge_prefer_roots
            && *ipfs_enabled == other.ipfs_enabled
            && *ipfs_api_url == other.ipfs_api_url
            && *http_enabled == other.http_enabled
            && *http_api_url == other.http_api_url
            && *ipfs_save_dir == other.ipfs_save_dir
            && *http_save_dir == other.http_save_dir
    }
}

#[cfg(test)]
#[path = "app_config/tests.rs"]
mod tests;
