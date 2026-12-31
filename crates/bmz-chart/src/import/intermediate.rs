use std::collections::BTreeMap;
use std::path::PathBuf;

use bmz_core::chart::ChartIdentity;
use bmz_core::lane::{KeyMode, Lane};
use bmz_core::time::{ChartTick, TimeUs};

use crate::model::{JudgeRankSpec, LongNoteMode, LongNoteStyle, SoundSlice};

#[derive(Debug, Clone)]
pub struct IntermediateChart {
    pub identity: ChartIdentity,
    pub metadata: IntermediateMetadata,
    pub resources: IntermediateResources,
    pub measures: Vec<MeasureInfo>,
    pub objects: Vec<IntermediateObject>,
    pub layered_note_sounds: Vec<IntermediateLayeredSound>,
    pub lnobj_wav_key: Option<u16>,
    /// CNOBJ / HCNOBJ / HLNOBJ。種別ごとの最後の有効定義を記述順に保持する。
    pub typed_lnobj: Vec<(u16, LongNoteMode)>,
    pub long_end_sounds: Vec<IntermediateLayeredSound>,
    /// The lane each invisible note was declared on, before `#4K` / `#6K` / `#8K` moved it
    /// (in the order of `objects`). Empty for other key modes.
    pub qwilight_invisible_sources: Vec<QwilightInvisibleSource>,
}

#[derive(Debug, Clone, Copy)]
pub struct QwilightInvisibleSource {
    pub measure: u32,
    pub position_num: u32,
    pub position_den: u32,
    /// The lane after the move.
    pub moved: Lane,
    /// The lane the object was declared on.
    pub declared: Lane,
}

#[derive(Debug, Clone, Copy)]
pub struct IntermediateLayeredSound {
    pub lane: Lane,
    pub measure: u32,
    pub position_num: u32,
    pub position_den: u32,
    pub wav_key: u16,
}

#[derive(Debug, Clone, Default)]
pub struct IntermediateMetadata {
    pub kaleid: crate::kaleid::KaleidProvenance,
    pub conditional: Option<std::sync::Arc<crate::conditional::ConditionalProgram>>,
    pub title: String,
    pub subtitle: String,
    pub artist: String,
    pub subartist: String,
    pub genre: String,
    pub play_level: String,
    pub difficulty_name: String,
    pub judge_rank: Option<i32>,
    pub judge_rank_spec: Option<JudgeRankSpec>,
    pub legacy_judge_rank_spec: Option<JudgeRankSpec>,
    pub lr2_rank: Option<i32>,
    pub lr2_total: Option<i32>,
    pub lr2_branch_headers: Option<crate::model::Lr2ScoringHeaders>,
    pub initial_bpm: f64,
    pub total: Option<f64>,
    /// BMSON `info.total` is a percentage of beatoraja's default BMS TOTAL.
    pub total_is_bmson_percent: bool,
    pub bmson_popn_5k: bool,
    pub bmson_section_measures: std::ops::Range<u32>,
    pub stage_file: String,
    pub banner_file: String,
    pub backbmp_file: String,
    pub preview_file: String,
    pub volwav_percent: u8,
    pub long_note_mode: LongNoteMode,
    pub long_note_mode_defined: bool,
    pub has_bga: bool,
    /// Source BMS contains `#RANDOM` sections (beatoraja `hasRandomSequence`).
    pub has_bms_random: bool,
    /// `#URL` / `%URL` distribution URL.
    pub source_url: String,
    /// `#URL-WAV` and similar append URLs.
    pub append_url: String,
    /// Raw BMS header commands keyed by uppercased command name.
    pub bms_headers: BTreeMap<String, String>,
    pub key_mode: KeyMode,
    /// nanasi の `#TEXT00`。チャネル #99 のイベントとは別に、ミス時の表示に使う。
    pub miss_text: Option<std::sync::Arc<str>>,
    /// `#BASE 62` 相当。`true` のときオブジェクト ID は base62 換算する。
    pub base62_obj_ids: bool,
    /// BMSON `lines: []` のとき小節線を描画しない。
    pub suppress_bar_lines: bool,
}

#[derive(Debug, Clone, Default)]
pub struct IntermediateResources {
    /// Re-evaluated against selected BPM/STOP events for dynamic BMSON branches.
    pub metric_sound_slices: Vec<MetricSoundSlice>,
    pub wavs: Vec<WavDef>,
    pub bmps: Vec<BmpDef>,
    pub bpm_table: Vec<BpmDef>,
    pub stop_table: Vec<StopDef>,
    pub swbga_defs: Vec<SwBgaDef>,
}

#[derive(Debug, Clone, Copy)]
pub struct MetricSoundSlice {
    pub wav_key: u16,
    pub channel: u32,
    pub resolution: u64,
    pub pulse: u64,
    pub origin: u64,
    pub end: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct SwBgaDef {
    pub id: u16,
    pub frame_rate_ms: u32,
    pub total_time_ms: u32,
    pub line: u8,
    pub loop_mode: bool,
    pub chroma_alpha: u8,
    pub chroma_red: u8,
    pub chroma_green: u8,
    pub chroma_blue: u8,
    pub pattern: String,
}

#[derive(Debug, Clone)]
pub struct WavDef {
    pub key: u16,
    pub path: PathBuf,
    pub slice: Option<SoundSlice>,
}

#[derive(Debug, Clone)]
pub struct BmpDef {
    pub key: u16,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy)]
pub struct BpmDef {
    pub key: u16,
    pub bpm: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct StopDef {
    pub key: u16,
    pub value: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct MeasureInfo {
    pub index: u32,
    /// BMSの小節長。`#02` を丸めず、インポート中の時間計算に使う。
    pub length: f64,
    pub length_ratio_num: u32,
    pub length_ratio_den: u32,
    /// インポート中だけ使う高精度tick。最終チャート化時に通常tickへ戻す。
    pub start_tick: ChartTick,
    pub tick_len: u64,
}

#[derive(Debug, Clone)]
pub struct IntermediateObject {
    pub measure: u32,
    pub position_num: u32,
    pub position_den: u32,
    pub kind: IntermediateObjectKind,
}

#[derive(Debug, Clone)]
pub enum IntermediateObjectKind {
    KaleidNote {
        lane: Lane,
        kind: KaleidNoteKind,
        recovery: f64,
        mode: Option<LongNoteMode>,
    },
    /// A single marker spans one quarter note; paired markers alternate start/end.
    FreeZone {
        lane: Lane,
        paired: bool,
        length_ticks: Option<u64>,
    },
    BarLine,
    VisibleNote {
        lane: Lane,
        wav_key: Option<u16>,
    },
    InvisibleNote {
        lane: Lane,
        wav_key: Option<u16>,
    },
    LongChannelNote {
        lane: Lane,
        wav_key: Option<u16>,
        /// BMSON note `t` による、このLNだけのモード指定。
        mode: Option<LongNoteMode>,
        /// BMSON note `up` が明示した終端キー音か。
        explicit_end_sound: bool,
    },
    MineNote {
        lane: Lane,
        wav_key: Option<u16>,
        damage: f64,
    },
    Bgm {
        wav_key: u16,
    },
    Bga {
        bmp_key: u16,
        kind: IntermediateBgaKind,
    },
    SetBpm {
        bpm: f64,
    },
    SetNegativeBmsBpm {
        magnitude: f64,
    },
    SetExtendedBpm {
        bpm_key: u16,
    },
    Stop {
        stop_key: u16,
    },
    /// BMSON `stop_events.duration`。四分音符あたり `resolution` pulse。
    BmsonStop {
        duration_pulses: u64,
        resolution: u64,
    },
    /// SCROLL チャネル: スクロール速度倍率の変化点。
    SetScroll {
        factor: f64,
    },
    /// SPEED チャネル: 間隔倍率の変化点 (beatoraja 拡張)。
    SetSpeed {
        factor: f64,
    },
    /// `#EXRANK` / chA0: 判定ランク変更。
    SetJudgeRank {
        rank_percent: i32,
    },
    /// チャネル #97: BGM 音量変更。
    SetBgmVolume {
        volume: u8,
    },
    /// チャネル #98: KEY 音量変更。
    SetKeyVolume {
        volume: u8,
    },
    /// チャネル #99: テキスト表示。
    SetText {
        text: std::sync::Arc<str>,
    },
    /// チャネル 0B–0E: BGA レイヤ不透明度。
    SetBgaOpacity {
        kind: IntermediateBgaKind,
        opacity: u8,
    },
    /// チャネル A1–A4: BGA レイヤ ARGB。
    SetBgaArgb {
        kind: IntermediateBgaKind,
        alpha: u8,
        red: u8,
        green: u8,
        blue: u8,
    },
    /// チャネル A5: keybound BGA 切替。
    BgaKeybound {
        swbga_key: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum KaleidNoteKind {
    Potion,
    DummyLong,
    DummyTap,
    DummyMine,
    DummyPotion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntermediateBgaKind {
    Base,
    Poor,
    Layer,
    Layer2,
}

#[derive(Debug, Clone)]
pub struct LaneObject {
    pub lane: Lane,
    pub tick: ChartTick,
    pub time: TimeUs,
    pub wav_key: Option<u16>,
    pub source: LaneObjectSource,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LaneObjectSource {
    Visible,
    Invisible,
    LongChannel { mode: Option<LongNoteMode>, explicit_end_sound: bool },
    Mine { damage: f64 },
}

#[derive(Debug, Clone)]
pub enum ResolvedLaneEvent {
    Tap { lane: Lane, tick: ChartTick, time: TimeUs, wav_key: Option<u16> },
    Long { pair: LongNotePairDraft },
    Invisible { lane: Lane, tick: ChartTick, time: TimeUs, wav_key: Option<u16> },
    Mine { lane: Lane, tick: ChartTick, time: TimeUs, wav_key: Option<u16>, damage: f64 },
}

#[derive(Debug, Clone)]
pub struct LongNotePairDraft {
    pub lane: Lane,
    pub style: LongNoteStyle,
    pub start_tick: ChartTick,
    pub end_tick: ChartTick,
    pub start_time: TimeUs,
    pub end_time: TimeUs,
    pub end_wav_key: Option<u16>,
    pub wav_key: Option<u16>,
    pub mode: Option<LongNoteMode>,
}
