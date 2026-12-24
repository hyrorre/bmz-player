//! KaleidBeat の実行時分岐。構文解析はロード時、採択後は中間譜面を再正規化する。
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    import::{
        AssetLookup, error::ImportError, intermediate::*, normalize::normalize_chart_with_assets,
    },
    model::*,
    timing::{IMPORT_TICK_SCALE, TICKS_PER_MEASURE},
};

use bmz_core::{
    ids::{NoteId, SoundId},
    lane::Lane,
    time::{ChartTick, TimeUs},
};

mod bmson;
pub(crate) use bmson::compile_bmson;

pub type BgmKey = (u32, u32, u32, u64, u32);

/// Preserve BGM provenance through options that move notes to/from BGM lanes.
pub struct ConditionalAudioKeys(BTreeMap<(u64, u32), std::collections::VecDeque<BgmKey>>);

impl ConditionalAudioKeys {
    pub fn capture(chart: &PlayableChart) -> Self {
        let mut keys: BTreeMap<_, std::collections::VecDeque<_>> = BTreeMap::new();
        for (event, key) in chart.bgm_events.iter().zip(&chart.metadata.conditional_bgm_keys) {
            keys.entry((event.tick.0, event.sound.0)).or_default().push_back(*key);
        }
        for note in chart.lane_notes.iter().flatten() {
            for (layer, sound) in note.sounds().enumerate() {
                let origin = (1u64 << 63) | (u64::from(note.id.0) << 32) | u64::from(sound.0);
                keys.entry((note.tick.0, sound.0)).or_default().push_back((
                    0,
                    0,
                    1,
                    origin,
                    layer as u32,
                ));
            }
        }
        Self(keys)
    }

    pub fn apply(mut self, chart: &mut PlayableChart) {
        chart.metadata.conditional_bgm_keys = chart
            .bgm_events
            .iter()
            .map(|event| {
                self.0
                    .get_mut(&(event.tick.0, event.sound.0))
                    .and_then(|keys| keys.pop_front())
                    .unwrap_or((u32::MAX, event.tick.0 as u32, 1, u64::from(event.sound.0), 0))
            })
            .collect();
    }
}

#[derive(Debug, Clone)]
pub struct Condition {
    pub variable: String,
    pub operator: String,
    pub value: f64,
}

impl Condition {
    fn parse(text: &str) -> Result<Self, ImportError> {
        for op in [">=", "<=", "==", "!=", ">", "<"] {
            if let Some((name, value)) = text.split_once(op) {
                let variable = name.trim().to_ascii_uppercase();
                if ![
                    "SCORE", "RATE", "COMBO", "MAXCOMBO", "PGREAT", "GREAT", "GOOD", "BAD", "POOR",
                    "MISS", "GAUGE", "LAMP", "AUTO",
                ]
                .contains(&variable.as_str())
                {
                    return Err(invalid("unknown CONDITIONAL variable"));
                }
                let value: f64 = value.trim().parse().map_err(|_| invalid("invalid WHEN value"))?;
                if !value.is_finite() {
                    return Err(invalid("non-finite WHEN value"));
                }
                return Ok(Self { variable, operator: op.into(), value });
            }
        }
        Err(invalid("WHEN requires a comparison"))
    }
    pub fn matches(&self, value: f64) -> bool {
        match self.operator.as_str() {
            ">=" => value >= self.value,
            "<=" => value <= self.value,
            "==" => value == self.value,
            "!=" => value != self.value,
            ">" => value > self.value,
            "<" => value < self.value,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn import(text: &str) -> Result<PlayableChart, ImportError> {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(text.as_bytes()).unwrap();
        Ok(crate::import::import_chart(file.path(), Some(1), false)?.chart)
    }
    const HEAD: &str = "#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n";

    #[test]
    fn default_counts_and_all_assets_with_stable_notes() {
        let chart = import(&format!("{HEAD}#00111:01\n#CONDITIONAL 2\n#WHEN SCORE>=2\n#00311:0202\n#DEFAULT\n#00311:01\n#ENDCONDITIONAL\n")).unwrap();
        assert_eq!(chart.total_notes, 2);
        assert_eq!(chart.sounds.len(), 2);
        let program = chart.metadata.conditional.as_ref().unwrap();
        let selected = program.materialize(&[Some(0)]).unwrap();
        assert_eq!(selected.total_notes, 3);
        assert_eq!(selected.lane_notes[1][0].id, chart.lane_notes[1][0].id);
        assert_eq!(program.evaluation_time(0, &chart), TimeUs(4_000_000));
    }

    #[test]
    fn keyboard_branches_distinguish_simultaneous_visible_and_invisible_lanes() {
        use crate::import::{BmsRandomSource, import_chart_bytes_with_random_source};

        for (mode, x, key_x, visible, hidden) in [
            ("keyboard-24k", 25, 17, Lane::WheelUp, Lane::Key17),
            ("keyboard-24k-double", 34, 1, Lane::Key32, Lane::Key1),
        ] {
            let bmson = serde_json::json!({
                "version": "1.0.0",
                "info": {"title":"T", "artist":"A", "genre":"G", "level":1,
                         "mode_hint":mode, "resolution":240, "init_bpm":120},
                "sound_channels": [{"name":"a.wav","notes":[{"x":x,"y":240,"l":0,"c":false}]}],
                "key_channels": [{"name":"b.wav","notes":[{"x":key_x,"y":240}]}],
                "conditional_blocks": [{"y":960,"branches":[
                    {"when":"SCORE>=1", "sound_channels":[
                        {"name":"c.wav","notes":[{"x":1,"y":1200,"l":0,"c":false}]}
                    ]},
                    {"default":true}
                ]}]
            });
            let chart = import_chart_bytes_with_random_source(
                std::path::Path::new("keyboard.bmson"),
                bmson.to_string().as_bytes(),
                BmsRandomSource::Seed(None),
                false,
            )
            .unwrap()
            .chart;
            let ids = |chart: &PlayableChart| {
                let tap = &chart.lane_notes[visible.index()][0];
                let key = &chart.lane_notes[hidden.index()][0];
                assert_eq!((tap.kind, key.kind), (NoteKind::Tap, NoteKind::Invisible));
                assert_eq!(tap.time, key.time);
                assert_ne!(tap.id, key.id, "{mode}");
                (tap.id, key.id)
            };
            let initial = ids(&chart);
            let selected =
                chart.metadata.conditional.as_ref().unwrap().materialize(&[Some(0)]).unwrap();
            assert_eq!(selected.total_notes, chart.total_notes + 1);
            assert_eq!(ids(&selected), initial);
        }
    }

    #[test]
    fn distinct_subtick_notes_keep_distinct_ids() {
        let data = format!("0101{}", "00".repeat(8190));
        let chart = import(&format!("{HEAD}#CONDITIONAL 0\n#WHEN AUTO==1\n#00111:{data}\n#DEFAULT\n#00111:{data}\n#ENDCONDITIONAL\n")).unwrap();
        let notes = &chart.lane_notes[bmz_core::lane::Lane::Key1.index()];
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].tick, notes[1].tick);
        assert_ne!(notes[0].id, notes[1].id);
        assert_ne!(notes[0].time, notes[1].time);
    }

    #[test]
    fn fractional_evaluation_keeps_import_time_precision_and_start_margin() {
        let data = format!("0101{}", "00".repeat(8190));
        let mut chart = import(&format!("{HEAD}#00011:01\n#00111:{data}\n#CONDITIONAL 1.0001220703125\n#WHEN AUTO==1\n#00211:01\n#DEFAULT\n#ENDCONDITIONAL\n")).unwrap();
        crate::start_margin::apply_start_note_margin(&mut chart);
        let program = chart.metadata.conditional.as_ref().unwrap();
        assert_eq!(program.evaluation_time(0, &chart), TimeUs(3_000_244));
        let selected = program.materialize(&[Some(0)]).unwrap();
        assert_eq!(program.evaluation_time(0, &selected), TimeUs(3_000_244));
    }

    #[test]
    fn bpm_stop_and_future_measure_length_retime_following_branch() {
        let chart = import(&format!("{HEAD}#BPM01 240\n#STOP01 192\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00108:01\n#00109:01\n#00202:0.5\n#DEFAULT\n#ENDCONDITIONAL\n#CONDITIONAL 3\n#WHEN AUTO==1\n#00411:02\n#DEFAULT\n#00411:01\n#ENDCONDITIONAL\n")).unwrap();
        let p = chart.metadata.conditional.as_ref().unwrap();
        assert_eq!(p.evaluation_time(1, &chart), TimeUs(6_000_000));
        let selected = p.materialize(&[Some(0), None]).unwrap();
        assert_eq!(p.evaluation_time(0, &selected), TimeUs(2_000_000));
        assert_eq!(p.evaluation_time(1, &selected), TimeUs(4_500_000));
        assert_eq!(selected.lane_notes.iter().flatten().next().unwrap().time, TimeUs(5_500_000));
    }

    #[test]
    fn ln_can_link_common_head_to_branch_end() {
        let chart = import(&format!("{HEAD}#LNOBJ ZZ\n#00011:01\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00211:ZZ\n#DEFAULT\n#00311:ZZ\n#ENDCONDITIONAL\n")).unwrap();
        assert_eq!(chart.long_notes.len(), 1);
        let selected =
            chart.metadata.conditional.as_ref().unwrap().materialize(&[Some(0)]).unwrap();
        assert_eq!(selected.long_notes[0].start_note_id, chart.long_notes[0].start_note_id);
        assert_eq!(selected.long_notes[0].end_time, TimeUs(4_000_000));
    }

    #[test]
    fn hln_alternatives_keep_distinct_preloaded_voices_for_same_position() {
        let chart = import(&format!("{HEAD}#LNMODE 4\n#CONDITIONAL 1\n#WHEN AUTO==1\n#00251:02\n#00351:02\n#DEFAULT\n#00251:01\n#00351:01\n#ENDCONDITIONAL\n")).unwrap();
        let selected =
            chart.metadata.conditional.as_ref().unwrap().materialize(&[Some(0)]).unwrap();
        let old = chart.long_notes[0].sound.unwrap();
        let new = selected.long_notes[0].sound.unwrap();
        assert_ne!(old, new);
        assert!(chart.sounds.iter().find(|a| a.id == old).unwrap().path.ends_with("a.wav"));
        assert!(chart.sounds.iter().find(|a| a.id == new).unwrap().path.ends_with("b.wav"));
    }

    #[test]
    fn hln_and_bga_resources_cover_combinations_of_independent_blocks() {
        let chart = import(&format!("{HEAD}#HLNOBJ ZZ\n#BMP01 branch.mpg\n#CONDITIONAL 0\n#WHEN AUTO==1\n#00111:01\n#DEFAULT\n#ENDCONDITIONAL\n#CONDITIONAL 2\n#WHEN AUTO==1\n#00311:ZZ\n#00304:01\n#DEFAULT\n#ENDCONDITIONAL\n")).unwrap();
        assert!(chart.metadata.has_bga);
        let selected =
            chart.metadata.conditional.as_ref().unwrap().materialize(&[Some(0), Some(0)]).unwrap();
        let sound = selected.long_notes[0].sound.unwrap();
        assert!(
            chart.sounds.iter().any(|asset| asset.id == sound && asset.path.ends_with("a.wav"))
        );
    }

    #[test]
    fn dropped_program_lines_keep_common_and_outer_default() {
        let kept = |text: &str| {
            let mut lines = DroppedProgramLines::default();
            text.lines().filter(|l| lines.keeps(l)).collect::<Vec<_>>().join("|")
        };
        assert_eq!(
            kept("#A\n#CONDITIONAL 1\n#WHEN X\n#B\n#DEFAULT\n#C\n#ENDCONDITIONAL\n#D"),
            "#A|#C|#D"
        );
        // A nested block drops its lines and the rest of the outer DEFAULT after it.
        assert_eq!(
            kept(
                "#CONDITIONAL 1\n#DEFAULT\n#A\n#CONDITIONAL 1\n#DEFAULT\n#B\n#ENDCONDITIONAL\n#C\n#ENDCONDITIONAL\n#D"
            ),
            "#A|#D"
        );
        // Outside a block, #DEFAULT / #WHEN only drop themselves; a stray #ENDCONDITIONAL is ignored.
        assert_eq!(kept("#WHEN X\n#A\n#DEFAULT\n#B\n#ENDCONDITIONAL\n#C"), "#A|#B|#C");
        assert!(DroppedProgramLines::is_directive(" #when x"));
        assert!(!DroppedProgramLines::is_directive("#DEF 1"));
    }

    #[test]
    fn malformed_branches_fall_back_with_partial_provenance() {
        for body in [
            "#CONDITIONAL 1\n#WHEN AUTO==1\n#00011:01\n#DEFAULT\n#ENDCONDITIONAL",
            "#CONDITIONAL 1.5\n#WHEN AUTO==1\n#00102:0.5\n#DEFAULT\n#ENDCONDITIONAL",
            "#CONDITIONAL 1\n#WHEN AUTO==1\n#WAV01 other.wav\n#DEFAULT\n#ENDCONDITIONAL",
            "#CONDITIONAL 1\n#WHEN AUTO==1\n#00211:01\n#ENDCONDITIONAL",
            "#CONDITIONAL 1\n#WHEN TYPO==1\n#DEFAULT\n#ENDCONDITIONAL",
            "#WHEN AUTO==1\n#00211:01\n#DEFAULT\n#ENDCONDITIONAL",
            "#DEFAULT\n#00211:01",
        ] {
            let chart = import(&format!("{HEAD}{body}\n")).unwrap();
            assert!(chart.metadata.kaleid.partial(), "{body}");
            assert!(chart.metadata.kaleid.source.conditional);
            assert!(chart.metadata.conditional.is_none());
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConditionalBlock {
    pub position: f64,
    pub conditions: Vec<Condition>,
    branches: Vec<IntermediateChart>,
    lengths: Vec<BTreeMap<u32, f64>>,
}

type ChartTransform = dyn Fn(&mut PlayableChart) + Send + Sync;

/// Which part of the source text a line belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineOwner {
    /// Read whichever branches are chosen.
    Common,
    /// `#CONDITIONAL` / `#WHEN` / `#ELSEWHEN` / `#DEFAULT` / `#ENDCONDITIONAL`.
    Directive,
    /// A line of one branch of one block.
    Branch { block: u32, branch: u32 },
}

/// What a program needs to give its branches OpenLR2's clock: the source text split by owner, and
/// the notes' IDs by the key OpenLR2's object they are made from has.
#[derive(Debug)]
pub(crate) struct OpenLr2Source {
    /// The lines of the text OpenLR2 reads, before the BMZ extension lines are blanked.
    pub lines: Vec<(LineOwner, Box<str>)>,
    pub pms: bool,
    /// Whether the lanes are built with OpenLR2's lane construction (not a `.pms` or `#FP/DSC` chart).
    pub rebuild_lanes: bool,
    /// The key mode LR2's scan of the whole file decides, when the lanes are rebuilt.
    pub key_mode: Option<bmz_core::lane::KeyMode>,
    pub note_ids: BTreeMap<crate::import::openlr2_objects::Lr2NoteKey, u32>,
    /// The first ID after the table's.
    pub first_extra_id: u32,
}

#[derive(Clone)]
pub struct ConditionalProgram {
    pub blocks: Vec<ConditionalBlock>,
    /// Original possible LN kinds: undefined, LN, CN, HCN, HLN (bits 0..4).
    pub source_ln_modes: u8,
    common: IntermediateChart,
    common_chunks: Vec<(IntermediateChart, BTreeMap<u32, f64>)>,
    source: PathBuf,
    positions: BTreeMap<(NoteSlot, SourcePosition), u32>,
    voice_ids: BTreeMap<(u32, u32, usize), SoundId>,
    bga_assets: Option<Vec<BgaAssetRef>>,
    pub margin: TimeUs,
    pub transform: Option<Arc<ChartTransform>>,
    /// Set when the branches take OpenLR2's clock (an LR2 re-read of a BMS chart).
    openlr2: Option<Arc<OpenLr2Source>>,
    /// Set at import when the text OpenLR2 reads does not show the program's blocks and branches
    /// (a UTF-8 BOM that hides a directive line): the LR2 re-read keeps BMZ's clock and headers.
    openlr2_unreadable: bool,
}

impl std::fmt::Debug for ConditionalProgram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConditionalProgram")
            .field("blocks", &self.blocks.len())
            .finish_non_exhaustive()
    }
}

fn invalid(message: &str) -> ImportError {
    ImportError::InvalidChart { message: format!("CONDITIONAL: {message}") }
}

fn channel(line: &str) -> Option<(u32, &str, &str)> {
    let (head, data) = line.strip_prefix('#')?.split_once(':')?;
    if head.len() != 5 || !head.is_ascii() {
        return None;
    }
    Some((head[..3].parse().ok()?, &head[3..], data))
}

struct SourceBlock {
    position: f64,
    conditions: Vec<Condition>,
    branches: Vec<String>,
    default: bool,
}

fn directive(line: &str) -> (&str, &str) {
    let command = line.trim().strip_prefix('#').unwrap_or("").trim_start();
    command.split_once(char::is_whitespace).unwrap_or((command, ""))
}

/// Which lines an invalid program keeps: the lines outside every block and the lines of the
/// DEFAULT branch of each outermost block. Directive lines never stay.
#[derive(Default, Clone)]
pub(crate) struct DroppedProgramLines {
    depth: usize,
    keep_default: bool,
}

impl DroppedProgramLines {
    /// Whether `line` is a directive line. Does not change the state.
    pub(crate) fn is_directive(line: &str) -> bool {
        let name = directive(line).0;
        ["CONDITIONAL", "WHEN", "ELSEWHEN", "DEFAULT", "ENDCONDITIONAL"]
            .iter()
            .any(|d| name.eq_ignore_ascii_case(d))
    }

    /// Whether `line` stays. Feed every line in order.
    pub(crate) fn keeps(&mut self, line: &str) -> bool {
        let name = directive(line).0;
        if name.eq_ignore_ascii_case("CONDITIONAL") {
            self.depth += 1;
            self.keep_default = false;
            false
        } else if name.eq_ignore_ascii_case("WHEN") || name.eq_ignore_ascii_case("ELSEWHEN") {
            self.keep_default = false;
            false
        } else if name.eq_ignore_ascii_case("DEFAULT") {
            self.keep_default = self.depth == 1;
            false
        } else if name.eq_ignore_ascii_case("ENDCONDITIONAL") {
            self.depth = self.depth.saturating_sub(1);
            self.keep_default = false;
            false
        } else {
            self.depth == 0 || self.keep_default
        }
    }
}

/// Invalid programs retain common and DEFAULT content, with explicit provenance.
pub(crate) fn compile(
    text: &str,
    source: &Path,
    mut parse: impl FnMut(&str) -> Result<IntermediateChart, ImportError>,
) -> Result<IntermediateChart, ImportError> {
    match compile_checked(text, source, &mut parse) {
        Ok(chart) => Ok(chart),
        Err(error) => {
            let mut fallback = String::new();
            let mut lines = DroppedProgramLines::default();
            for line in text.lines() {
                if lines.keeps(line) {
                    fallback.push_str(line);
                    fallback.push('\n');
                }
            }
            let mut chart = parse(&fallback)?;
            chart.metadata.kaleid.declared.conditional = true;
            chart.metadata.kaleid.source.conditional = true;
            chart.metadata.kaleid.diagnostics.push(error.to_string());
            Ok(chart)
        }
    }
}

/// Headers are global; branches contain channel rows only.
fn compile_checked(
    text: &str,
    source: &Path,
    mut parse: impl FnMut(&str) -> Result<IntermediateChart, ImportError>,
) -> Result<IntermediateChart, ImportError> {
    if !text.lines().any(|line| {
        matches!(
            directive(line).0.to_ascii_uppercase().as_str(),
            "CONDITIONAL" | "WHEN" | "ELSEWHEN" | "DEFAULT" | "ENDCONDITIONAL"
        )
    }) {
        return parse(text);
    }
    let mut headers = String::new();
    let mut common_rows = String::new();
    let mut common_segments = Vec::new();
    let mut blocks = Vec::<SourceBlock>::new();
    let mut current: Option<SourceBlock> = None;
    for raw in text.lines() {
        let line = raw.trim();
        let (command, value) = directive(line);
        match command.to_ascii_uppercase().as_str() {
            "CONDITIONAL" => {
                if current.is_some() {
                    return Err(invalid("nested blocks are unsupported"));
                }
                common_segments.push(std::mem::take(&mut common_rows));
                let position: f64 =
                    value.trim().parse().map_err(|_| invalid("invalid evaluation position"))?;
                if !position.is_finite() || !(0.0..=999.999999).contains(&position) {
                    return Err(invalid("evaluation position out of range"));
                }
                current = Some(SourceBlock {
                    position,
                    conditions: Vec::new(),
                    branches: Vec::new(),
                    default: false,
                });
            }
            "WHEN" | "ELSEWHEN" => {
                let block = current.as_mut().ok_or_else(|| invalid("WHEN outside block"))?;
                if block.default
                    || (command.eq_ignore_ascii_case("WHEN") != block.branches.is_empty())
                {
                    return Err(invalid("invalid WHEN/ELSEWHEN order"));
                }
                block.conditions.push(Condition::parse(value)?);
                block.branches.push(String::new());
            }
            "DEFAULT" => {
                let block = current.as_mut().ok_or_else(|| invalid("DEFAULT outside block"))?;
                if block.default || block.branches.is_empty() {
                    return Err(invalid("invalid DEFAULT"));
                }
                block.default = true;
                block.branches.push(String::new());
            }
            "ENDCONDITIONAL" => {
                let block = current.take().ok_or_else(|| invalid("unmatched ENDCONDITIONAL"))?;
                if !block.default {
                    return Err(invalid("DEFAULT is required"));
                }
                blocks.push(block);
            }
            _ => {
                if let Some(block) = &mut current {
                    if line.is_empty() || !line.starts_with('#') {
                        continue;
                    }
                    let (measure, ch, data) = channel(line)
                        .ok_or_else(|| invalid("only channel rows are allowed inside a branch"))?;
                    if ch == "02" {
                        if f64::from(measure) < block.position {
                            return Err(invalid(
                                "cannot change a measure that has already started",
                            ));
                        }
                    } else {
                        if data.len() % 2 != 0 || !data.is_ascii() {
                            return Err(invalid("invalid channel data"));
                        }
                        let count = data.len() / 2;
                        for (i, obj) in data.as_bytes().as_chunks::<2>().0.iter().enumerate() {
                            if obj != b"00"
                                && f64::from(measure) + i as f64 / (count as f64) < block.position
                            {
                                return Err(invalid(
                                    "branch changes an event before its evaluation position",
                                ));
                            }
                        }
                    }
                    let rows =
                        block.branches.last_mut().ok_or_else(|| invalid("channel before WHEN"))?;
                    rows.push_str(raw);
                    rows.push('\n');
                } else if channel(line).is_some() {
                    common_rows.push_str(raw);
                    common_rows.push('\n');
                } else {
                    headers.push_str(raw);
                    headers.push('\n');
                }
            }
        }
    }
    if current.is_some() {
        return Err(invalid("unterminated block"));
    }
    common_segments.push(common_rows);
    let mut common = parse(&format!("{headers}{}", common_segments.concat()))?;
    resolve_stops(&mut common);
    let mut common_chunks = Vec::new();
    for rows in common_segments {
        let mut chunk = parse(&format!("{headers}{rows}"))?;
        resolve_stops(&mut chunk);
        common_chunks.push((chunk, measure_lengths(&rows)));
    }
    let mut compiled = Vec::new();
    for block in blocks {
        let mut branches = Vec::new();
        let mut lengths = Vec::new();
        for rows in block.branches {
            let mut chart = parse(&format!("{headers}{rows}"))?;
            resolve_stops(&mut chart);
            lengths.push(measure_lengths(&rows));
            branches.push(chart);
        }
        compiled.push(ConditionalBlock {
            position: block.position,
            conditions: block.conditions,
            branches,
            lengths,
        });
    }
    let program = ConditionalProgram {
        blocks: compiled,
        source_ln_modes: 0,
        common,
        common_chunks,
        source: source.into(),
        positions: BTreeMap::new(),
        voice_ids: BTreeMap::new(),
        bga_assets: None,
        margin: TimeUs(0),
        transform: None,
        openlr2: None,
        openlr2_unreadable: false,
    };
    finish_program(program, true)
}

fn finish_program(
    mut program: ConditionalProgram,
    detect_key_mode: bool,
) -> Result<IntermediateChart, ImportError> {
    // Video decoders are prepared once before play, including BGA used only by a branch.
    program.common.metadata.has_bga |= program
        .blocks
        .iter()
        .flat_map(|block| &block.branches)
        .any(|branch| branch.metadata.has_bga);
    program.common.metadata.kaleid.declared.conditional = true;
    program.common.metadata.kaleid.source.conditional = true;
    program.common.metadata.kaleid.effective.conditional = true;
    for branch in program.blocks.iter().flat_map(|block| &block.branches) {
        program.common.metadata.kaleid.source =
            program.common.metadata.kaleid.source.union(branch.metadata.kaleid.source);
        program.common.metadata.kaleid.declared =
            program.common.metadata.kaleid.declared.union(branch.metadata.kaleid.declared);
        program
            .common
            .metadata
            .kaleid
            .diagnostics
            .extend(branch.metadata.kaleid.diagnostics.iter().cloned());
    }
    for chart in
        std::iter::once(&program.common).chain(program.blocks.iter().flat_map(|b| &b.branches))
    {
        for o in &chart.objects {
            if let Some(slot) = object_slot(o) {
                let key = (slot, position_key(o));
                let next = program.positions.len() as u32;
                program.positions.entry(key).or_insert(next);
            }
        }
    }
    if detect_key_mode
        && matches!(
            program.common.metadata.key_mode,
            bmz_core::lane::KeyMode::K5
                | bmz_core::lane::KeyMode::K7
                | bmz_core::lane::KeyMode::K10
                | bmz_core::lane::KeyMode::K14
        )
    {
        let union_mode = bmz_core::lane::KeyMode::detect_from_lanes(
            program.positions.keys().map(|((lane, _), _)| *lane),
        );
        if union_mode.lane_count() > program.common.metadata.key_mode.lane_count() {
            program.common.metadata.key_mode = union_mode;
        }
    }
    program.reserve_voices();
    let modes = |chart: &PlayableChart| {
        let starts = chart.long_note_starts();
        chart.long_notes.iter().filter(|pair| !starts.is_dummy(pair)).fold(0u8, |mask, pair| {
            mask | match pair.mode {
                None => 1,
                Some(LongNoteMode::Ln) => 2,
                Some(LongNoteMode::Cn) => 4,
                Some(LongNoteMode::Hcn) => 8,
                Some(LongNoteMode::Hln) => 16,
            }
        })
    };
    program.source_ln_modes = modes(&program.materialize(&[])?);
    for (index, block) in program.blocks.iter().enumerate() {
        for branch in 0..block.branches.len() {
            let mut choices = vec![None; program.blocks.len()];
            choices[index] = Some(branch);
            program.source_ln_modes |= modes(&program.materialize(&choices)?);
        }
    }
    // A head and its typed end can reside in different blocks. An overlaid source
    // view supplies their type without enumerating the Cartesian product of paths.
    let mut union = program.common.clone();
    for branch in program.blocks.iter().flat_map(|block| &block.branches) {
        union.objects.extend_from_slice(&branch.objects);
        if union.measures.len() < branch.measures.len() {
            union.measures = branch.measures.clone();
        }
    }
    if let Ok(result) =
        normalize_chart_with_assets(&program.source, union, &mut Vec::new(), AssetLookup::Declared)
    {
        program.source_ln_modes |= modes(&result);
    }
    program.common.metadata.kaleid.source.hln |= program.source_ln_modes & 16 != 0;
    let mut default = program.intermediate(&[]);
    default.metadata.conditional = Some(Arc::new(program));
    Ok(default)
}

fn resolve_stops(chart: &mut IntermediateChart) {
    for object in &mut chart.objects {
        if let IntermediateObjectKind::Stop { stop_key } = object.kind
            && let Some(stop) = chart.resources.stop_table.iter().find(|s| s.key == stop_key)
        {
            object.kind =
                IntermediateObjectKind::BmsonStop { duration_pulses: stop.value, resolution: 48 };
        }
    }
}

fn measure_lengths(rows: &str) -> BTreeMap<u32, f64> {
    rows.lines()
        .filter_map(|line| {
            let (measure, ch, value) = channel(line.trim())?;
            if ch != "02" {
                return None;
            }
            let value: f64 = value.trim().parse().ok()?;
            (value.is_finite() && value > 0.0).then_some((measure, value))
        })
        .collect()
}

// A branch can change a tap into an LN at the same position. They share a slot,
// while e.g. an invisible note on the same lane has its own identity.
type NoteSlot = (Lane, SlotKind);
type SourcePosition = (u32, u32, u32);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SlotKind {
    Visible,
    Invisible,
    Mine,
    Kaleid(KaleidNoteKind),
    FreeZone,
}

fn object_slot(o: &IntermediateObject) -> Option<NoteSlot> {
    match o.kind {
        IntermediateObjectKind::VisibleNote { lane, .. }
        | IntermediateObjectKind::LongChannelNote { lane, .. } => Some((lane, SlotKind::Visible)),
        IntermediateObjectKind::InvisibleNote { lane, .. } => Some((lane, SlotKind::Invisible)),
        IntermediateObjectKind::MineNote { lane, .. } => Some((lane, SlotKind::Mine)),
        IntermediateObjectKind::KaleidNote { lane, kind, .. } => {
            Some((lane, SlotKind::Kaleid(kind)))
        }
        IntermediateObjectKind::FreeZone { lane, .. } => Some((lane, SlotKind::FreeZone)),
        _ => None,
    }
}

fn note_slot(note: &NoteEvent) -> NoteSlot {
    let kind = match note.kind {
        NoteKind::Tap | NoteKind::LongStart | NoteKind::LongEnd => SlotKind::Visible,
        NoteKind::Invisible => SlotKind::Invisible,
        NoteKind::Mine => SlotKind::Mine,
        NoteKind::Potion => SlotKind::Kaleid(KaleidNoteKind::Potion),
        NoteKind::DummyLongStart | NoteKind::DummyLongEnd => {
            SlotKind::Kaleid(KaleidNoteKind::DummyLong)
        }
        NoteKind::DummyTap => SlotKind::Kaleid(KaleidNoteKind::DummyTap),
        NoteKind::DummyMine => SlotKind::Kaleid(KaleidNoteKind::DummyMine),
        NoteKind::DummyPotion => SlotKind::Kaleid(KaleidNoteKind::DummyPotion),
        NoteKind::FreeZoneEnd => SlotKind::FreeZone,
    };
    (note.lane, kind)
}

fn position_key(o: &IntermediateObject) -> SourcePosition {
    let mut a = o.position_num;
    let mut b = o.position_den;
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let gcd = a.max(1);
    (o.measure, o.position_num / gcd, o.position_den / gcd)
}

impl ConditionalProgram {
    /// Keep the import's resolved (or scan-only declared) paths stable throughout play.
    pub(crate) fn set_bga_assets(&mut self, assets: &[BgaAssetRef]) {
        self.bga_assets = Some(assets.to_vec());
    }

    pub(crate) fn set_identity(&mut self, identity: bmz_core::chart::ChartIdentity) {
        self.common.identity = identity;
    }

    fn reserve_voices(&mut self) {
        let needs_isolated_voices = std::iter::once(&self.common)
            .chain(self.blocks.iter().flat_map(|block| &block.branches))
            .any(|chart| {
                chart.metadata.long_note_mode == LongNoteMode::Hln
                    || chart.typed_lnobj.iter().any(|(_, mode)| *mode == LongNoteMode::Hln)
                    || !chart.long_end_sounds.is_empty()
                    || chart.objects.iter().any(|object| {
                        matches!(
                            object.kind,
                            IntermediateObjectKind::LongChannelNote {
                                mode: Some(LongNoteMode::Hln),
                                ..
                            }
                        )
                    })
            });
        if !needs_isolated_voices {
            return;
        }
        let mut sounds: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        let wavs = &self.common.resources.wavs;
        let mut add = |object: &IntermediateObject, wav_key: u16| {
            let Some(slot) = object_slot(object) else {
                return;
            };
            let Some(id) = self.positions.get(&(slot, position_key(object))) else {
                return;
            };
            let Some(wav) = wavs.iter().find(|w| w.key == wav_key) else {
                return;
            };
            let source = wavs.iter().position(|w| w.key == wav.key).unwrap();
            sounds.entry(*id).or_default().push(source as u32);
        };
        for chart in
            std::iter::once(&self.common).chain(self.blocks.iter().flat_map(|b| &b.branches))
        {
            for object in &chart.objects {
                if let IntermediateObjectKind::VisibleNote { wav_key: Some(key), .. }
                | IntermediateObjectKind::LongChannelNote { wav_key: Some(key), .. } =
                    object.kind
                {
                    add(object, key);
                }
            }
            for layer in chart.layered_note_sounds.iter().chain(&chart.long_end_sounds) {
                add(
                    &IntermediateObject {
                        measure: layer.measure,
                        position_num: layer.position_num,
                        position_den: layer.position_den,
                        kind: IntermediateObjectKind::VisibleNote {
                            lane: layer.lane,
                            wav_key: Some(layer.wav_key),
                        },
                    },
                    layer.wav_key,
                );
            }
        }
        let base = wavs.len() as u32;
        for (note, mut sources) in sounds {
            let layers = sources.len();
            sources.sort_unstable();
            sources.dedup();
            for source in sources {
                for layer in 0..layers {
                    let id = SoundId(base + self.voice_ids.len() as u32);
                    self.voice_ids.insert((note, source, layer), id);
                }
            }
        }
    }

    /// Whether the branches take OpenLR2's clock instead of BMZ's.
    pub fn uses_openlr2_clock(&self) -> bool {
        self.openlr2.is_some()
    }

    /// Whether the text OpenLR2 reads shows this program's blocks and branches, so the LR2 re-read
    /// takes OpenLR2's clock and headers. Known at import, before the re-read.
    pub fn openlr2_readable(&self) -> bool {
        !self.openlr2_unreadable
    }

    pub(crate) fn set_openlr2_unreadable(&mut self) {
        self.openlr2_unreadable = true;
    }

    pub(crate) fn openlr2(&self) -> Option<&OpenLr2Source> {
        self.openlr2.as_deref()
    }

    pub(crate) fn set_openlr2(&mut self, source: OpenLr2Source) {
        self.openlr2 = Some(Arc::new(source));
    }

    /// The first note ID after the positions BMZ's clock gives IDs to.
    pub(crate) fn note_id_base(&self) -> u32 {
        self.positions.len() as u32
    }

    /// Splits the text OpenLR2 reads by owner, line by line, as the program was compiled. `None`
    /// when its blocks or branches are not the program's.
    pub(crate) fn classify_lines(&self, text: &str) -> Option<Vec<LineOwner>> {
        let mut owners = Vec::new();
        let mut counts: Vec<usize> = Vec::new();
        let mut inside = false;
        let mut branch = None;
        for line in text.lines() {
            let owner = match directive(line).0.to_ascii_uppercase().as_str() {
                "CONDITIONAL" => {
                    if inside {
                        return None;
                    }
                    inside = true;
                    branch = None;
                    counts.push(0);
                    LineOwner::Directive
                }
                "WHEN" | "ELSEWHEN" | "DEFAULT" => {
                    let count = counts.last_mut().filter(|_| inside)?;
                    branch = Some(*count as u32);
                    *count += 1;
                    LineOwner::Directive
                }
                "ENDCONDITIONAL" => {
                    if !inside {
                        return None;
                    }
                    inside = false;
                    branch = None;
                    LineOwner::Directive
                }
                _ => match branch.filter(|_| inside) {
                    Some(branch) => LineOwner::Branch { block: counts.len() as u32 - 1, branch },
                    None => LineOwner::Common,
                },
            };
            owners.push(owner);
        }
        (!inside
            && counts.len() == self.blocks.len()
            && counts.iter().zip(&self.blocks).all(|(count, block)| *count == block.branches.len()))
        .then_some(owners)
    }

    /// The text OpenLR2 reads for a choice of branches: the common lines and the chosen branches'
    /// lines in their original order, without the directive lines, and with the BMZ extension
    /// note lines blanked. This is the text of the chart written statically with those branches.
    pub(crate) fn selected_text(&self, choices: &[Option<usize>]) -> Option<String> {
        let source = self.openlr2.as_ref()?;
        let mut text = String::new();
        for (owner, line) in &source.lines {
            let keep = match *owner {
                LineOwner::Common => true,
                LineOwner::Directive => false,
                LineOwner::Branch { block, branch } => {
                    let default = self.blocks.get(block as usize).map_or(0, |b| b.conditions.len());
                    let chosen = choices.get(block as usize).copied().flatten().unwrap_or(default);
                    chosen.min(default) == branch as usize
                }
            };
            if keep {
                text.push_str(line);
                text.push('\n');
            }
        }
        Some(crate::import::bms_rs_adapter::blank_extension_lines(&text))
    }

    pub(crate) fn intermediate(&self, choices: &[Option<usize>]) -> IntermediateChart {
        let mut chart = self.common.clone();
        chart.objects.clear();
        chart.layered_note_sounds.clear();
        chart.long_end_sounds.clear();
        let mut lengths = BTreeMap::new();
        let mut max_measure = chart.measures.len().saturating_sub(1) as u32;
        for (i, (common, common_lengths)) in self.common_chunks.iter().enumerate() {
            chart.objects.extend_from_slice(&common.objects);
            chart.layered_note_sounds.extend_from_slice(&common.layered_note_sounds);
            chart.long_end_sounds.extend_from_slice(&common.long_end_sounds);
            lengths.extend(common_lengths);
            let Some(block) = self.blocks.get(i) else {
                continue;
            };
            let choice = choices.get(i).copied().flatten().unwrap_or(block.conditions.len());
            let branch = &block.branches[choice.min(block.conditions.len())];
            chart.objects.extend_from_slice(&branch.objects);
            chart.layered_note_sounds.extend_from_slice(&branch.layered_note_sounds);
            chart.long_end_sounds.extend_from_slice(&branch.long_end_sounds);
            lengths.extend(&block.lengths[choice.min(block.conditions.len())]);
            max_measure = max_measure
                .max(branch.measures.len().saturating_sub(1) as u32)
                .max(block.position.ceil() as u32 + 1);
            // Keep the input layout invariant even if DEFAULT uses fewer keys.
            for variant in &block.branches {
                if variant.metadata.key_mode.lane_count() > chart.metadata.key_mode.lane_count() {
                    chart.metadata.key_mode = variant.metadata.key_mode;
                }
            }
        }
        let mut stops = std::collections::BTreeSet::new();
        chart.objects.reverse();
        chart.objects.retain(|object| {
            !matches!(
                object.kind,
                IntermediateObjectKind::Stop { .. } | IntermediateObjectKind::BmsonStop { .. }
            ) || stops.insert(position_key(object))
        });
        chart.objects.reverse();
        let mut tick = 0;
        chart.measures = (0..=max_measure)
            .map(|index| {
                let length = lengths.get(&index).copied().unwrap_or(1.0);
                let tick_len = (length * f64::from(TICKS_PER_MEASURE) * IMPORT_TICK_SCALE as f64)
                    .round()
                    .max(1.0) as u64;
                let m = MeasureInfo {
                    index,
                    length,
                    length_ratio_num: (length * 1_000_000.0).round() as u32,
                    length_ratio_den: 1_000_000,
                    start_tick: ChartTick(tick),
                    tick_len,
                };
                tick = tick.saturating_add(tick_len);
                m
            })
            .collect();
        self.retime_slices(&mut chart);
        chart
    }

    fn retime_slices(&self, chart: &mut IntermediateChart) {
        if chart.resources.metric_sound_slices.is_empty() {
            return;
        }
        let Ok(events) = crate::import::normalize::collect_timing_events(chart, &mut Vec::new())
        else {
            return;
        };
        let timing = crate::timing::build_timing_map_with_tick_scale(
            chart.metadata.initial_bpm.max(1.0),
            events,
            IMPORT_TICK_SCALE,
        );
        for plan in &chart.resources.metric_sound_slices {
            let time = |pulse: u64| {
                timing
                    .tick_to_time(ChartTick(
                        (u128::from(pulse)
                            * u128::from(TICKS_PER_MEASURE)
                            * u128::from(IMPORT_TICK_SCALE)
                            / (u128::from(plan.resolution.max(1)) * 4))
                            .min(u128::from(u64::MAX)) as u64,
                    ))
                    .0
            };
            if let Some(wav) = chart.resources.wavs.iter_mut().find(|wav| wav.key == plan.wav_key) {
                wav.slice = Some(SoundSlice {
                    start_us: time(plan.pulse).saturating_sub(time(plan.origin)).max(0) as u64,
                    duration_us: plan
                        .end
                        .map(|end| time(end).saturating_sub(time(plan.pulse)).max(0) as u64),
                });
            }
        }
    }

    pub fn materialize(&self, choices: &[Option<usize>]) -> Result<PlayableChart, ImportError> {
        self.materialize_with(choices, true)
    }

    #[cfg(test)]
    pub(crate) fn materialize_without_openlr2_for_test(
        &self,
        choices: &[Option<usize>],
    ) -> PlayableChart {
        self.materialize_with(choices, false).unwrap()
    }

    /// `openlr2` is whether the chart takes OpenLR2's clock (when the program has it). Only the
    /// sounds do not depend on it, which is all some callers read.
    fn materialize_with(
        &self,
        choices: &[Option<usize>],
        openlr2: bool,
    ) -> Result<PlayableChart, ImportError> {
        let intermediate = self.intermediate(choices);
        let mut chart = normalize_chart_with_assets(
            &self.source,
            intermediate.clone(),
            &mut Vec::new(),
            AssetLookup::Declared,
        )?;
        if let Some(assets) = &self.bga_assets {
            chart.bga_assets.clone_from(assets);
        }
        self.stabilize(&intermediate, &mut chart)?;
        if openlr2 && self.openlr2.is_some() {
            crate::import::openlr2::apply_conditional(&mut chart, self, &intermediate, choices)?;
        }
        chart.metadata.conditional_revision = 1;
        crate::start_margin::apply_fixed_start_margin(&mut chart, self.margin);
        if let Some(transform) = &self.transform {
            transform(&mut chart);
        }
        Ok(chart)
    }

    pub fn stabilize_default(&self, chart: &mut PlayableChart) -> Result<(), ImportError> {
        self.stabilize(&self.intermediate(&[]), chart)
    }

    fn stabilize(
        &self,
        intermediate: &IntermediateChart,
        chart: &mut PlayableChart,
    ) -> Result<(), ImportError> {
        let timing = crate::timing::build_timing_map_with_tick_scale(
            intermediate.metadata.initial_bpm.max(1.0),
            crate::import::normalize::collect_timing_events(intermediate, &mut Vec::new())?,
            IMPORT_TICK_SCALE,
        );
        // Evaluation uses import precision, not the rounded ticks used for rendering.
        chart.metadata.conditional_evaluation_times = self
            .blocks
            .iter()
            .map(|block| {
                let measure = &intermediate.measures[block.position.floor() as usize];
                let local = (measure.tick_len as f64 * block.position.fract()) as u64;
                timing.tick_to_time(ChartTick(measure.start_tick.0.saturating_add(local)))
            })
            .collect();
        let mut ids = BTreeMap::new();
        let mut bgm_keys: BTreeMap<(i64, u32), Vec<BgmKey>> = BTreeMap::new();
        for object in &intermediate.objects {
            if let IntermediateObjectKind::Bgm { wav_key } = object.kind {
                let time = timing.tick_to_time(crate::import::normalize::object_to_tick(
                    object,
                    &intermediate.measures,
                )?);
                if let Some(sound) =
                    intermediate.resources.wavs.iter().position(|w| w.key == wav_key)
                {
                    let (measure, num, den) = position_key(object);
                    let keys = bgm_keys.entry((time.0, sound as u32)).or_default();
                    keys.push((measure, num, den, u64::from(wav_key), keys.len() as u32));
                }
            }
        }
        let mut bgm_used = BTreeMap::new();
        chart.metadata.conditional_bgm_keys = chart
            .bgm_events
            .iter()
            .map(|event| {
                let key = (event.time.0, event.sound.0);
                let used = bgm_used.entry(key).or_insert(0usize);
                let value = bgm_keys[&key][*used];
                *used += 1;
                value
            })
            .collect();
        for object in &intermediate.objects {
            let Some(slot) = object_slot(object) else {
                continue;
            };
            let time = timing.tick_to_time(crate::import::normalize::object_to_tick(
                object,
                &intermediate.measures,
            )?);
            if let Some(id) = self.positions.get(&(slot, position_key(object))) {
                ids.insert((slot, time.0), NoteId(*id));
            }
        }
        let mut remap = BTreeMap::new();
        for notes in &mut chart.lane_notes {
            for note in notes {
                let source_time = if note.kind == NoteKind::FreeZoneEnd {
                    chart
                        .metadata
                        .free_zones
                        .iter()
                        .find(|z| z.note_id == note.id)
                        .map_or(note.time.0, |z| z.start_time.0)
                } else {
                    note.time.0
                };
                if let Some(id) = ids.get(&(note_slot(note), source_time)) {
                    remap.insert(note.id.0, *id);
                    note.id = *id;
                }
            }
        }
        for zone in &mut chart.metadata.free_zones {
            zone.note_id = remap.get(&zone.note_id.0).copied().unwrap_or(zone.note_id);
            for id in &mut zone.inner_notes {
                *id = remap.get(&id.0).copied().unwrap_or(*id);
            }
        }
        // Reserve isolated HLN voice IDs by source position, independent of selected branches.
        let base_sounds = intermediate.resources.wavs.len() as u32;
        let mut sound_remap = BTreeMap::new();
        for notes in &mut chart.lane_notes {
            for note in notes {
                for (layer, sound) in
                    note.sound.iter_mut().chain(&mut note.layered_sounds).enumerate()
                {
                    if sound.0 < base_sounds {
                        continue;
                    }
                    let source = *chart
                        .metadata
                        .isolated_sound_sources
                        .get(&sound.0)
                        .ok_or_else(|| invalid("isolated voice has no original resource"))?;
                    let id = *self
                        .voice_ids
                        .get(&(note.id.0, source, layer))
                        .ok_or_else(|| invalid("isolated voice was not preloaded"))?;
                    sound_remap.insert(sound.0, id);
                    *sound = id;
                }
            }
        }
        for asset in &mut chart.sounds {
            if let Some(id) = sound_remap.get(&asset.id.0) {
                asset.id = *id;
            }
        }
        for pair in &mut chart.long_notes {
            pair.start_note_id = remap[&pair.start_note_id.0];
            pair.end_note_id = remap[&pair.end_note_id.0];
        }
        let starts = chart.long_note_starts();
        for pair in &mut chart.long_notes {
            pair.sound = starts
                .first_index(pair)
                .and_then(|index| chart.lane_notes[pair.lane.index()][index].sound);
        }
        Ok(())
    }

    pub fn evaluation_time(&self, index: usize, chart: &PlayableChart) -> TimeUs {
        chart.metadata.conditional_evaluation_times[index]
    }

    pub fn all_sounds(&self) -> Result<Vec<SoundAssetRef>, ImportError> {
        let mut assets = BTreeMap::new();
        for (i, block) in self.blocks.iter().enumerate() {
            for choice in 0..block.branches.len() {
                let mut choices = vec![None; self.blocks.len()];
                choices[i] = Some(choice);
                for asset in self.materialize_with(&choices, false)?.sounds {
                    assets.insert(asset.id.0, asset);
                }
            }
        }
        // A start and a typed end marker can come from different blocks. Reserve their
        // combined HLN voices without materializing the Cartesian product of all branches.
        for ((_, source, _), id) in &self.voice_ids {
            let mut asset = assets[source].clone();
            asset.id = *id;
            assets.insert(id.0, asset);
        }
        // The current chart starts on DEFAULT; other paths only supply additional voices.
        for asset in self.materialize_with(&[], false)?.sounds {
            assets.insert(asset.id.0, asset);
        }
        Ok(assets.into_values().collect())
    }

    /// Include partial decisions (unresolved blocks use DEFAULT), since a voice can
    /// start before later blocks are evaluated and retain its original boundaries.
    pub fn visit_sound_variants(
        &self,
        combination_limit: usize,
        mut visit: impl FnMut(&[SoundAssetRef]) -> Result<(), ImportError>,
    ) -> Result<(), ImportError> {
        let combinations = self.blocks.iter().try_fold(1usize, |count, block| {
            count.checked_mul(block.branches.len()).filter(|&n| n <= combination_limit)
        });
        let combinations = combinations.ok_or_else(|| {
            invalid(&format!("SPEED audio exceeds {combination_limit} CONDITIONAL combinations"))
        })?;
        let mut choices = vec![None; self.blocks.len()];
        for mut index in 0..combinations {
            for (choice, block) in choices.iter_mut().zip(&self.blocks) {
                let branch = index % block.branches.len();
                *choice = (branch < block.conditions.len()).then_some(branch);
                index /= block.branches.len();
            }
            visit(&self.materialize_with(&choices, false)?.sounds)?;
        }
        Ok(())
    }
}
