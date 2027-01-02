use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use bmz_core::chart::ChartIdentity;
use bmz_core::ids::{NoteId, SoundId};
use bmz_core::key_mode::{LayoutKeyMode, PlayKeyModes, RuleKeyMode, SourceKeyMode};
use bmz_core::lane::{KeyMode, LANE_COUNT, Lane};
use bmz_core::time::{ChartTick, TimeUs};

#[derive(Debug, Clone)]
pub struct PlayableChart {
    pub identity: ChartIdentity,
    pub metadata: ChartMetadata,
    pub lane_notes: [Vec<NoteEvent>; LANE_COUNT],
    pub long_notes: Vec<LongNotePair>,
    pub bgm_events: Vec<SoundEvent>,
    pub bga_events: Vec<BgaEvent>,
    pub timing_events: Vec<TimingEvent>,
    pub scroll_events: Vec<ScrollEvent>,
    pub speed_events: Vec<SpeedEvent>,
    pub judge_rank_events: Vec<JudgeRankEvent>,
    pub bgm_volume_events: Vec<ChartVolumeEvent>,
    pub key_volume_events: Vec<ChartVolumeEvent>,
    pub text_events: Vec<ChartTextEvent>,
    pub bga_opacity_events: Vec<BgaOpacityEvent>,
    pub bga_argb_events: Vec<BgaArgbEvent>,
    /// `#SWBGA` 定義。
    pub swbga_definitions: Vec<SwBgaDefinition>,
    /// チャネル A5 による keybound BGA 切替。
    pub bga_keybound_events: Vec<BgaKeyboundEvent>,
    /// BMP キー → BGA アセット ID。
    pub bga_asset_by_bmp_key: HashMap<u16, BgaAssetId>,
    pub bar_lines: Vec<BarLine>,
    pub sounds: Vec<SoundAssetRef>,
    pub bga_assets: Vec<BgaAssetRef>,
    pub total_notes: u32,
    pub end_time: TimeUs,
}

/// BMSON distinctions lost when projecting lanes, generating bars and slicing audio.
#[derive(Debug, Clone)]
pub struct BmsonSource {
    pub popn_5k: bool,
    /// Original measures at which the file supplied a line, before the start margin.
    pub section_measures: std::ops::Range<u32>,
    /// Original sound channel by SoundId. Key and mine samples have no sound channel.
    pub sound_channels: Vec<Option<u32>>,
}

#[derive(Debug, Clone)]
pub struct ChartMetadata {
    pub kaleid: crate::kaleid::KaleidProvenance,
    /// Import sets the source. Applying a play option changes only the transformation.
    pub key_modes: PlayKeyModes,
    /// Library mode for per-chart profile settings. A different #RANDOM
    /// branch or an LR2 reread can change the performed chart's key count.
    pub registered_key_mode: Option<SourceKeyMode>,
    /// Source counts after LN policy and before layout transformations or assists.
    /// Unmodified charts can compute the same counts directly.
    pub source_note_counts: Option<ChartNoteCounts>,
    /// The first player's note count of a G-BATTLE chart whose second-player lanes copy the first
    /// player's chart (no opponent given): the count before the copy, plus what the assists changed
    /// on the first player's lanes. `None` for every other chart.
    pub battle_first_player_total: Option<u32>,
    /// Amount already added to the source timeline to make room for the first note.
    pub start_note_margin: TimeUs,
    /// CONSTANT rebuilt all tick positions from absolute times, including the start margin.
    pub retimed_to_constant_bpm: bool,
    pub free_zones: Vec<FreeZone>,
    /// Isolated voices retain their original resource identity even when BMSON slices retime.
    pub isolated_sound_sources: std::collections::BTreeMap<u32, u32>,
    pub conditional: Option<std::sync::Arc<crate::conditional::ConditionalProgram>>,
    pub conditional_bgm_keys: Vec<crate::conditional::BgmKey>,
    /// LR2: OpenLR2's double `realTiming` (ms) of each lane object, for the
    /// judge comparisons that depend on its exact value. `time` is floored to µs.
    pub legacy_note_ms: Option<std::sync::Arc<std::collections::HashMap<NoteId, f64>>>,
    /// LR2: OpenLR2's `song_runtime` (ms), the length its result graphs
    /// are sampled over.
    pub legacy_song_runtime_ms: Option<f64>,
    /// A nine-key BMS branch without DSC reserves the last key for its scratch.
    pub lr2_pms_scratch: bool,
    pub conditional_evaluation_times: Vec<TimeUs>,
    pub conditional_revision: usize,
    /// The time of the first note, mine, potion or free zone the LR2 rule's AUTO SCRATCH took
    /// from the player in this chart. Undecided branches are in the chart as DEFAULT, so the
    /// play counts it only once it is settled (`GameSession::lr2_auto_scratch_settled`).
    pub lr2_auto_scratch_from: Option<TimeUs>,
    /// File syntax used to import the chart. Runtime transforms preserve this provenance.
    pub source_format: ChartSourceFormat,
    pub bmson_source: Option<std::sync::Arc<BmsonSource>>,
    pub title: String,
    pub subtitle: String,
    pub artist: String,
    pub subartist: String,
    pub genre: String,
    pub difficulty_name: String,
    pub judge_rank: Option<i32>,
    pub judge_rank_spec: Option<JudgeRankSpec>,
    /// Rank used by BMZ recordings before replay judge revision 7.
    pub legacy_judge_rank_spec: Option<JudgeRankSpec>,
    /// Original #RANK for LR2, independent of the effective DEFEXRANK.
    pub lr2_rank: Option<i32>,
    /// Integer #TOTAL read by LR2 in the selected branch.
    pub lr2_total: Option<i32>,
    /// LR2 values on the ordinary reader's branch if a BOM hides a RANDOM directive.
    pub lr2_branch_headers: Option<Lr2ScoringHeaders>,
    /// BMZ's interpretation before an OpenLR2 reread replaces the headers.
    pub pre_lr2_headers: Option<BmsScoringHeaders>,
    /// LR2's scan recognizes a `#FP/DSC` declaration on an otherwise beat-mode chart.
    pub lr2_dsc: bool,
    pub play_level: String,
    pub initial_bpm: f64,
    /// Effective BMS-scale TOTAL after BMSON percentage normalization.
    pub total: Option<f64>,
    /// Original BMSON TOTAL percentage for rule-specific gameplay calculation.
    pub bmson_total_percent: Option<f64>,
    /// Runtime-only TOTAL resolved before applying recorded beatoraja chart modifiers.
    /// Other rules can score the same chart using the original header values.
    pub beatoraja_modifier_total: Option<f64>,
    pub stage_file: String,
    pub banner_file: String,
    pub backbmp_file: String,
    pub preview_file: String,
    /// `#VOLWAV` ヘッダ (百分率、100 = 原音)。
    pub volwav_percent: u8,
    pub has_bga: bool,
    /// Source chart defines BMS `#RANDOM` sections. Distinct from player arrange options.
    pub has_bms_random: bool,
    /// `#URL` / `%URL` distribution URL.
    pub source_url: String,
    /// `#URL-WAV` and similar append URLs.
    pub append_url: String,
    /// Raw BMS header commands keyed by uppercased command name.
    pub bms_headers: BTreeMap<String, String>,
    /// nanasi の `#TEXT00` (ミス時に表示するテキスト)。未定義なら None。
    /// チャネル #99 の `text_events` には含めない。
    pub miss_text: Option<std::sync::Arc<str>>,
    /// `#LNMODE` / BMSON `ln_type`。未指定時は LR2 互換の LN (終点判定なし)。
    pub long_note_mode: LongNoteMode,
    /// True when the source chart explicitly declared its long-note mode.
    /// False means long notes should be treated as undefined until player
    /// policy resolves them.
    pub long_note_mode_defined: bool,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct ChartNoteCounts {
    pub total: u32,
    pub ln: u32,
    pub cn: u32,
    pub hcn: u32,
    #[serde(default)]
    pub hln: u32,
    pub mine: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ChartSourceFormat {
    #[default]
    Unknown,
    Bms,
    Bmson,
    Pms,
}

impl ChartSourceFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Bms => "bms",
            Self::Bmson => "bmson",
            Self::Pms => "pms",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JudgeRankSpec {
    pub value: i32,
    pub kind: JudgeRankKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BmsScoringHeaders {
    pub rank: Option<JudgeRankSpec>,
    pub legacy_rank: Option<JudgeRankSpec>,
    pub total: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lr2ScoringHeaders {
    pub rank: Option<i32>,
    pub total: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JudgeRankKind {
    /// BMS `#RANK` index, also used for BMSON `judge_rank` 0..=4.
    BmsRank,
    /// BMS `#DEFEXRANK` percent, scaled against the mode's normal rank.
    DefExRank,
    /// BMSON `judge_rank` raw percent.
    BmsonJudgeRank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LongNoteMode {
    /// 始点のみ判定。終点まで押し続ければ離さなくてよい。
    #[default]
    Ln,
    /// 始点と終点の両方で判定 (IIDX CN 相当)。
    Cn,
    /// CN + 押下中のゲージ増加 / 早離しペナルティ (IIDX HCN 相当)。
    Hcn,
    /// LN の終了時総合評価と HCN の保持ゲージを組み合わせる。
    Hln,
}

impl Default for ChartMetadata {
    fn default() -> Self {
        Self {
            kaleid: Default::default(),
            key_modes: PlayKeyModes::from_import(KeyMode::default()),
            registered_key_mode: None,
            source_note_counts: None,
            battle_first_player_total: None,
            start_note_margin: TimeUs(0),
            retimed_to_constant_bpm: false,
            free_zones: Vec::new(),
            isolated_sound_sources: Default::default(),
            conditional: None,
            conditional_bgm_keys: Vec::new(),
            legacy_note_ms: None,
            legacy_song_runtime_ms: None,
            lr2_pms_scratch: false,
            conditional_evaluation_times: Vec::new(),
            conditional_revision: 0,
            lr2_auto_scratch_from: None,
            source_format: ChartSourceFormat::Unknown,
            bmson_source: None,
            title: String::new(),
            subtitle: String::new(),
            artist: String::new(),
            subartist: String::new(),
            genre: String::new(),
            difficulty_name: String::new(),
            judge_rank: None,
            judge_rank_spec: None,
            legacy_judge_rank_spec: None,
            lr2_rank: None,
            lr2_total: None,
            lr2_branch_headers: None,
            pre_lr2_headers: None,
            lr2_dsc: false,
            play_level: String::new(),
            initial_bpm: 0.0,
            total: None,
            bmson_total_percent: None,
            beatoraja_modifier_total: None,
            stage_file: String::new(),
            banner_file: String::new(),
            backbmp_file: String::new(),
            preview_file: String::new(),
            volwav_percent: 100,
            has_bga: false,
            has_bms_random: false,
            source_url: String::new(),
            append_url: String::new(),
            bms_headers: BTreeMap::new(),
            miss_text: None,
            long_note_mode: LongNoteMode::default(),
            long_note_mode_defined: false,
        }
    }
}

/// beatoraja default #TOTAL for the resolved number of scored notes.
/// BMSON percentages are relative to this value, including counted CN/HCN ends.
pub fn beatoraja_default_total(mode: RuleKeyMode, total_notes: u32) -> f64 {
    let n = f64::from(total_notes);
    if mode.is_keyboard() {
        300.0_f64.max(7.605 * (n + 100.0) / (0.01 * n + 6.5))
    } else {
        260.0_f64.max(7.605 * n / (0.01 * n + 6.5))
    }
}

impl ChartMetadata {
    pub fn lr2_comparison_headers(&self) -> Lr2ScoringHeaders {
        self.lr2_branch_headers
            .unwrap_or(Lr2ScoringHeaders { rank: self.lr2_rank, total: self.lr2_total })
    }

    /// File-level feature, including blocks excluded by the static RANDOM selection.
    pub fn has_conditional(&self) -> bool {
        self.conditional.is_some() || self.bms_headers.contains_key("CONDITIONAL")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    Tap,
    LongStart,
    LongEnd,
    Invisible,
    Mine,
    Potion,
    DummyTap,
    DummyLongStart,
    DummyLongEnd,
    DummyMine,
    DummyPotion,
    /// One representative judgement for a merged scratch free zone.
    FreeZoneEnd,
}

impl NoteKind {
    pub const fn is_dummy(self) -> bool {
        matches!(
            self,
            Self::DummyTap
                | Self::DummyLongStart
                | Self::DummyLongEnd
                | Self::DummyMine
                | Self::DummyPotion
        )
    }

    pub const fn is_scored_head(self) -> bool {
        matches!(self, Self::Tap | Self::LongStart | Self::FreeZoneEnd)
    }

    pub const fn is_scheduled_keysound(self) -> bool {
        matches!(self, Self::Tap | Self::LongStart | Self::LongEnd)
    }
}

#[derive(Debug, Clone)]
pub struct FreeZone {
    pub note_id: NoteId,
    pub lane: Lane,
    pub start_tick: ChartTick,
    pub start_sub_tick: u32,
    pub end_tick: ChartTick,
    pub end_sub_tick: u32,
    pub start_time: TimeUs,
    pub end_time: TimeUs,
    /// Both ends of a touching LN are included, even when one end lies outside.
    pub inner_notes: Vec<NoteId>,
}

#[derive(Debug, Clone)]
pub struct NoteEvent {
    pub id: NoteId,
    pub lane: Lane,
    pub kind: NoteKind,
    pub tick: ChartTick,
    /// Fraction of a tick in IMPORT_TICK_SCALE units, shared with bar lines.
    pub sub_tick: u32,
    pub time: TimeUs,
    pub sound: Option<SoundId>,
    /// 同じノート位置へ重ねられた追加キー音。BMSONの複数sound_channelで使用する。
    pub layered_sounds: Vec<SoundId>,
    /// Mine damage or Potion recovery in gauge percentage points. Other kinds use None.
    pub damage: Option<f64>,
}

impl NoteEvent {
    pub fn scroll_tick(&self) -> f64 {
        crate::timing::fractional_tick(self.tick, self.sub_tick)
    }

    pub fn sounds(&self) -> impl Iterator<Item = SoundId> + '_ {
        self.sound.into_iter().chain(self.layered_sounds.iter().copied())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongNoteStyle {
    ChannelPair,
    LnObj,
}

#[derive(Debug, Clone)]
pub struct LongNotePair {
    pub lane: Lane,
    pub style: LongNoteStyle,
    pub mode: Option<LongNoteMode>,
    pub start_note_id: NoteId,
    pub end_note_id: NoteId,
    pub start_tick: ChartTick,
    pub start_sub_tick: u32,
    pub end_tick: ChartTick,
    pub end_sub_tick: u32,
    pub start_time: TimeUs,
    pub end_time: TimeUs,
    pub sound: Option<SoundId>,
}

/// Look up LN starts for the current chart state. Rebuild after changing note
/// order, IDs or kinds, or after changing the pair list.
pub struct LongNoteStarts {
    by_id: HashMap<(Lane, NoteId), LongNoteStart>,
}

#[derive(Default)]
struct LongNoteStart {
    first_index: Option<usize>,
    has_dummy: bool,
    has_non_dummy: bool,
}

impl LongNoteStarts {
    pub(crate) fn new(lane_notes: &[Vec<NoteEvent>; LANE_COUNT], pairs: &[LongNotePair]) -> Self {
        let mut by_id = HashMap::<_, LongNoteStart>::with_capacity(pairs.len());
        let mut lanes_with_starts = [false; LANE_COUNT];
        for pair in pairs {
            by_id.entry((pair.lane, pair.start_note_id)).or_default();
            lanes_with_starts[pair.lane.index()] = true;
        }
        for lane in Lane::ALL.into_iter().filter(|lane| lanes_with_starts[lane.index()]) {
            for (index, note) in lane_notes[lane.index()].iter().enumerate() {
                if let Some(start) = by_id.get_mut(&(lane, note.id)) {
                    start.first_index.get_or_insert(index);
                    // Conditional materialization can assign a shared ID to several notes.
                    // Keep the first match for sound lookup and both kinds for any-match tests.
                    start.has_dummy |= note.kind.is_dummy();
                    start.has_non_dummy |= !note.kind.is_dummy();
                }
            }
        }
        Self { by_id }
    }

    pub fn is_dummy(&self, pair: &LongNotePair) -> bool {
        self.by_id.get(&(pair.lane, pair.start_note_id)).is_some_and(|start| start.has_dummy)
    }

    pub(crate) fn has_non_dummy(&self, pair: &LongNotePair) -> bool {
        self.by_id.get(&(pair.lane, pair.start_note_id)).is_some_and(|start| start.has_non_dummy)
    }

    pub(crate) fn first_index(&self, pair: &LongNotePair) -> Option<usize> {
        self.by_id.get(&(pair.lane, pair.start_note_id)).and_then(|start| start.first_index)
    }
}

#[derive(Debug, Clone)]
pub struct SoundEvent {
    pub tick: ChartTick,
    /// Retained when a BGM sound becomes a playable note.
    pub sub_tick: u32,
    pub time: TimeUs,
    pub sound: SoundId,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimingEventKind {
    BpmChange {
        bpm: f64,
    },
    /// A negative extended BMS BPM. A paired BPM change with its positive
    /// magnitude follows at the same position.
    BpmReflection,
    Stop {
        duration_us: i64,
    },
}

impl TimingEventKind {
    pub const fn is_bpm_reflection(self) -> bool {
        matches!(self, Self::BpmReflection)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimingEvent {
    pub tick: ChartTick,
    /// Fraction of a tick at the BPM/STOP boundary, in IMPORT_TICK_SCALE units.
    pub sub_tick: u32,
    pub time: TimeUs,
    pub kind: TimingEventKind,
}

/// SCROLL チャネルで指定されたスクロール速度倍率の変化点。
/// 判定時刻には影響せず、譜面の見た目だけを変える（factor>1.0 で速く流れる、
/// factor<0 で逆スクロール等）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollEvent {
    pub tick: ChartTick,
    pub sub_tick: u32,
    pub time: TimeUs,
    pub factor: f64,
}

impl ScrollEvent {
    pub fn scroll_tick(&self) -> f64 {
        crate::timing::fractional_tick(self.tick, self.sub_tick)
    }
}

/// SPEED チャネルで指定された間隔倍率の変化点。SCROLL とは別系統で、
/// beatoraja 拡張の `#SPEEDxx` 系をサポートする譜面で使われる。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeedEvent {
    pub tick: ChartTick,
    /// Fraction of a tick at this interpolation point, in IMPORT_TICK_SCALE units.
    pub sub_tick: u32,
    pub time: TimeUs,
    pub factor: f64,
}

impl SpeedEvent {
    pub fn scroll_tick(&self) -> f64 {
        crate::timing::fractional_tick(self.tick, self.sub_tick)
    }
}

/// `#EXRANK` / chA0 による判定ランク変更イベント。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JudgeRankEvent {
    pub tick: ChartTick,
    pub time: TimeUs,
    /// beatoraja 準拠の判定窓倍率 (%) 。25=VERYHARD, 100=EASY 等。
    pub rank_percent: i32,
}

/// BMS チャネル #97 (BGM) / #98 (KEY) による音量変更イベント。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChartVolumeEvent {
    pub tick: ChartTick,
    pub time: TimeUs,
    /// 0x01..=0xFF (255 = 原音)。
    pub value: u8,
}

/// BMS `#TEXT` / チャネル #99 によるテキスト表示イベント。
///
/// 同じ定義を参照するイベントは文字列を共有する。空文字も表示を消すイベント。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartTextEvent {
    pub tick: ChartTick,
    pub time: TimeUs,
    pub text: std::sync::Arc<str>,
}

/// BMS チャネル 0B–0E による BGA レイヤ不透明度変更。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgaOpacityEvent {
    pub tick: ChartTick,
    pub time: TimeUs,
    pub layer: BgaEventKind,
    /// 0x01..=0xFF (255 = 不透明)。
    pub opacity: u8,
}

/// BMS チャネル A1–A4 / `#ARGB` による BGA レイヤ色変更。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgaArgbEvent {
    pub tick: ChartTick,
    pub time: TimeUs,
    pub layer: BgaEventKind,
    pub alpha: u8,
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

#[derive(Debug, Clone)]
pub struct SwBgaDefinition {
    pub id: u16,
    pub frame_rate_ms: u32,
    pub total_time_ms: u32,
    /// 対象キー通道 (11–18 / 21–28)。
    pub line: u8,
    pub loop_mode: bool,
    pub chroma_alpha: u8,
    pub chroma_red: u8,
    pub chroma_green: u8,
    pub chroma_blue: u8,
    pub pattern_bmp_keys: Vec<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgaKeyboundEvent {
    pub tick: ChartTick,
    pub time: TimeUs,
    pub swbga_id: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarLine {
    pub measure: u32,
    pub tick: ChartTick,
    /// Fraction of a public tick in IMPORT_TICK_SCALE units.
    pub sub_tick: u32,
    pub time: TimeUs,
}

impl BarLine {
    pub fn scroll_tick(&self) -> f64 {
        crate::timing::fractional_tick(self.tick, self.sub_tick)
    }
}

#[derive(Debug, Clone)]
pub struct SoundAssetRef {
    pub id: SoundId,
    pub path: PathBuf,
    pub slice: Option<SoundSlice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SoundSlice {
    pub start_us: u64,
    /// `None` はファイル終端まで再生する。
    pub duration_us: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BgaAssetId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgaEventKind {
    Base,
    Poor,
    Layer,
    /// BMS チャネル 0A (Overlay2)。
    Layer2,
}

#[derive(Debug, Clone)]
pub struct BgaEvent {
    pub tick: ChartTick,
    pub time: TimeUs,
    /// `None` は未定義 BMP 指定による、そのレイヤーの clear を表す。
    pub asset: Option<BgaAssetId>,
    pub kind: BgaEventKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgaAssetKind {
    Static,
    Video,
}

#[derive(Debug, Clone)]
pub struct BgaAssetRef {
    pub id: BgaAssetId,
    pub path: PathBuf,
    pub kind: BgaAssetKind,
}

impl PlayableChart {
    pub const fn source_key_mode(&self) -> SourceKeyMode {
        self.metadata.key_modes.source()
    }

    pub fn profile_key_mode(&self) -> SourceKeyMode {
        self.metadata.registered_key_mode.unwrap_or(self.source_key_mode())
    }

    pub const fn layout_key_mode(&self) -> LayoutKeyMode {
        self.metadata.key_modes.layout()
    }

    /// Last placement, excluding poor-only BGA, timing events and PCM tails.
    pub fn last_placement_time(&self, include_layer2: bool) -> TimeUs {
        self.lane_notes
            .iter()
            .flatten()
            .map(|note| note.time)
            .chain(self.bgm_events.iter().map(|event| event.time))
            .chain(self.bga_events.iter().filter_map(|event| match event.kind {
                BgaEventKind::Base | BgaEventKind::Layer => Some(event.time),
                BgaEventKind::Layer2 if include_layer2 => Some(event.time),
                _ => None,
            }))
            .chain(std::iter::once(self.end_time))
            .max()
            .unwrap_or(self.end_time)
    }

    pub fn is_free_zone_inner(&self, id: NoteId) -> bool {
        self.metadata.free_zones.iter().any(|zone| zone.inner_notes.contains(&id))
    }

    pub fn is_dummy_long(&self, pair: &LongNotePair) -> bool {
        self.lane_notes[pair.lane.index()]
            .iter()
            .any(|note| note.id == pair.start_note_id && note.kind.is_dummy())
    }

    /// `is_dummy_long` for every pair in chart order. Rebuild after changing notes or pairs.
    /// Only index dummy IDs on lanes with long notes. An ID can have several placements.
    pub fn dummy_long_flags(&self) -> Vec<bool> {
        let mut dummy_ids: [Option<HashSet<NoteId>>; LANE_COUNT] = std::array::from_fn(|_| None);
        self.long_notes
            .iter()
            .map(|pair| {
                let ids = dummy_ids[pair.lane.index()].get_or_insert_with(|| {
                    self.notes_for_lane(pair.lane)
                        .iter()
                        .filter(|note| note.kind.is_dummy())
                        .map(|note| note.id)
                        .collect()
                });
                ids.contains(&pair.start_note_id)
            })
            .collect()
    }

    pub fn long_note_starts(&self) -> LongNoteStarts {
        LongNoteStarts::new(&self.lane_notes, &self.long_notes)
    }

    pub fn notes_for_lane(&self, lane: Lane) -> &[NoteEvent] {
        &self.lane_notes[lane.index()]
    }

    /// The index of the first note of `lane` whose time is not before `time`, in stored order.
    /// A stored order that is not sorted by time (OpenLR2 stores sub-millisecond neighbours by
    /// their truncated milliseconds) has no partition point, so this takes the first one, which
    /// never skips a note at or after `time`. For a sorted lane it equals `partition_point`.
    pub fn first_note_index_at_or_after(&self, lane: Lane, time: TimeUs) -> usize {
        let notes = self.notes_for_lane(lane);
        notes.iter().position(|note| note.time >= time).unwrap_or(notes.len())
    }

    pub fn note_by_id(&self, id: NoteId) -> Option<&NoteEvent> {
        self.lane_notes.iter().flatten().find(|note| note.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_note_starts_keep_lane_first_match_and_both_note_kinds() {
        let mut lanes = std::array::from_fn(|_| Vec::new());
        let note = |lane, id, kind| NoteEvent {
            lane,
            id: NoteId(id),
            kind,
            tick: ChartTick(0),
            sub_tick: 0,
            time: TimeUs(0),
            sound: None,
            layered_sounds: Vec::new(),
            damage: None,
        };
        let pair = |lane, id| LongNotePair {
            lane,
            style: LongNoteStyle::ChannelPair,
            mode: None,
            start_note_id: NoteId(id),
            end_note_id: NoteId(id + 1),
            start_tick: ChartTick(0),
            start_sub_tick: 0,
            end_tick: ChartTick(1),
            end_sub_tick: 0,
            start_time: TimeUs(0),
            end_time: TimeUs(1),
            sound: None,
        };
        lanes[Lane::Key1.index()].extend([
            note(Lane::Key1, 0, NoteKind::Tap),
            note(Lane::Key1, 1, NoteKind::LongStart),
            note(Lane::Key1, 1, NoteKind::DummyLongStart),
        ]);
        lanes[Lane::Key2.index()].push(note(Lane::Key2, 1, NoteKind::LongStart));
        let pairs = [pair(Lane::Key1, 1), pair(Lane::Key2, 1), pair(Lane::Key1, 3)];
        let starts = LongNoteStarts::new(&lanes, &pairs);

        assert_eq!(starts.first_index(&pairs[0]), Some(1));
        assert!(starts.is_dummy(&pairs[0]));
        assert!(starts.has_non_dummy(&pairs[0]));
        assert_eq!(starts.first_index(&pairs[1]), Some(0));
        assert!(!starts.is_dummy(&pairs[1]));
        assert!(starts.has_non_dummy(&pairs[1]));
        assert_eq!(starts.first_index(&pairs[2]), None);
        assert!(!starts.is_dummy(&pairs[2]));
        assert!(!starts.has_non_dummy(&pairs[2]));
    }
}
