//! OpenLR2's BMS clock, long notes and note count, selected only by LR2.
//! The object pipeline itself is in `openlr2_objects`; this module applies its
//! times to the BMZ chart and reads the LR2 header values.
use std::{borrow::Cow, collections::BTreeMap, path::Path};

use bmz_core::{
    lane::KeyMode,
    time::{ChartTick, TimeUs},
};

use std::sync::Arc;

use super::{
    BmsRandomSource, BmsTextEncoding, Lr2ReadVersion, bms_rs_adapter,
    error::ImportError,
    intermediate::IntermediateChart,
    openlr2_objects::{self, Loaded, NoteIds, SequentialIds, SourcePos},
};
use crate::conditional::{BgmKey, DroppedProgramLines, LineOwner, OpenLr2Source};
use crate::model::{
    BmsScoringHeaders, ChartSourceFormat, JudgeRankKind, JudgeRankSpec, PlayableChart, SoundEvent,
};

pub use super::openlr2_placement::Lr2Placement;

/// What [`apply_from_bytes_placed`] did about the S-RANDOM placement it was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlacementOutcome {
    /// The chart has OpenLR2's NORMAL placement: none was asked for, or the chart cannot take
    /// one (a BMZ clock, a dynamic `#CONDITIONAL`, `.pms` / `#FP/DSC`, a key mode other than
    /// 5 / 7 / 10 / 14, or BMZ's extension notes).
    NotPlaced,
    /// The sides marked in `Lr2Placement::s_random` were placed as OpenLR2 places them.
    Placed,
    /// OpenLR2's loop would never end for this chart and seed. The chart has the NORMAL
    /// placement and the caller chooses another arrangement.
    WouldNotTerminate,
}

/// Re-evaluate the same source branches, without changing the import identity,
/// sounds or random layout. All playback events share the resulting clock.
///
/// A dynamic `#CONDITIONAL` is read by the same steps: the program gets what it needs to read the
/// text of the branches it chooses (see [`apply_conditional`]), and the chart it holds is the
/// DEFAULT branch read that way. A program whose structure the text does not show (a UTF-8 BOM
/// that hides a directive line) keeps BMZ's clock. A program the import dropped as invalid is read
/// as the import reads it: only the common part and the DEFAULT branches.
pub fn apply_from_bytes(
    chart: &mut PlayableChart,
    path: &Path,
    bytes: &[u8],
    random_source: &BmsRandomSource,
    encoding: Option<BmsTextEncoding>,
) -> Result<(), ImportError> {
    apply_from_bytes_placed(chart, path, bytes, random_source, encoding, None).map(|_| ())
}

/// [`apply_from_bytes`] that also places the notes of the S-RANDOM sides of `placement` as
/// OpenLR2 does. The sides that are not S-RANDOM keep the lanes they are written on.
pub fn apply_from_bytes_placed(
    chart: &mut PlayableChart,
    path: &Path,
    bytes: &[u8],
    random_source: &BmsRandomSource,
    encoding: Option<BmsTextEncoding>,
    placement: Option<&mut Lr2Placement>,
) -> Result<PlacementOutcome, ImportError> {
    Lr2ReadVersion::Current.read_placed(chart, path, bytes, random_source, encoding, placement)
}

impl Lr2ReadVersion {
    /// The cases which never went through the LR2 reader before the corresponding revision.
    pub fn keeps_original_chart(self, chart: &PlayableChart) -> bool {
        (self != Self::Current && chart.metadata.source_format == ChartSourceFormat::Pms)
            || (self == Self::BeforeConditionalClock && chart.metadata.conditional.is_some())
    }

    /// Use the recording's scan for a placement request as well as for the reread.
    pub fn play_key_mode(
        self,
        chart: &PlayableChart,
        path: &Path,
        bytes: &[u8],
        random_source: &BmsRandomSource,
        encoding: Option<BmsTextEncoding>,
    ) -> Result<KeyMode, ImportError> {
        if self.keeps_original_chart(chart) {
            return Ok(chart.source_key_mode().raw());
        }
        if !matches!(chart.metadata.source_format, ChartSourceFormat::Bms | ChartSourceFormat::Pms)
        {
            return Ok(lr2_scan_key_mode(bytes));
        }
        Ok(lr2_text_and_key_mode(
            chart,
            path,
            bytes,
            random_source,
            encoding,
            self == Self::Current,
        )?
        .1)
    }

    /// Reproduce both the chart clock and the lane mapping used during recording.
    pub fn read_placed(
        self,
        chart: &mut PlayableChart,
        path: &Path,
        bytes: &[u8],
        random_source: &BmsRandomSource,
        encoding: Option<BmsTextEncoding>,
        placement: Option<&mut Lr2Placement>,
    ) -> Result<PlacementOutcome, ImportError> {
        if self.keeps_original_chart(chart) {
            return Ok(PlacementOutcome::NotPlaced);
        }
        let reader = match chart.metadata.source_format {
            ChartSourceFormat::Bms => bms_rs_adapter::import_bms_bytes_to_intermediate,
            ChartSourceFormat::Pms => bms_rs_adapter::import_pms_bytes_to_intermediate,
            _ => return Ok(PlacementOutcome::NotPlaced),
        };
        let intermediate = reader(
            path,
            (bytes, encoding),
            random_source,
            &mut Vec::new(),
            &mut Vec::new(),
            &mut None,
            &mut Vec::new(),
        )?;
        if intermediate.identity.file_sha256 != chart.identity.file_sha256 {
            return Err(ImportError::InvalidChart {
                message: "chart source changed while preparing LR2 timing".into(),
            });
        }
        if chart.metadata.conditional.as_ref().is_some_and(|program| program.uses_openlr2_clock()) {
            // Already read.
            return Ok(PlacementOutcome::NotPlaced);
        }
        let (resolved, scanned_key_mode) = lr2_text_and_key_mode(
            chart,
            path,
            bytes,
            random_source,
            encoding,
            self == Self::Current,
        )?;
        // In earlier recordings DSC had LR2 timing but kept the ordinary BMS lanes.
        let pms = chart.metadata.source_format == ChartSourceFormat::Pms;
        let nine_keys = self == Self::Current && scanned_key_mode == KeyMode::K9;
        let rebuild_lanes = nine_keys
            || !resolved.lines().any(|l| {
                l.trim_start().get(..7).is_some_and(|h| h.eq_ignore_ascii_case("#FP/DSC"))
            });
        if chart.metadata.conditional.is_some() {
            // A dynamic program uses BMZ placement. A recording that requires the LR2
            // placement is rejected by the caller.
            apply_dynamic(chart, &resolved, scanned_key_mode, pms, rebuild_lanes)?;
            return Ok(PlacementOutcome::NotPlaced);
        }
        let text = bms_rs_adapter::blank_extension_lines(&resolved);
        let placement = placement.filter(|_| {
            rebuild_lanes
                && super::openlr2_placement::supports_s_random(scanned_key_mode)
                && !super::openlr2_objects::has_bmz_extension_notes(chart, nine_keys)
        });
        let (_, _, outcome) = apply(
            chart,
            &intermediate,
            &text,
            pms,
            rebuild_lanes.then_some(scanned_key_mode),
            placement,
            &mut SequentialIds::default(),
        )?;
        Ok(outcome)
    }
}

/// The key mode OpenLR2 plays `bytes` in: the one [`apply_from_bytes_placed`] places the notes on
/// and leaves in the chart. A caller that prepares an [`Lr2Placement`] must use this, as OpenLR2's
/// RANDOM tables draw from the sequence by key mode. `chart` is the chart before the re-read.
pub fn lr2_play_key_mode(
    chart: &PlayableChart,
    path: &Path,
    bytes: &[u8],
    random_source: &BmsRandomSource,
    encoding: Option<BmsTextEncoding>,
) -> Result<KeyMode, ImportError> {
    Lr2ReadVersion::Current.play_key_mode(chart, path, bytes, random_source, encoding)
}

/// The text OpenLR2's steps read for `chart`, and the key mode of the play.
fn lr2_text_and_key_mode(
    chart: &PlayableChart,
    path: &Path,
    bytes: &[u8],
    random_source: &BmsRandomSource,
    encoding: Option<BmsTextEncoding>,
    detect_dsc: bool,
) -> Result<(String, KeyMode), ImportError> {
    // LR2 reads the file byte by byte with fgets: in UTF-16 every line starts
    // with a NUL or BOM byte instead of '#', so nothing is loaded.
    let mut resolved = if wide_text_bom(bytes) {
        String::new()
    } else {
        bms_rs_adapter::openlr2_resolved_source(path, bytes, encoding, random_source)?
    };
    // A chart with a directive line anywhere in the file (not only in the selected branches) gets
    // its key mode scan narrowed like the text; the scan reads the unselected `#IF 1` branches too.
    // The file is decoded once, as the import decodes it, for the hidden first line and the scan.
    let decoded = (chart.metadata.conditional.is_none() && !wide_text_bom(bytes))
        .then(|| decoded_source(path, bytes, encoding));
    let scan_source = decoded
        .as_deref()
        .filter(|text| text.split('\n').any(DroppedProgramLines::is_directive))
        .map(|_| resolved.clone());
    if let Some(decoded) = &decoded
        && let Some(flags) = dropped_conditional_lines(bytes, decoded, &resolved)
    {
        resolved = kept_text(&resolved, &flags);
    }
    // The key mode OpenLR2's loop sees is the one its scan of the file gives, narrowed when the
    // import dropped the `#CONDITIONAL` program, so the notes are placed on the lanes in play.
    let scanned_key_mode = match (&scan_source, &decoded) {
        _ if chart.metadata.source_format == ChartSourceFormat::Pms => KeyMode::K9,
        (Some(source), Some(text)) => {
            scan_key_mode(&dropped_scan_bytes(bytes, source, text), detect_dsc)
        }
        _ => scan_key_mode(bytes, detect_dsc),
    };
    Ok((resolved, scanned_key_mode))
}

/// The text of a chart whose `#CONDITIONAL` program the import dropped: the lines the import keeps
/// (the common part and the outermost DEFAULT branches), joined by `\n`. `None` when the text has
/// no directive line, so a static chart is read byte for byte. `decoded` is the text of the file as
/// the import decodes it.
pub(super) fn dropped_conditional_text(
    bytes: &[u8],
    decoded: &str,
    resolved: &str,
) -> Option<String> {
    dropped_conditional_lines(bytes, decoded, resolved).map(|kept| kept_text(resolved, &kept))
}

/// Whether each line of `resolved` stays in the text of a chart whose program the import dropped.
/// `None` when the text has no directive line, so a static chart is read byte for byte.
fn dropped_conditional_lines(bytes: &[u8], decoded: &str, resolved: &str) -> Option<Vec<bool>> {
    // A UTF-8 BOM hides the first line of `resolved`; its directive still moves the state. The line
    // is read in the text `decoded` as the import reads it, so a directive indented by a CP932
    // full-width space is recognised.
    let hidden =
        bytes.starts_with(&[0xEF, 0xBB, 0xBF]).then(|| decoded.split('\n').next().unwrap_or(""));
    let directive = |line: &str| DroppedProgramLines::is_directive(line);
    if !hidden.is_some_and(directive) && !resolved.lines().any(directive) {
        return None;
    }
    let mut lines = DroppedProgramLines::default();
    if let Some(hidden) = hidden {
        lines.keeps(hidden);
    }
    Some(resolved.lines().map(|line| lines.keeps(line)).collect())
}

/// The lines of `resolved` flagged in `kept`, each ended by `\n`.
fn kept_text(resolved: &str, kept: &[bool]) -> String {
    let mut out = String::new();
    for (line, _) in resolved.lines().zip(kept).filter(|(_, keep)| **keep) {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The file as text, decoded as the import decodes the chart (the UTF-8 BOM is not part of the
/// text), so a directive line indented by a full-width space (CP932 `0x81 0x40`) is the line the
/// import reads, not `\u{fffd}@#WHEN`. The multi-byte encodings the import detects keep `\n` bytes
/// out of their characters, so the `\n`-separated lines pair up with those of `bytes`; if they ever
/// do not, the text is read as lossy UTF-8.
fn decoded_source<'a>(
    path: &Path,
    bytes: &'a [u8],
    encoding: Option<BmsTextEncoding>,
) -> Cow<'a, str> {
    let count = bytes.split(|&b| b == b'\n').count();
    if let Ok(text) = super::decode::decode_bms_source(path, (bytes, encoding), &mut Vec::new())
        && text.split('\n').count() == count
    {
        return text;
    }
    String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes))
}

/// The bytes the key mode scan reads when the file has `#CONDITIONAL` directives and the import
/// dropped the program. `resolved` is the `#RANDOM`-resolved text, which has one line for each
/// line of `bytes`, empty where the resolver dropped it.
///
/// The original lines are walked with the scan's own rules (only `#IF 1` branches are read, and
/// the scan's pieces of `LR2_FGETS_LIMIT` bytes), and the `#IF` / `#ENDIF` lines the scan acts on
/// stay as they are, so their pairing is the file's. Of the other lines:
/// - a line `#RANDOM` selected stays or goes as it does in the text the import and the notes use
///   (the state moves on every selected line, also on those the scan skips), so the common lines
///   always agree with the notes;
/// - a line the scan reads but `#RANDOM` did not select (an unselected `#IF 1*` branch, the part
///   after an `#ELSE`, a lower case or indented `#if`) is judged by a copy of the state taken
///   where the run of such lines begins, so these lines never move the state of the selected
///   ones. The copy is dropped at every boundary of the run, so two runs never share it whatever
///   lies between them: at a selected line, at a line where the resolver moves its `#IF` state
///   (`#RANDOM`, `#IF n`, `#ENDIF`; it emits them as empty lines, so the text cannot say them from
///   blank ones) and where the scan's own `#IF` / `#ENDIF` starts or ends its region. The control
///   lines the resolver skips without moving that state (`#SWITCH`, `#CASE`, `#SKIP`, `#DEF`,
///   `#ENDSW`, `#SETRANDOM`, `#ELSE`, `#ENDRANDOM`, ...) are not boundaries.
///
/// `decoded` is the text of `bytes` (see [`decoded_source`]), one `\n`-separated line for each line
/// of `bytes`; the state is fed with its lines, the scan's `#IF` / `#ENDIF` handling stays on the
/// bytes. A UTF-8 BOM hides the first piece
/// of the first line from the scan, but a directive on it still moves the state.
fn dropped_scan_bytes(bytes: &[u8], resolved: &str, decoded: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut real = DroppedProgramLines::default();
    let mut unselected: Option<DroppedProgramLines> = None;
    let mut skip = false;
    let bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
    let mut resolved_lines = resolved.lines();
    let mut texts = decoded.split('\n');
    for (index, line) in bytes.split(|&b| b == b'\n').enumerate() {
        let selected = resolved_lines.next().filter(|l| !l.trim().is_empty());
        let text = texts.next().unwrap_or("");
        if index == 0 && bom {
            real.keeps(text);
        }
        // The resolver empties its control lines, so the text cannot tell them from blank lines:
        // a line that moves its `#IF` state ends the run of unselected lines. The lines it skips
        // without moving the state (`#SWITCH`, `#CASE`, `#SKIP`, `#DEF`, `#ENDSW`, `#ELSE`, ...)
        // do not, so a `#WHEN` branch wrapped in them keeps its state.
        if bms_rs_adapter::lr2_resolver_moves_branch_state(text) {
            unselected = None;
        }
        let selected_keep = selected.map(|text| {
            unselected = None;
            real.keeps(text)
        });
        let mut unselected_keep = None;
        for (piece_index, piece) in line.chunks(LR2_FGETS_LIMIT).enumerate() {
            if index == 0 && bom && piece_index == 0 {
                // The BOM hides this piece from the scan.
                continue;
            }
            let keep = if piece.starts_with(b"#IF") && !piece.starts_with(b"#IF 1") {
                skip = true;
                unselected = None;
                true
            } else if piece.starts_with(b"#ENDIF") {
                skip = false;
                unselected = None;
                true
            } else if skip {
                // Not read by the scan.
                false
            } else if let Some(keep) = selected_keep {
                keep
            } else {
                *unselected_keep.get_or_insert_with(|| {
                    unselected.get_or_insert_with(|| real.clone()).keeps(text)
                })
            };
            if keep {
                out.extend_from_slice(piece);
                out.push(b'\n');
            }
        }
    }
    out
}

/// The first read of a dynamic `#CONDITIONAL` chart: gives its program the lines of the text and
/// the table of its notes' IDs, then reads the DEFAULT branch as every other branch is read.
fn apply_dynamic(
    chart: &mut PlayableChart,
    resolved: &str,
    scanned_key_mode: KeyMode,
    pms: bool,
    rebuild_lanes: bool,
) -> Result<(), ImportError> {
    let Some(program) = chart.metadata.conditional.clone() else { return Ok(()) };
    // A UTF-16 file has no lines for LR2: every branch is empty.
    let owners =
        if resolved.is_empty() { Some(Vec::new()) } else { program.classify_lines(resolved) };
    let Some(owners) = owners else {
        chart.metadata.kaleid.diagnostics.push(
            "LR2: the branches of the #CONDITIONAL cannot be found in the text OpenLR2 reads; \
             they keep BMZ's clock"
                .into(),
        );
        return Ok(());
    };
    let lines: Vec<(LineOwner, Box<str>)> =
        owners.into_iter().zip(resolved.lines().map(Box::from)).collect();
    let default = program.intermediate(&[]);
    let base = program.note_id_base();
    // Give each key the same ID in every branch. Older DSC recordings keep the imported IDs.
    let note_ids: BTreeMap<_, _> = if rebuild_lanes {
        let mut union = String::new();
        for (owner, line) in &lines {
            if *owner != LineOwner::Directive {
                union.push_str(line);
                union.push('\n');
            }
        }
        let union = bms_rs_adapter::blank_extension_lines(&union);
        let keys: std::collections::BTreeSet<_> = openlr2_objects::load(&union, &default, pms)
            .note_keys(scanned_key_mode == KeyMode::K9)
            .into_iter()
            .collect();
        keys.into_iter().zip(base..).collect()
    } else {
        BTreeMap::new()
    };
    let first_extra_id = base.saturating_add(note_ids.len() as u32);
    let source = OpenLr2Source {
        lines,
        pms,
        key_mode: rebuild_lanes.then_some(scanned_key_mode),
        note_ids,
        first_extra_id,
    };
    if let Some(program) = &mut chart.metadata.conditional {
        Arc::make_mut(program).set_openlr2(source);
    }
    let program = chart.metadata.conditional.clone().expect("the program is still there");
    apply_conditional(chart, &program, &default, &[])
}

/// Reads the branches `choices` select as the chart written statically with them: the text of
/// those branches goes through OpenLR2's steps and the chart (which BMZ loaded from `source`, the
/// same branches) takes OpenLR2's times, lanes and note count. Notes keep the IDs their positions
/// have in the program, and the evaluation times and BGM keys follow the new clock.
pub(crate) fn apply_conditional(
    chart: &mut PlayableChart,
    program: &crate::conditional::ConditionalProgram,
    source: &IntermediateChart,
    choices: &[Option<usize>],
) -> Result<(), ImportError> {
    let (Some(text), Some(lr2)) = (program.selected_text(choices), program.openlr2()) else {
        return Ok(());
    };
    let mut ids = openlr2_objects::KeyedIds::new(&lr2.note_ids, lr2.first_extra_id);
    let (loaded, bgm_keys, _) = apply(chart, source, &text, lr2.pms, lr2.key_mode, None, &mut ids)?;
    // A block is evaluated where the text puts its position. A block at position 0 is evaluated
    // at 0, whether or not the origin shift moves the measures after it.
    let shift = if loaded.origin_shift { 1.0 } else { 0.0 };
    let times: Vec<TimeUs> = program
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| {
            if block.position == 0.0 {
                return TimeUs(0);
            }
            loaded.time_ms_at_position(block.position + shift).map_or_else(
                || {
                    chart
                        .metadata
                        .conditional_evaluation_times
                        .get(index)
                        .copied()
                        .unwrap_or_default()
                },
                |ms| TimeUs((ms * 1000.0).floor() as i64),
            )
        })
        .collect();
    chart.metadata.conditional_evaluation_times = times;
    chart.metadata.conditional_bgm_keys = bgm_keys;
    Ok(())
}

// OpenLR2 reads lines as bytes, so UTF-16/32 headers are not commands.
pub(super) fn wide_text_bom(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xFE])
        || bytes.starts_with(&[0xFE, 0xFF])
        || bytes.starts_with(&[0x00, 0x00, 0xFE, 0xFF])
}

/// Whether the LR2 header values (`#RANK` and the like) of a chart are read the OpenLR2 way: a BMS
/// chart that does not keep BMZ's clock. A dynamic `#CONDITIONAL` chart is one only after the
/// re-read of [`apply_from_bytes`]; the library uses [`reads_lr2_headers_in_play`] instead.
pub fn uses_lr2_headers(chart: &PlayableChart) -> bool {
    matches!(chart.metadata.source_format, ChartSourceFormat::Bms | ChartSourceFormat::Pms)
        && !keeps_bmz_clock(chart)
}

/// Whether a play under LR2 reads the header values (`#RANK` and the like) the OpenLR2 way: true
/// before the re-read too. The song list stores the LR2 rank by this.
pub fn reads_lr2_headers_in_play(chart: &PlayableChart) -> bool {
    matches!(chart.metadata.source_format, ChartSourceFormat::Bms | ChartSourceFormat::Pms)
        && chart
            .metadata
            .conditional
            .as_ref()
            .is_none_or(|program| program.uses_openlr2_clock() || program.openlr2_readable())
}

/// Whether the chart keeps BMZ's clock instead of OpenLR2's after the LR2 re-read. A dynamic
/// #CONDITIONAL takes OpenLR2's clock in its branches too, unless its program could not read the
/// branches in the text (see [`apply_from_bytes`]). Call it after the re-read.
pub fn keeps_bmz_clock(chart: &PlayableChart) -> bool {
    chart.metadata.conditional.as_ref().is_some_and(|program| !program.uses_openlr2_clock())
}

/// The key mode LR2 stores in song.db when it scans the file (`ParseBMSMETA`),
/// which the play loader then uses. LR2 starts at 5 keys and raises the mode by
/// the channel numbers of any data line, whatever its objects: channels 18 / 19
/// make 7 keys and P2 channels make a double mode. Lines inside an `#IF` other
/// than `#IF 1` are skipped. A recognized `#FP/DSC` is sticky. PMS is 9 keys by file format.
pub(super) fn lr2_scan_key_mode(bytes: &[u8]) -> KeyMode {
    scan_key_mode(bytes, true)
}

fn scan_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|&b| b == b'\n').flat_map(|l| l.chunks(LR2_FGETS_LIMIT))
}

pub(super) fn has_dsc_marker(bytes: &[u8]) -> bool {
    scan_lines(bytes).any(|line| line.starts_with(b"#FP/DSC"))
}

fn scan_key_mode(bytes: &[u8], detect_dsc: bool) -> KeyMode {
    let mut mode = 5;
    let mut skip = false;
    // fgets pieces; a piece of a long line that does not start with '#' is ignored.
    for line in scan_lines(bytes) {
        if line.starts_with(b"#IF") && !line.starts_with(b"#IF 1") {
            skip = true;
            continue;
        }
        if line.starts_with(b"#ENDIF") {
            skip = false;
            continue;
        }
        if detect_dsc && !skip && line.starts_with(b"#FP/DSC") {
            return KeyMode::K9;
        }
        if line.first() != Some(&b'#')
            || skip
            || !line.get(1..6).is_some_and(|d| d.iter().all(u8::is_ascii_digit))
        {
            continue;
        }
        let mut data = i32::from(line[4] - b'0') * 10 + i32::from(line[5] - b'0');
        if (51..=69).contains(&data) {
            data -= 40;
        }
        if (31..=49).contains(&data) {
            data -= 20;
        }
        if matches!(data, 18 | 19 | 38 | 39 | 58 | 59) {
            mode = match mode {
                5 => 7,
                10 => 14,
                other => other,
            };
        } else if matches!(data, 28 | 29 | 48 | 49 | 68 | 69) {
            mode = 14;
        } else if (21..=29).contains(&data)
            || (41..=49).contains(&data)
            || (61..=69).contains(&data)
        {
            mode = match mode {
                5 => 10,
                7 => 14,
                other => other,
            };
        }
    }
    match mode {
        7 => KeyMode::K7,
        10 => KeyMode::K10,
        14 => KeyMode::K14,
        _ => KeyMode::K5,
    }
}

/// `fgets(buffer, 102400, ...)` reads at most 102,399 bytes per call.
const LR2_FGETS_LIMIT: usize = 102_399;

/// Reads `text` as OpenLR2 does into `chart`, which BMZ loaded from `source`. Returns what OpenLR2
/// loaded and the key of each BGM event.
fn apply(
    chart: &mut PlayableChart,
    source: &IntermediateChart,
    text: &str,
    pms: bool,
    rebuild_mode: Option<KeyMode>,
    placement: Option<&mut Lr2Placement>,
    ids: &mut dyn NoteIds,
) -> Result<(Loaded, Vec<BgmKey>, PlacementOutcome), ImportError> {
    let mut loaded = super::openlr2_objects::load(text, source, pms);
    let key_mode = rebuild_mode.unwrap_or(KeyMode::K5);
    let reserve_key_nine = !pms && key_mode == KeyMode::K9 && !loaded.dsc;
    if reserve_key_nine {
        // The song scan reads #IF 1 even when the chosen branch omits #FP/DSC.
        // LR2 then reads the beat channels and moves the 1P scratch to key nine.
        for object in &mut loaded.objects {
            if matches!(object.op, 10 | 30) {
                object.op += 9;
            }
        }
    }
    // The placement is decided before the chart changes, so a loop that would not end
    // leaves the NORMAL layout behind.
    let requested = placement.is_some();
    let (placed, outcome) = match super::openlr2_placement::place(
        &loaded.objects,
        key_mode,
        placement,
        reserve_key_nine,
    ) {
        Ok(placed) => {
            (placed, if requested { PlacementOutcome::Placed } else { PlacementOutcome::NotPlaced })
        }
        Err(super::openlr2_placement::WouldNotTerminate) => (
            super::openlr2_placement::place(&loaded.objects, key_mode, None, false)
                .expect("NORMAL placement always ends"),
            PlacementOutcome::WouldNotTerminate,
        ),
    };
    if rebuild_mode.is_some() {
        chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
    }
    let bgm_keys = finish(chart, source, text, &loaded, rebuild_mode.map(|_| &placed), ids)?;
    Ok((loaded, bgm_keys, outcome))
}

fn finish(
    chart: &mut PlayableChart,
    source: &IntermediateChart,
    text: &str,
    loaded: &super::openlr2_objects::Loaded,
    placed: Option<&super::openlr2_placement::Placed>,
    ids: &mut dyn NoteIds,
) -> Result<Vec<BgmKey>, ImportError> {
    let origin_shift = loaded.origin_shift;
    // BMZ events are timed by tick. Measure entries define their tick; other
    // ticks take the first object in LR2's final order.
    let floor_us = |ms: f64| TimeUs((ms * 1000.0).floor() as i64);
    // The time of each position `(tick, sub_tick)`: several positions of a short measure share a
    // tick, and each has its own time. Every user of the table has the position it asks for:
    // an event that keeps only a tick gets its `sub_tick` back from the source (`event_subs`).
    let mut times_sub = BTreeMap::new();
    for o in &loaded.objects {
        if let (super::openlr2_objects::Origin::Measure(_), Some(tick)) = (o.origin, o.tick) {
            times_sub.insert((tick, o.sub_tick), floor_us(o.realtime));
        }
    }
    for o in &loaded.objects {
        if let Some(tick) = o.tick {
            times_sub.entry((tick, o.sub_tick)).or_insert_with(|| floor_us(o.realtime));
        }
    }
    // A BMZ extension (POTION, FREE ZONE, dummy notes) or an event can sit where LR2 has no
    // object. It takes LR2's clock there too, not BMZ's time, also for a `#FP/DSC` chart
    // whose lanes are not rebuilt. Only beyond the measures LR2 reads is the BMZ time kept.
    let at_ext = |tick: ChartTick, sub_tick: u32, old: TimeUs| {
        if let Some(time) = times_sub.get(&(tick.0, sub_tick)) {
            return *time;
        }
        loaded.time_ms_at(source, tick.0, sub_tick).map_or(old, floor_us)
    };
    let shift_ticks = if origin_shift {
        source.measures.first().map_or(0, |m| m.tick_len / crate::timing::IMPORT_TICK_SCALE)
    } else {
        0
    };
    for notes in &mut chart.lane_notes {
        for note in notes {
            note.time = at_ext(note.tick, note.sub_tick, note.time);
            note.tick.0 = note.tick.0.saturating_add(shift_ticks);
        }
    }
    for pair in &mut chart.long_notes {
        pair.start_time = at_ext(pair.start_tick, pair.start_sub_tick, pair.start_time);
        pair.end_time = at_ext(pair.end_tick, pair.end_sub_tick, pair.end_time);
        pair.start_tick.0 = pair.start_tick.0.saturating_add(shift_ticks);
        pair.end_tick.0 = pair.end_tick.0.saturating_add(shift_ticks);
    }
    // FREE ZONEs keep their range; the rebuild finds their inner notes again.
    for zone in &mut chart.metadata.free_zones {
        zone.start_time = at_ext(zone.start_tick, zone.start_sub_tick, zone.start_time);
        zone.end_time = at_ext(zone.end_tick, zone.end_sub_tick, zone.end_time);
        zone.start_tick.0 = zone.start_tick.0.saturating_add(shift_ticks);
        zone.end_tick.0 = zone.end_tick.0.saturating_add(shift_ticks);
    }
    // BPM reflections take LR2's clock at their tick; the rebuild keeps them.
    for e in chart.timing_events.iter_mut().filter(|e| e.kind.is_bpm_reflection()) {
        e.time = at_ext(e.tick, e.sub_tick, e.time);
    }
    let bgm_keys = rebuild_events(chart, source, &loaded.objects, shift_ticks);
    // An event keeps only the tick of its position. The source objects of its kind, in order,
    // give the place inside the tick, so the event is timed where it is written, as the plain
    // loader times it.
    macro_rules! retime {
        ($($field:ident: $kind:pat),*) => { $({
            let mut subs = event_subs(source, |k| matches!(k, $kind));
            for e in &mut chart.$field {
                let sub = subs.get_mut(&e.tick.0).filter(|v| !v.is_empty()).map_or(0, |v| v.remove(0));
                e.time = at_ext(e.tick, sub, e.time);
                e.tick.0 = e.tick.0.saturating_add(shift_ticks);
            }
        })* };
    }
    use super::intermediate::IntermediateObjectKind as K;
    retime!(
        judge_rank_events: K::SetJudgeRank { .. },
        bgm_volume_events: K::SetBgmVolume { .. },
        key_volume_events: K::SetKeyVolume { .. },
        text_events: K::SetText { .. },
        bga_opacity_events: K::SetBgaOpacity { .. },
        bga_argb_events: K::SetBgaArgb { .. },
        bga_keybound_events: K::BgaKeybound { .. }
    );
    for event in &mut chart.scroll_events {
        event.time = at_ext(event.tick, event.sub_tick, event.time);
        event.tick.0 = event.tick.0.saturating_add(shift_ticks);
    }
    for event in &mut chart.speed_events {
        event.time = at_ext(event.tick, event.sub_tick, event.time);
        event.tick.0 = event.tick.0.saturating_add(shift_ticks);
    }
    if chart.source_key_mode().raw() == KeyMode::K9 && placed.is_some() {
        // The PMS layout chosen at import may have ended before the last mixed-format key.
        let first_missing = chart.bar_lines.len();
        for object in &loaded.objects {
            if let (openlr2_objects::Origin::Measure(measure), Some(tick)) =
                (object.origin, object.tick)
                && measure as usize >= first_missing
            {
                chart.bar_lines.push(crate::model::BarLine {
                    measure,
                    tick: ChartTick(tick),
                    sub_tick: object.sub_tick,
                    time: floor_us(object.realtime),
                });
            }
        }
        chart.bar_lines[first_missing..].sort_by_key(|line| line.measure);
    }
    for line in &mut chart.bar_lines {
        line.time = at_ext(line.tick, line.sub_tick, line.time);
        line.tick.0 = line.tick.0.saturating_add(shift_ticks);
    }
    if origin_shift {
        for bar in &mut chart.bar_lines {
            bar.measure = bar.measure.saturating_add(1);
        }
        chart.bar_lines.insert(
            0,
            crate::model::BarLine { measure: 0, tick: ChartTick(0), sub_tick: 0, time: TimeUs(0) },
        );
        chart.metadata.start_note_margin = times_sub.get(&(0, 0)).copied().unwrap_or(TimeUs(0));
    }
    if let Some(placed) = placed {
        chart.metadata.lr2_pms_scratch = chart.source_key_mode().raw() == KeyMode::K9
            && chart.metadata.source_format == ChartSourceFormat::Bms
            && !loaded.dsc;
        super::openlr2_objects::rebuild(chart, source, loaded, shift_ticks, placed, ids);
    }
    chart.end_time =
        chart.lane_notes.iter().flatten().map(|n| n.time).max().unwrap_or(chart.end_time);
    // The other judges share this chart but keep the headers the ordinary
    // reader resolved for this branch, including an absent rank or TOTAL.
    if chart.metadata.lr2_branch_headers.take().is_some() {
        chart.metadata.pre_lr2_headers =
            Some(bms_rs_adapter::scoring_headers_on_lr2_branch(text, &chart.metadata.bms_headers));
    } else {
        chart.metadata.pre_lr2_headers.get_or_insert(BmsScoringHeaders {
            rank: chart.metadata.judge_rank_spec,
            legacy_rank: chart.metadata.legacy_judge_rank_spec,
            total: chart.metadata.total,
        });
    }
    // LR2 recognizes #RANK here, not beatoraja's #DEFEXRANK.
    // Like #TOTAL: the first six characters are "#RANK ", the value is read by
    // atol and a later line overrides.
    let rank = text.lines().filter_map(rank_header).next_back();
    chart.metadata.lr2_rank = rank;
    // LR2 stores #TOTAL as an int read by atol: "160.5" is 160. A missing
    // value is left for the gauge to replace with LR2's integer default.
    chart.metadata.lr2_total = text.lines().filter_map(total_header).next_back();
    chart.metadata.total = chart.metadata.lr2_total.map(f64::from);
    chart.metadata.judge_rank = rank;
    chart.metadata.judge_rank_spec =
        rank.map(|value| JudgeRankSpec { value, kind: JudgeRankKind::BmsRank });
    // The LR2 loader already used this interpretation before replay revision 7.
    chart.metadata.legacy_judge_rank_spec = chart.metadata.judge_rank_spec;
    chart.judge_rank_events.clear();
    Ok(bgm_keys)
}

/// The places inside their ticks of the source objects `kind` selects, by tick, in time order.
fn event_subs(
    source: &IntermediateChart,
    kind: impl Fn(&super::intermediate::IntermediateObjectKind) -> bool,
) -> std::collections::HashMap<u64, Vec<u32>> {
    let scale = crate::timing::IMPORT_TICK_SCALE;
    let mut subs: std::collections::HashMap<u64, Vec<u32>> = std::collections::HashMap::new();
    for object in source.objects.iter().filter(|o| kind(&o.kind)) {
        if let Ok(tick) = super::normalize::object_to_tick(object, &source.measures) {
            subs.entry(tick.0 / scale).or_default().push((tick.0 % scale) as u32);
        }
    }
    for list in subs.values_mut() {
        list.sort_unstable();
    }
    subs
}

/// Rebuilds the BGM, BGA, BPM and STOP events from LR2's objects, as the
/// notes are: the objects LR2 loads, at their own times. Several positions of
/// a very short measure share one BMZ tick, so the tick cannot give their
/// times; and BMZ's loader can read objects LR2 does not (or the reverse).
/// A STOP has LR2's length. Kept from BMZ: a BPM reflection (LR2 plays
/// such a chart on BMZ's clock) and the implicit #BMP00 POOR image, which LR2
/// shows from the start without an object. `shift_ticks` is the origin
/// measure BMZ inserts for LR2's origin shift.
fn rebuild_events(
    chart: &mut PlayableChart,
    source: &IntermediateChart,
    objects: &[super::openlr2_objects::LrObject],
    shift_ticks: u64,
) -> Vec<BgmKey> {
    use crate::model::{BgaAssetId, BgaEvent, BgaEventKind, TimingEvent, TimingEventKind};
    use bmz_core::ids::SoundId;
    use std::collections::HashMap;
    let floor_us = |ms: f64| TimeUs((ms * 1000.0).floor() as i64);
    let sound_of: HashMap<u16, SoundId> = source
        .resources
        .wavs
        .iter()
        .enumerate()
        .map(|(index, wav)| (wav.key, SoundId(index as u32)))
        .collect();
    let mut bmp_keys: Vec<u16> = source.resources.bmps.iter().map(|bmp| bmp.key).collect();
    bmp_keys.sort_unstable();
    let asset_of =
        |key: u16| bmp_keys.binary_search(&key).ok().map(|index| BgaAssetId(index as u32));
    let initial_poor = chart
        .bga_events
        .iter()
        .find(|e| e.kind == BgaEventKind::Poor && e.tick.0 == 0 && e.asset == asset_of(0))
        .cloned();
    let reflections = chart
        .timing_events
        .iter()
        .filter(|e| e.kind.is_bpm_reflection())
        .map(|e| TimingEvent { tick: ChartTick(e.tick.0.saturating_add(shift_ticks)), ..*e });
    // A BGM event's key: where it is written, its sound and its place among the equal ones.
    let mut bgm: Vec<(SoundEvent, BgmKey)> = Vec::new();
    let mut bgm_ordinals: HashMap<(SourcePos, u16), u32> = HashMap::new();
    let mut bga = Vec::new();
    let mut timing = Vec::new();
    // LR2's real-time order; stable sorts below keep it for equal times.
    // Timing events take the real-time loop's order instead: LR2 builds its
    // BPM timeline there, before the real-time sort can swap two objects at
    // one time (a #xxx03 and a #xxx08 BPM at one position).
    for o in objects {
        let Some(tick) = o.tick.map(|tick| ChartTick(tick.saturating_add(shift_ticks))) else {
            continue;
        };
        let time = floor_us(o.realtime);
        let bga_kind = match o.op {
            4 => Some(BgaEventKind::Base),
            6 => Some(BgaEventKind::Poor),
            7 => Some(BgaEventKind::Layer),
            _ => None,
        };
        match o.op {
            1 => {
                if let Some((key, &sound)) =
                    o.wav_key.and_then(|key| Some((key, sound_of.get(&key)?)))
                {
                    let pos = o.source.unwrap_or(SourcePos { measure: 0, num: 0, den: 1 });
                    let ordinal = bgm_ordinals.entry((pos, key)).or_insert(0);
                    let bgm_key = (pos.measure, pos.num, pos.den, u64::from(key), *ordinal);
                    *ordinal += 1;
                    bgm.push((SoundEvent { tick, sub_tick: o.sub_tick, time, sound }, bgm_key));
                }
            }
            3 | 8 if o.bpm > 0.0 => timing.push((
                o.clock_order,
                TimingEvent {
                    tick,
                    sub_tick: o.sub_tick,
                    time,
                    kind: TimingEventKind::BpmChange { bpm: o.bpm },
                },
            )),
            9 => timing.push((
                o.clock_order,
                TimingEvent {
                    tick,
                    sub_tick: o.sub_tick,
                    time,
                    kind: TimingEventKind::Stop {
                        duration_us: (o.stop_ms * 1000.0).floor() as i64,
                    },
                },
            )),
            _ => {}
        }
        if let Some(kind) = bga_kind {
            let asset = o.wav_key.and_then(asset_of);
            bga.push(BgaEvent { tick, time, asset, kind });
        }
    }
    if let Some(poor) = initial_poor
        && !bga.iter().any(|e| e.kind == BgaEventKind::Poor && e.time.0 <= 0)
    {
        bga.insert(0, BgaEvent { tick: ChartTick(0), time: TimeUs(0), ..poor });
    }
    timing.extend(reflections.map(|e| (usize::MAX, e)));
    timing.sort_by_key(|&(order, e)| (e.time, order));
    let timing = timing.into_iter().map(|(_, e)| e).collect();
    bgm.sort_by_key(|(event, _)| event.time);
    bga.sort_by_key(|e| e.time);
    let (events, keys) = bgm.into_iter().unzip();
    chart.bgm_events = events;
    chart.bga_events = bga;
    chart.timing_events = timing;
    keys
}

pub(super) fn rank_header(line: &str) -> Option<i32> {
    let line = line.trim_start();
    line.get(..6)?.eq_ignore_ascii_case("#RANK ").then(|| atol(&line[6..]))
}

pub(super) fn total_header(line: &str) -> Option<i32> {
    let line = line.trim_start();
    line.get(..7)?.eq_ignore_ascii_case("#TOTAL ").then(|| atol(&line[7..]))
}

/// C `atol` limited to `int`: leading white space, an optional sign, then
/// decimal digits up to the first other character. No digits give 0.
pub(super) fn atol(text: &str) -> i32 {
    let text = text.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let mut value: i64 = 0;
    for byte in digits.bytes().take_while(u8::is_ascii_digit) {
        value = (value * 10 + i64::from(byte - b'0')).min(i64::from(i32::MAX) + 1);
    }
    let value = if negative { -value } else { value };
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

pub(super) fn slot_key(token: &[u8], base62: bool) -> Option<u16> {
    let digit = |b: u8| -> Option<u16> {
        let n = match b {
            b'0'..=b'9' => b - b'0',
            b'A'..=b'Z' => b - b'A' + 10,
            b'a'..=b'z' if base62 => b - b'a' + 36,
            b'a'..=b'z' => b - b'a' + 10,
            _ => return None,
        };
        Some(u16::from(n))
    };
    let radix = if base62 { 62 } else { 36 };
    Some(digit(*token.first()?)? * radix + digit(*token.get(1)?)?)
}

/// C `atof` for the plain decimal forms: optional sign, digits, an optional
/// fraction and exponent, up to the first other character. No number gives 0.
pub(super) fn atof(text: &str) -> f64 {
    let text = text.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let bytes = text.as_bytes();
    let mut end = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end = 1;
    }
    let digits_start = end;
    while bytes.get(end).is_some_and(u8::is_ascii_digit) {
        end += 1;
    }
    if bytes.get(end) == Some(&b'.') {
        end += 1;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
    }
    if end == digits_start || (end == digits_start + 1 && bytes[digits_start] == b'.') {
        return 0.0;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut exp = end + 1;
        if matches!(bytes.get(exp), Some(b'+' | b'-')) {
            exp += 1;
        }
        if bytes.get(exp).is_some_and(u8::is_ascii_digit) {
            while bytes.get(exp).is_some_and(u8::is_ascii_digit) {
                exp += 1;
            }
            end = exp;
        }
    }
    text[..end].parse().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::{AssetLookup, import_chart_bytes_with_assets};
    use crate::model::NoteKind;
    use bmz_core::lane::Lane;

    mod pms;

    fn load(text: &str) -> PlayableChart {
        let path = Path::new("legacy.bms");
        let source = BmsRandomSource::Lr2Seed(1);
        let mut imported = import_chart_bytes_with_assets(
            path,
            text.as_bytes(),
            source.clone(),
            AssetLookup::Declared,
        )
        .unwrap();
        apply_from_bytes(&mut imported.chart, path, text.as_bytes(), &source, None).unwrap();
        imported.chart
    }

    #[test]
    fn key_mode_follows_the_lr2_scan_of_channel_numbers() {
        use bmz_core::lane::KeyMode;
        for (text, mode) in [
            // An all-zero line still counts, as in LR2's song.db.
            ("#BPM 120\n#00111:01\n#00118:00\n", KeyMode::K7),
            // Lines inside an #IF other than #IF 1 are skipped.
            ("#BPM 120\n#00111:01\n#IF 2\n#00118:01\n#ENDIF\n", KeyMode::K5),
            ("#BPM 120\n#00111:01\n#00121:01\n", KeyMode::K10),
            ("#BPM 120\n#00111:01\n#00121:01\n#00159:00\n", KeyMode::K14),
            ("#BPM 120\n#00111:01\n#00128:00\n", KeyMode::K14),
        ] {
            assert_eq!(load(text).source_key_mode().raw(), mode, "{text}");
        }
    }

    #[test]
    fn shifted_synthetic_ln_end_uses_the_same_position_as_its_head() {
        // The tap at zero adds an origin measure. Undefined STOPs move
        // the next tap before -1 ms, giving it a synthetic end at -1 ms.
        let text =
            format!("#BPM 60\n#00012:01\n#00009:{}\n#00111:01\n#00751:0101\n", "01".repeat(500));
        let chart = load(&text);
        let notes = chart.notes_for_lane(Lane::Key1);
        assert_eq!(chart.long_notes.len(), 2);
        let synthetic = &chart.long_notes[0];
        assert_eq!(synthetic.end_time.0, -1_000);
        assert_eq!(synthetic.start_tick.0, 2 * u64::from(crate::timing::TICKS_PER_MEASURE));
        assert_eq!(synthetic.end_tick, synthetic.start_tick);
        assert_eq!(notes[1].tick, synthetic.end_tick);
        assert_eq!(notes[1].sub_tick, notes[0].sub_tick);
        let explicit = &chart.long_notes[1];
        assert_eq!(
            explicit.end_tick.0 - explicit.start_tick.0,
            u64::from(crate::timing::TICKS_PER_MEASURE) / 2
        );
    }

    #[test]
    fn an_object_before_minus_one_ms_is_a_long_note_even_a_mine() {
        // An undefined STOP slot stops for -1/192 measure. 400 of them at
        // 60 BPM move measure 1 (4000 ms) to -4333.33 ms (checked with the
        // OpenLR2 oracle, which keeps realTiming_ln == -1 for the mine).
        let text = format!("#BPM 60\n#00009:{}\n#001D1:05\n#00611:01\n", "01".repeat(400));
        let chart = load(&text);
        let notes = &chart.lane_notes[Lane::Key1.index()];
        let kinds: Vec<_> = notes.iter().map(|n| n.kind).collect();
        assert_eq!(kinds, [NoteKind::LongStart, NoteKind::LongEnd, NoteKind::Tap]);
        assert_eq!(notes[0].time.0, -4_333_334);
        assert_eq!(notes[1].time.0, -1_000);
        assert_eq!(notes[2].time.0, 15_666_666);
        assert_eq!(chart.long_notes.len(), 1);
    }

    /// O1-1: two notes less than 1 ms apart are stored in the order OpenLR2's `qsort` of the
    /// truncated milliseconds leaves them, which is the reverse of their times here.
    #[test]
    fn o1_1_notes_within_one_millisecond_are_stored_in_the_reverse_of_their_times() {
        let chart = load("#BPM 120\n#WAV01 key.wav\n#00102:0.001\n#00111:00000101\n");
        let notes = &chart.lane_notes[Lane::Key1.index()];
        assert_eq!(notes.len(), 2);
        assert!(
            notes[0].time > notes[1].time,
            "{:?}",
            notes.iter().map(|n| n.time).collect::<Vec<_>>()
        );
        assert_eq!((notes[0].time.0, notes[1].time.0), (2_001_500, 2_001_000));
    }

    /// O4-1a: an LN at 2500 to 3000 ms replaces the mine at its start. OpenLR2 takes one off the
    /// total for the replaced object, a mine or not: 1, with no mine left on the lane.
    #[test]
    fn o4_1a_an_ln_that_replaces_a_mine_takes_one_off_the_total() {
        let chart = load("#BPM 120\n#WAV01 k.wav\n#00151:00010100\n#001D1:00020000\n#00212:01\n");
        assert_eq!(chart.total_notes, 1);
        let kinds: Vec<_> =
            chart.lane_notes[Lane::Key1.index()].iter().map(|note| note.kind).collect();
        assert_eq!(kinds, vec![NoteKind::LongStart, NoteKind::LongEnd]);
    }

    /// The real-time sort (`CMP_NotesByRealTiming`) returns a `double` difference as an `int`.
    /// On x64 a difference over `INT_MAX` (the measure lines of a chart whose length reaches
    /// 25 days, here one measure of 1.1 million 4/4 measures) becomes `INT_MIN`, not
    /// `INT_MAX`, which changes where the sort leaves the objects at one time and so the order
    /// in which S-RANDOM draws their lanes. Found with `[ATM] No.337 / 337_sarafuck.bms`; the
    /// lanes are those of the OpenLR2 oracle (seed 1, 1P S-RANDOM).
    #[test]
    fn s_random_follows_the_sort_of_a_chart_longer_than_int_max_milliseconds() {
        let text = "#BPM 120\n#WAV01 k.wav\n#00102:1100000\n#00016:0001\n#00116:0000010000\n\
                    #00013:0001\n#00053:01000100\n#00218:01\n#00211:01\n#00215:01\n\
                    #00101:01\n#00111:01\n";
        let path = Path::new("legacy.bms");
        let source = BmsRandomSource::Lr2Seed(1);
        let mut imported = import_chart_bytes_with_assets(
            path,
            text.as_bytes(),
            source.clone(),
            AssetLookup::Declared,
        )
        .unwrap();
        let mut placement = Lr2Placement {
            rng: crate::lr2_random::Lr2Mt19937::new(1),
            s_random: [true, false],
            scratch: [false; 2],
            dp_flip: false,
            pms_table: None,
        };
        let outcome = apply_from_bytes_placed(
            &mut imported.chart,
            path,
            text.as_bytes(),
            &source,
            None,
            Some(&mut placement),
        )
        .unwrap();
        assert_eq!(outcome, PlacementOutcome::Placed);
        let lanes: Vec<(usize, Vec<i64>)> = imported
            .chart
            .lane_notes
            .iter()
            .enumerate()
            .filter(|(_, notes)| !notes.is_empty())
            .map(|(lane, notes)| (lane, notes.iter().map(|n| n.time.0 / 1000).collect()))
            .collect();
        let at = |lane: Lane| lane.index();
        assert_eq!(
            lanes,
            [
                (at(Lane::Scratch), vec![1_000, 880_001_999]),
                (at(Lane::Key1), vec![1_000]),
                (at(Lane::Key2), vec![2_200_002_000]),
                (at(Lane::Key3), vec![2_200_002_000]),
                (at(Lane::Key6), vec![0, 1_000, 2_000]),
                (at(Lane::Key7), vec![2_200_002_000]),
            ]
        );
    }

    #[test]
    fn song_runtime_follows_the_lr2_endtime_loop() {
        // Checked with the OpenLR2 oracle. A single note's realTiming_ln is -1,
        // so the first note raises endtime to 1999 ms, not to its time + 2 s.
        for (text, runtime) in [
            ("#BPM 60\n#00111:01\n", 1_999.0),
            ("#BPM 60\n#00111:0101\n#00201:01\n", 8_000.0),
            ("#BPM 60\n#00111:0101\n#00201:0001\n", 10_000.0),
        ] {
            assert_eq!(load(text).metadata.legacy_song_runtime_ms, Some(runtime), "{text}");
        }
    }

    #[test]
    fn sequential_double_rounding_survives_integer_millisecond_conversion() {
        let chart = load(
            "#BPM 180\n#00001:00010101010101000000000000000000\n#00011:00000000000001000000000000000000\n",
        );
        // LR2's six increments of 83.333...ms produce 499.99999999999994ms.
        assert_eq!(chart.lane_notes[Lane::Key1.index()][0].time.0 / 1000, 499);
    }

    #[test]
    fn unhandled_channel_objects_still_split_the_lr2_clock() {
        let chart = load(
            "#BPM 180\n#00099:00010101010101000000000000000000\n#00011:00000000000001000000000000000000\n",
        );
        assert_eq!(chart.lane_notes[Lane::Key1.index()][0].time.0 / 1000, 499);
    }

    #[test]
    fn invisible_note_at_origin_adds_a_whole_measure() {
        let chart = load("#BPM 120\n#00036:01\n#00111:01\n");
        assert_eq!(chart.lane_notes[Lane::Scratch.index()][0].time.0, 2_000_000);
        assert_eq!(chart.lane_notes[Lane::Key1.index()][0].time.0, 4_000_000);
        assert_eq!(
            chart.lane_notes[Lane::Key1.index()][0].tick.0,
            u64::from(crate::timing::TICKS_PER_MEASURE) * 2
        );
        assert_eq!(chart.bar_lines[0].time, TimeUs(0));
    }

    #[test]
    fn events_in_one_tick_of_a_short_measure_keep_their_own_lr2_times() {
        // Measure 1 is 1/10000 long: its start, its middle and measure 2 share
        // one BMZ tick. The STOP at measure 1 lasts one 120 BPM measure.
        let chart = load(
            "#BPM 120
#WAV01 key.wav
#BMP01 image.png
#STOP01 192
#00102:0.0001
             #00109:01
#00101:0101
#00104:0101
#00111:0101
#00211:01
",
        );
        let ms = |time: TimeUs| time.0 / 1000;
        let notes: Vec<_> =
            chart.lane_notes[Lane::Key1.index()].iter().map(|n| ms(n.time)).collect();
        assert_eq!(notes, [2_000, 4_000, 4_000]);
        let bgm: Vec<_> = chart.bgm_events.iter().map(|e| ms(e.time)).collect();
        assert_eq!(bgm, [2_000, 4_000]);
        let bga: Vec<_> = chart.bga_events.iter().map(|e| ms(e.time)).collect();
        assert_eq!(bga, [2_000, 4_000]);
        let stops: Vec<_> = chart
            .timing_events
            .iter()
            .filter_map(|e| match e.kind {
                crate::model::TimingEventKind::Stop { duration_us } => {
                    Some((ms(e.time), duration_us))
                }
                _ => None,
            })
            .collect();
        assert_eq!(stops, [(2_000, 2_000_000)]);
        // The clock built from these events puts the STOP where LR2 does.
        let map = crate::timing::TimingMap::from_chart_timing_events(120.0, &chart.timing_events);
        let tick = chart.bgm_events[0].tick;
        assert_eq!(ms(map.tick_to_time(tick)), 2_000);
    }

    /// A1: a dynamic #CONDITIONAL keeps its program and its DEFAULT branch has OpenLR2's clock and
    /// note count, as the chart written statically with DEFAULT has.
    #[test]
    fn a_dynamic_conditional_takes_the_openlr2_clock_and_keeps_its_branches() {
        let text = "#BPM 120
#WAV01 key.wav
#00111:01
#CONDITIONAL 2
#WHEN RATE>=40
                    #00312:01
#DEFAULT
#00313:01
#ENDCONDITIONAL
";
        let legacy = load(text);
        let program = legacy.metadata.conditional.as_ref().expect("the program is kept");
        assert!(program.uses_openlr2_clock());
        assert!(!keeps_bmz_clock(&legacy));
        assert!(legacy.metadata.legacy_note_ms.is_some());
        // The shared note and the DEFAULT branch.
        assert_eq!(legacy.total_notes, 2);
        let fixed = load("#BPM 120\n#WAV01 key.wav\n#00111:01\n#00313:01\n");
        let notes = |chart: &PlayableChart| {
            chart.lane_notes.iter().flatten().map(|n| (n.lane, n.time)).collect::<Vec<_>>()
        };
        assert_eq!(notes(&legacy), notes(&fixed));
        // The other branch is read the same way.
        let other = program.materialize(&[Some(0)]).unwrap();
        let fixed = load("#BPM 120\n#WAV01 key.wav\n#00111:01\n#00312:01\n");
        assert_eq!(notes(&other), notes(&fixed));
        assert_eq!(other.total_notes, 2);
    }

    #[test]
    fn bpm_changes_at_one_position_keep_the_lr2_clock_order() {
        // Measure 1's middle has a #xxx03 BPM of 240 (F0) and a #xxx08 BPM of
        // 180. LR2's clock applies 240 then 180, so 180 BPM follows. The
        // real-time sort swaps the two objects; the timeline must not.
        let chart = load(
            "#BPM 120
#BPM01 180
#WAV01 key.wav
#00103:00F0
#00108:0001
#00211:01
",
        );
        let bpms: Vec<_> = chart
            .timing_events
            .iter()
            .filter_map(|e| match e.kind {
                crate::model::TimingEventKind::BpmChange { bpm } => Some((e.time.0 / 1000, bpm)),
                _ => None,
            })
            .collect();
        assert_eq!(bpms, [(3_000, 240.0), (3_000, 180.0)]);
        let note = &chart.lane_notes[Lane::Key1.index()][0];
        assert_eq!(note.time.0 / 1000, 3_666);
        let map = crate::timing::TimingMap::from_chart_timing_events(120.0, &chart.timing_events);
        assert_eq!(map.bpm_at_time(note.time), 180.0);
    }

    #[test]
    fn potion_and_dummy_notes_of_a_plain_bms_survive_the_rebuild() {
        let chart = load(
            "#BPM 120
#WAV01 key.wav
#001F1:0A
#001H2:01
#00211:01
",
        );
        assert_eq!(
            lane(&chart, Lane::Key1),
            [(crate::model::NoteKind::Potion, 2_000), (Tap, 4_000)]
        );
        assert_eq!(lane(&chart, Lane::Key2), [(crate::model::NoteKind::DummyTap, 2_000)]);
        assert_eq!(chart.total_notes, 1);
    }

    #[test]
    fn dummy_long_notes_of_a_plain_bms_keep_their_pairs() {
        // A STOP of half a measure moves the LN by 1000 ms in both clocks.
        let chart = load(
            "#BPM 120
#WAV01 key.wav
#STOP01 96
#00009:01
#001J1:01
#002J1:01
#00312:01
",
        );
        use crate::model::NoteKind::{DummyLongEnd, DummyLongStart};
        assert_eq!(lane(&chart, Lane::Key1), [(DummyLongStart, 3_000), (DummyLongEnd, 5_000)]);
        assert_eq!(lane(&chart, Lane::Key2), [(Tap, 7_000)]);
        let notes = &chart.lane_notes[Lane::Key1.index()];
        let [pair] = &chart.long_notes[..] else {
            panic!("{:?}", chart.long_notes);
        };
        assert_eq!(pair.lane, Lane::Key1);
        assert_eq!((pair.start_note_id, pair.end_note_id), (notes[0].id, notes[1].id));
        assert_eq!((pair.start_time, pair.end_time), (notes[0].time, notes[1].time));
        assert_eq!(chart.total_notes, 1);
    }

    /// Every pair names two notes of its lane at its times, and note IDs are unique.
    fn assert_pairs_consistent(chart: &PlayableChart) {
        let notes: Vec<_> = chart.lane_notes.iter().flatten().collect();
        let mut ids: Vec<_> = notes.iter().map(|n| n.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), notes.len(), "duplicate note IDs");
        for pair in &chart.long_notes {
            let find = |id| notes.iter().find(|n| n.id == id).copied();
            let (start, end) = (find(pair.start_note_id).unwrap(), find(pair.end_note_id).unwrap());
            assert_eq!((start.lane, end.lane), (pair.lane, pair.lane), "{pair:?}");
            assert_eq!((start.time, end.time), (pair.start_time, pair.end_time), "{pair:?}");
            assert_eq!(start.kind.is_dummy(), end.kind.is_dummy(), "{pair:?}");
        }
    }

    /// The plain BMZ import of `text`, without the LR2 rebuild.
    fn plain(text: &str) -> PlayableChart {
        import_chart_bytes_with_assets(
            Path::new("legacy.bms"),
            text.as_bytes(),
            BmsRandomSource::Lr2Seed(1),
            AssetLookup::Declared,
        )
        .unwrap()
        .chart
    }

    /// The dummy notes of a chart and the pairs between them: (kind, ms).
    fn dummy_view(chart: &PlayableChart) -> (Vec<(crate::model::NoteKind, i64)>, usize) {
        let dummies: Vec<_> =
            chart.lane_notes.iter().flatten().filter(|n| n.kind.is_dummy()).collect();
        let pairs = chart
            .long_notes
            .iter()
            .filter(|p| dummies.iter().any(|n| n.id == p.start_note_id))
            .count();
        (dummies.iter().map(|n| (n.kind, n.time.0 / 1000)).collect(), pairs)
    }

    #[test]
    fn dummy_long_note_over_a_real_note_is_dropped_as_the_import_drops_it() {
        // The import gives the lane to real notes: a dummy LN inside a real LN,
        // or one whose end is at a real note, is dropped with its pair. The
        // rebuild keeps only what the import kept, and the real notes stay.
        for (body, real) in [
            // A real LN at 2–6 s and a dummy LN at 3–4 s inside it.
            (
                "#00151:01
#00351:01
#001J1:0001
#002J1:01
",
                &[(LongStart, 2_000), (LongEnd, 6_000)][..],
            ),
            // Taps at 2, 4 and 6 s and a dummy LN at 3–4 s ending on the 4 s tap.
            (
                "#00111:01
#00211:01
#00311:01
#001J1:0001
#002J1:01
",
                &[(Tap, 2_000), (Tap, 4_000), (Tap, 6_000)][..],
            ),
        ] {
            let text = format!(
                "#BPM 120
#WAV01 key.wav
{body}"
            );
            assert_eq!(dummy_view(&plain(&text)), (Vec::new(), 0), "{body}");
            let chart = load(&text);
            assert_pairs_consistent(&chart);
            assert_eq!(dummy_view(&chart), (Vec::new(), 0), "{body}");
            assert_eq!(lane(&chart, Lane::Key1), real, "{body}");
            let real_lns = real.iter().filter(|(kind, _)| *kind == LongStart).count();
            assert_eq!(chart.long_notes.len(), real_lns, "{body}");
        }
        // Alone on the lane, the same dummy LN is kept with its pair.
        let chart = load(
            "#BPM 120
#WAV01 key.wav
#001J1:0001
#002J1:01
",
        );
        use crate::model::NoteKind::{DummyLongEnd, DummyLongStart};
        assert_eq!(dummy_view(&chart), (vec![(DummyLongStart, 3_000), (DummyLongEnd, 4_000)], 1));
    }

    #[test]
    fn dummy_long_note_without_an_end_keeps_what_the_import_made() {
        let text = "#BPM 120\n#WAV01 key.wav\n#001J1:01\n#00211:01\n";
        let chart = load(text);
        assert_pairs_consistent(&chart);
        assert_eq!(dummy_view(&chart), dummy_view(&plain(text)));
        assert_eq!(chart.total_notes, 1);
    }

    #[test]
    fn dummy_long_notes_under_random_and_on_every_lane_keep_consistent_pairs() {
        let chart = load(
            "#BPM 120
#WAV01 key.wav
#RANDOM 2
#IF 1
#001J1:01
#002J1:01
#ENDIF
#IF 2
#001J2:01
#002J2:01
#ENDIF
#ENDRANDOM
#001J6:01
#002J6:01
#001K1:01
#002K1:01
#00311:01
",
        );
        assert_pairs_consistent(&chart);
        assert!(chart.long_notes.len() >= 3, "{:?}", chart.long_notes);
        assert_eq!(chart.total_notes, 1);
    }

    #[test]
    fn rank_ignores_defexrank_and_keeps_the_original_rank() {
        let chart = load("#BPM 120\n#RANK 3\n#DEFEXRANK 120\n#00111:01\n");
        assert_eq!(chart.metadata.judge_rank, Some(3));
        assert_eq!(chart.metadata.judge_rank_spec.unwrap().kind, JudgeRankKind::BmsRank);
        assert_eq!(chart.metadata.judge_rank_spec.unwrap().value, 3);
    }

    #[test]
    fn total_is_read_like_lr2_atol() {
        assert_eq!(load("#BPM 120\n#TOTAL 160.9\n#00111:01\n").metadata.total, Some(160.0));
        assert_eq!(load("#BPM 120\n#total 300\n#00111:01\n").metadata.total, Some(300.0));
        assert_eq!(load("#BPM 120\n#TOTAL abc\n#00111:01\n").metadata.total, Some(0.0));
        assert_eq!(load("#BPM 120\n#00111:01\n").metadata.total, None);
        assert_eq!(super::atol("  -12x"), -12);
        assert_eq!(super::atol("+7"), 7);
        assert_eq!(super::atol("99999999999"), i32::MAX);
    }

    /// `#TOTAL` writings compared with OpenLR2 (`fuzz.py --parity B1`): a line is read when its
    /// first seven characters are `#TOTAL `, and the last read one wins.
    #[test]
    fn total_lines_are_selected_like_openlr2() {
        let total = |extra: &str| load(&format!("#BPM 120\n{extra}\n#00111:01\n")).metadata.total;
        assert_eq!(total("#TOTAL  200"), Some(200.0));
        assert_eq!(total(" #TOTAL 200"), Some(200.0));
        assert_eq!(total("#TOTAL\t200"), None);
        assert_eq!(total("#TOTAL\u{3000}200"), None);
        assert_eq!(total("#TOTAL +200"), Some(200.0));
        assert_eq!(total("#TOTAL 1e3"), Some(1.0));
        assert_eq!(total("#TOTAL 200abc"), Some(200.0));
        assert_eq!(total("#TOTAL 100\n#TOTAL 300"), Some(300.0));
        assert_eq!(total("#TOTAL 300\n#TOTAL abc"), Some(0.0));
        // The seed of `load_bytes` takes one of the two branches; only that line is read.
        let branches =
            "#RANDOM 2\n#IF 1\n#TOTAL 100\n#ENDIF\n#IF 2\n#TOTAL 300\n#ENDIF\n#ENDRANDOM";
        assert!(matches!(total(branches), Some(value) if value == 100.0 || value == 300.0));
    }

    /// S4: `#RANK` is read like `#TOTAL`: the first six characters, atol, the last line wins.
    #[test]
    fn rank_is_read_like_lr2_atol() {
        let rank =
            |extra: &str| load(&format!("#BPM 120\n{extra}\n#00111:01\n")).metadata.judge_rank;
        assert_eq!(rank("#RANK 0.5"), Some(0));
        assert_eq!(rank("#RANK\t3"), None);
        assert_eq!(rank("#RANK 3\n#RANK x"), Some(0));
        assert_eq!(rank("#rank 1"), Some(1));
        assert_eq!(rank("#RANK 3abc"), Some(3));
        assert_eq!(rank("#RANK  3"), Some(3));
        assert_eq!(rank("#RANK 2\n#RANK 1"), Some(1));
    }

    fn load_bytes(bytes: &[u8]) -> PlayableChart {
        let path = Path::new("legacy.bms");
        let source = BmsRandomSource::Lr2Seed(1);
        let mut imported =
            import_chart_bytes_with_assets(path, bytes, source.clone(), AssetLookup::Declared)
                .unwrap();
        apply_from_bytes(&mut imported.chart, path, bytes, &source, None).unwrap();
        imported.chart
    }

    fn with_utf8_bom(text: &str) -> Vec<u8> {
        [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat()
    }

    /// S7-1: OpenLR2 drops the first line of a file with a UTF-8 BOM.
    #[test]
    fn s7_1_utf8_bom_hides_the_first_line() {
        let text = "#00111:01\n#BPM 120\n#00211:01\n";
        assert_eq!(load_bytes(&with_utf8_bom(text)).total_notes, 1);
        assert_eq!(load_bytes(text.as_bytes()).total_notes, 2);
    }

    #[test]
    fn scan_and_lr2_play_agree_on_rank_after_bom() {
        for (text, expected) in [
            ("#RANK 3\n#BPM 120\n#00111:01\n", None),
            ("#RANK 3\n#RANK 1\n#BPM 120\n#00111:01\n", Some(1)),
        ] {
            let bytes = with_utf8_bom(text);
            let scan = import_chart_bytes_with_assets(
                Path::new("legacy.bms"),
                &bytes,
                BmsRandomSource::Lr2Seed(1),
                AssetLookup::Declared,
            )
            .unwrap();
            assert_eq!(scan.chart.metadata.lr2_rank, expected);
            let played = load_bytes(&bytes);
            assert_eq!(played.metadata.judge_rank, expected);
            assert_eq!(played.metadata.legacy_judge_rank_spec, played.metadata.judge_rank_spec);
        }
    }

    #[test]
    fn scan_keeps_the_lr2_rank_when_the_played_branch_has_different_headers() {
        let path = Path::new("legacy.bms");
        let bytes = with_utf8_bom(
            "#RANDOM 2\n#IF 1\n#RANK 0\n#TOTAL 42.5\n#00111:01\n#ENDIF\n\
             #IF 2\n#RANK 3\n#DEFEXRANK 50\n#TOTAL 86.5\n#00112:01\n#ENDIF\n\
             #ENDRANDOM\n#BPM 120\n#00219:01\n",
        );
        let source = BmsRandomSource::Choices { random: vec![1], switches: vec![] };
        let mut chart =
            import_chart_bytes_with_assets(path, &bytes, source.clone(), AssetLookup::Declared)
                .unwrap()
                .chart;
        // The ordinary play takes branch 1. The scan loses #RANDOM, leaving
        // both #IF bodies visible to the recorded-choice resolver.
        let scan = (chart.metadata.lr2_rank, chart.metadata.lr2_total);
        assert_eq!(scan, (Some(3), Some(86)));
        let comparison = chart.metadata.lr2_comparison_headers();
        assert_eq!((comparison.rank, comparison.total), (Some(0), Some(42)));
        apply_from_bytes(&mut chart, path, &bytes, &source, None).unwrap();
        assert_eq!((chart.metadata.judge_rank, chart.metadata.lr2_total), scan);
        let ordinary = chart.metadata.pre_lr2_headers.unwrap();
        assert_eq!(ordinary.total, Some(86.5));
        assert_eq!(
            ordinary.rank,
            Some(JudgeRankSpec { value: 50, kind: JudgeRankKind::DefExRank })
        );
    }

    /// S7-2: the key mode scan and the re-read both lose the BOM line.
    #[test]
    fn s7_2_utf8_bom_line_does_not_count_for_the_key_mode() {
        let chart = load_bytes(&with_utf8_bom("#00121:01\n#BPM 120\n#00111:01\n"));
        assert_eq!(chart.source_key_mode().raw(), lr2_scan_key_mode(b"#BPM 120\n#00111:01\n"));
        assert_eq!(chart.source_key_mode().raw(), KeyMode::K5);
        assert!(chart.lane_notes[Lane::Key1.index() + 8..].iter().all(|notes| notes.is_empty()));
    }

    /// S7-3: UTF-32BE (BOM `00 00 FE FF`) loads no notes, like UTF-16.
    #[test]
    fn s7_3_utf32be_charts_load_no_notes() {
        let mut bytes = vec![0x00, 0x00, 0xFE, 0xFF];
        for c in "#BPM 120\r\n#WAV01 a.wav\r\n#00111:01\r\n".chars() {
            bytes.extend_from_slice(&u32::from(c).to_be_bytes());
        }
        let path = Path::new("legacy.bms");
        let source = BmsRandomSource::Lr2Seed(1);
        let mut imported =
            import_chart_bytes_with_assets(path, &bytes, source.clone(), AssetLookup::Declared)
                .unwrap();
        apply_from_bytes(&mut imported.chart, path, &bytes, &source, None).unwrap();
        assert_eq!(imported.chart.total_notes, 0);
        assert!(imported.chart.timing_events.is_empty());
    }

    fn objects_of(text: &str, pms: bool) -> Vec<(i32, u32)> {
        let path = Path::new("legacy.bms");
        let intermediate = bms_rs_adapter::import_bms_bytes_to_intermediate(
            path,
            (text.as_bytes(), None),
            &BmsRandomSource::Lr2Seed(1),
            &mut Vec::new(),
            &mut Vec::new(),
            &mut None,
            &mut Vec::new(),
        )
        .unwrap();
        let mut found: Vec<(i32, u32)> =
            super::super::openlr2_objects::load(text, &intermediate, pms)
                .objects
                .iter()
                .filter(|o| (10..30).contains(&o.op))
                .map(|o| (o.op, o.position as u32))
                .collect();
        found.sort();
        found
    }

    /// S7-4: `isPMS` follows `is9key` only after a data line, so the line right after
    /// `#FP/DSC` is converted as DSC alone and the later ones as DSC and PMS.
    #[test]
    fn s7_4_fp_dsc_turns_pms_on_after_the_next_data_line() {
        let objects =
            objects_of("#BPM 120\n#WAV01 a.wav\n#FP/DSC\n#00117:01\n#00217:01\n#00322:01\n", false);
        assert_eq!(objects, vec![(16, 3), (19, 2)]);
    }

    /// S7-5: without `#FP/DSC` the conversion is the extension's, as before.
    #[test]
    fn s7_5_pms_state_is_unchanged_without_fp_dsc() {
        let text = "#BPM 120\n#WAV01 a.wav\n#00117:01\n#00122:01\n#00216:01\n";
        assert_eq!(objects_of(text, false), vec![(10, 2), (22, 1)]);
        assert_eq!(objects_of(text, true), vec![(16, 1), (18, 2), (19, 1)]);
    }

    #[test]
    fn bpm_stop_and_measure_length_share_the_clock() {
        let chart = load(
            "#BPM 120\n#BPM01 240\n#STOP01 192\n#00002:0.5\n#00108:01\n#00109:01\n#00111:01\n#00211:01\n",
        );
        let notes = &chart.lane_notes[Lane::Key1.index()];
        assert_eq!(notes[0].time.0, 1_000_000);
        assert_eq!(notes[1].time.0, 3_000_000);
    }

    /// Slot keys are base 36 in a normal chart: `1A` is 46, which bms-rs
    /// indexes as 72. The extended BPM and STOP must still be found.
    #[test]
    fn extended_bpm_and_stop_slots_use_the_chart_base() {
        let chart =
            load("#BPM 120\n#BPM1A 240\n#STOP1A 192\n#00108:1A\n#00109:1A\n#00111:01\n#00211:01\n");
        let notes = &chart.lane_notes[Lane::Key1.index()];
        // 2 s at 120, then a 1 s stop at 240 (192 / 192 * 240000 / 240).
        assert_eq!(notes[0].time.0, 2_000_000);
        assert_eq!(notes[1].time.0, 4_000_000);
    }

    /// LR2 leaves an unset slot at -1: BPM |-1| = 1, STOP -1 (a negative stop).
    #[test]
    fn unset_extended_bpm_and_stop_slots_are_minus_one() {
        let bpm = load("#BPM 120\n#00108:02\n#00111:01\n#00211:01\n");
        let notes = &bpm.lane_notes[Lane::Key1.index()];
        assert_eq!(notes[1].time.0 - notes[0].time.0, 240_000_000);
        let stop = load("#BPM 120\n#00109:02\n#00111:01\n#00211:01\n");
        let notes = &stop.lane_notes[Lane::Key1.index()];
        assert_eq!(notes[1].time.0 - notes[0].time.0, 1_989_583);
    }

    /// (kind, time ms) of a lane after the LR2 rebuild.
    fn lane(chart: &PlayableChart, lane: Lane) -> Vec<(crate::model::NoteKind, i64)> {
        chart.lane_notes[lane.index()]
            .iter()
            .filter(|n| n.kind != crate::model::NoteKind::Invisible)
            .map(|n| (n.kind, n.time.0 / 1000))
            .collect()
    }

    use crate::model::NoteKind::{FreeZoneEnd, LongEnd, LongStart, Mine, Tap};

    /// The total the plain loader (not the OpenLR2 rebuild) gives `text`.
    fn plain_total(text: &str) -> u32 {
        import_chart_bytes_with_assets(
            Path::new("legacy.bms"),
            text.as_bytes(),
            BmsRandomSource::Lr2Seed(1),
            AssetLookup::Declared,
        )
        .unwrap()
        .chart
        .total_notes
    }

    /// 2 normal notes (KEY1 at 4000 and 6000 ms) and a FREE ZONE on the scratch lane (2000..2500 ms).
    const Z: &str = "#BPM 120\n#WAV01 k.wav\n#001SF:01\n#00211:01\n#00311:01\n";

    /// O9-5a: the FREE ZONE is one scored note itself.
    #[test]
    fn o9_5a_a_free_zone_is_counted_as_a_note() {
        let chart = load(Z);
        assert_eq!(chart.metadata.free_zones.len(), 1);
        assert_eq!(chart.metadata.free_zones[0].lane, Lane::Scratch);
        assert_eq!(chart.metadata.free_zones[0].inner_notes.len(), 0);
        assert_eq!(chart.total_notes, 3);
    }

    /// O9-5c: two zones.
    #[test]
    fn o9_5c_every_free_zone_is_counted() {
        let text = "#BPM 120\n#WAV01 k.wav\n#001SF:01\n#003SF:01\n#00211:01\n#00411:01\n";
        let chart = load(text);
        assert_eq!(chart.metadata.free_zones.len(), 2);
        assert_eq!(chart.total_notes, 4);
        assert_eq!(plain_total(text), 4);
    }

    /// O9-5d: a long note of the zone's lane that touches the zone is inside it: neither end is counted.
    #[test]
    fn o9_5d_a_long_note_touching_the_zone_is_not_counted() {
        let text = format!("{Z}#00156:00010100\n");
        let chart = load(&text);
        assert_eq!(
            chart.metadata.free_zones[0].inner_notes.len(),
            2,
            "{:?}",
            chart.metadata.free_zones
        );
        assert_eq!(chart.total_notes, 3);
        assert_eq!(plain_total(&text), 3);
    }

    /// O9-5e: a mine inside the zone is not a scored note.
    #[test]
    fn o9_5e_a_mine_inside_the_zone_is_not_counted() {
        let text = format!("{Z}#001D6:01\n");
        let chart = load(&text);
        assert_eq!(chart.total_notes, 3);
        assert_eq!(plain_total(&text), 3);
    }

    /// O9-5f: the LN that replaces a mine still takes one off (OpenLR2), which the plain loader does not.
    #[test]
    fn o9_5f_the_replaced_mine_still_takes_one_off() {
        let text = format!("{Z}#00151:00010100\n#001D1:00020000\n");
        assert_eq!(load(&text).total_notes, 3);
        assert_eq!(plain_total(&text), 4);
    }

    /// O9-5g: the plain loader counts the zone the same way.
    #[test]
    fn o9_5g_the_plain_loader_counts_the_zone_too() {
        assert_eq!(plain_total(Z), 3);
        assert_eq!(load(Z).total_notes, plain_total(Z));
    }

    /// The chart `S` of O10-3: bar 1 is 0.001 of a bar (2 ms: 2000 to 2002 ms) with a FREE ZONE
    /// on the scratch lane from 0 to 1/3 of the bar and a scratch note at 1/2; KEY1 is at the head
    /// of bar 2 (2002 ms).
    const S: &str = "#BPM 120\n#WAV01 k.wav\n#00102:0.001\n#001SG:010100\n#00116:0001\n#00211:01\n";

    /// `(kind, tick, sub_tick, time µs)` of a lane, in lane order.
    fn placed(chart: &PlayableChart, lane: Lane) -> Vec<(crate::model::NoteKind, u64, u32, i64)> {
        chart.lane_notes[lane.index()]
            .iter()
            .map(|n| (n.kind, n.tick.0, n.sub_tick, n.time.0))
            .collect()
    }

    /// O10-3a: the scratch note after the end of the zone, in the same tick, is not inside it: the
    /// zone has no inner note and the note is scored on its own (the total is 3).
    #[test]
    fn o10_3a_a_note_after_the_zone_in_the_same_tick_is_not_inside_it() {
        let chart = load(S);
        let zone = &chart.metadata.free_zones[0];
        assert_eq!((zone.end_tick.0, zone.end_sub_tick), (3841, 280_000));
        assert!(zone.inner_notes.is_empty(), "{zone:?}");
        let scratch = chart.lane_notes[Lane::Scratch.index()]
            .iter()
            .find(|n| n.kind == Tap)
            .expect("the scratch note");
        assert_eq!((scratch.tick.0, scratch.sub_tick), (3841, 920_000));
        assert!(!chart.is_free_zone_inner(scratch.id));
        assert_eq!(chart.total_notes, 3);
    }

    /// O10-3b: the zone ends where OpenLR2 puts 1/3 of the bar (2000.666 ms), not at the time of the
    /// object in the same tick.
    #[test]
    fn o10_3b_the_zone_ends_at_its_own_time() {
        let chart = load(S);
        let zone = &chart.metadata.free_zones[0];
        assert_eq!(zone.end_time.0, 2_000_666);
        let end = chart.lane_notes[Lane::Scratch.index()]
            .iter()
            .find(|n| n.kind == FreeZoneEnd)
            .expect("the end of the zone");
        assert_eq!(end.time.0, 2_000_666);
        let scratch = chart.lane_notes[Lane::Scratch.index()]
            .iter()
            .find(|n| n.kind == Tap)
            .expect("the scratch note");
        assert_eq!(scratch.time.0, 2_001_000);
    }

    /// O10-3c: the plain loader reads `S` the same way.
    #[test]
    fn o10_3c_the_plain_loader_agrees_on_the_zone() {
        let imported = import_chart_bytes_with_assets(
            Path::new("legacy.bms"),
            S.as_bytes(),
            BmsRandomSource::Lr2Seed(1),
            AssetLookup::Declared,
        )
        .unwrap();
        assert_eq!(imported.chart.total_notes, 3);
        assert!(imported.chart.metadata.free_zones[0].inner_notes.is_empty());
    }

    /// O10-3d: a note at the very start of the zone is inside it, as in the plain loader.
    #[test]
    fn o10_3d_a_note_at_the_start_of_the_zone_is_inside_it() {
        let text = S.replace("#00116:0001", "#00116:010000");
        let chart = load(&text);
        assert_eq!(chart.metadata.free_zones[0].inner_notes.len(), 1);
        assert_eq!(chart.total_notes, 2);
        assert_eq!(plain_total(&text), 2);
    }

    /// O10-3e: a note exactly at the end of the zone is inside it, as in the plain loader.
    #[test]
    fn o10_3e_a_note_at_the_end_of_the_zone_is_inside_it() {
        let text = S.replace("#00116:0001", "#00116:000100");
        let chart = load(&text);
        assert_eq!(chart.metadata.free_zones[0].inner_notes.len(), 1);
        assert_eq!(chart.total_notes, 2);
        assert_eq!(plain_total(&text), 2);
        let lane = &chart.lane_notes[Lane::Scratch.index()];
        let end = lane.iter().find(|n| n.kind == FreeZoneEnd).unwrap();
        let tap = lane.iter().find(|n| n.kind == Tap).unwrap();
        assert_eq!(end.time, tap.time);
    }

    /// O10-3f: a note inside the zone in the tick of its end, before the end, is inside.
    #[test]
    fn o10_3f_a_note_before_the_end_in_the_tick_of_the_end_is_inside_it() {
        // 7/24 of the bar: tick 3841, before the end at 1/3.
        let text =
            S.replace("#00116:0001", &format!("#00116:{}01{}", "00".repeat(7), "00".repeat(16)));
        let chart = load(&text);
        let tap = chart.lane_notes[Lane::Scratch.index()].iter().find(|n| n.kind == Tap).unwrap();
        assert_eq!(tap.tick.0, 3841);
        assert!(tap.sub_tick < 280_000, "{tap:?}");
        assert_eq!(chart.metadata.free_zones[0].inner_notes.len(), 1);
        assert_eq!(chart.total_notes, 2);
        assert_eq!(plain_total(&text), 2);
    }

    /// O10-3h: dummy / invisible notes of the same tick as a normal note keep their own times, and the
    /// lane stays in time order.
    #[test]
    fn o10_3h_notes_kept_from_bmz_are_timed_by_their_position_in_the_tick() {
        // KEY1 at the head of bar 1 (2000 ms), an invisible note at 1/4 (2000.5 ms): one tick.
        let text = "#BPM 120\n#WAV01 k.wav\n#00102:0.001\n#00111:01\n#00131:00010000\n#00211:01\n";
        let chart = load(text);
        let lane = placed(&chart, Lane::Key1);
        let normal = lane.iter().find(|n| n.0 == Tap).unwrap();
        let invisible = lane.iter().find(|n| n.0 == crate::model::NoteKind::Invisible).unwrap();
        assert_eq!((normal.1, invisible.1), (invisible.1, normal.1), "one tick: {lane:?}");
        assert_eq!(normal.3, 2_000_000);
        assert_eq!(invisible.3, 2_000_500);
        assert!(lane.windows(2).all(|w| w[0].3 <= w[1].3), "{lane:?}");
    }

    /// The chart of the owner's third review: bar 1 is 0.000390625 of a bar (0.78125 ms, inside one tick),
    /// a STOP of 192 at its last position, a FREE ZONE on the scratch lane from its head to its last
    /// position, and KEY1 at the head of bar 2.
    const ST: &str = "#BPM 120\n#WAV01 k.wav\n#STOP01 192\n#00102:0.000390625\n#001SG:010001\n#00109:00000001\n#00211:01\n";

    /// O10-3k: the measure objects have their own place in a tick too: the zone ends before the
    /// STOP at its tick, and the STOP and bar 2 follow at their own times.
    #[test]
    fn o10_3k_a_measure_starting_inside_a_tick_does_not_time_the_notes_before_it() {
        let chart = load(ST);
        let zone = &chart.metadata.free_zones[0];
        assert_eq!((zone.end_tick.0, zone.end_sub_tick), (3841, 0));
        assert_eq!(zone.end_time.0, 2_000_520);
        let end = chart.lane_notes[Lane::Scratch.index()]
            .iter()
            .find(|n| n.kind == FreeZoneEnd)
            .expect("the end of the zone");
        assert_eq!(end.time.0, 2_000_520);
        let stop = chart
            .timing_events
            .iter()
            .find(|e| matches!(e.kind, crate::model::TimingEventKind::Stop { .. }))
            .expect("the STOP");
        assert_eq!(stop.time.0, 2_000_585);
        let key1 = chart.lane_notes[Lane::Key1.index()].iter().find(|n| n.kind == Tap).unwrap();
        assert_eq!(key1.time.0, 4_000_781);
        assert_eq!(chart.bar_lines.iter().find(|b| b.measure == 2).unwrap().time.0, 4_000_781);
        assert_eq!(chart.total_notes, 2);
    }

    /// O10-3n: SCROLL and SPEED keep distinct positions and times on either side
    /// of a STOP even when both positions share the same integer tick.
    #[test]
    fn o10_3n_events_in_a_tick_with_a_stop_keep_their_own_positions() {
        let text = format!(
            "{ST}#SCROLL01 2\n#SCROLL02 3\n#SCROLL03 4\n#001SC:01000003\n#002SC:0200\n\
             #SPEED01 2\n#SPEED02 3\n#001SP:00000001\n#002SP:02\n"
        );
        let chart = load(&text);
        let at: Vec<_> =
            chart.scroll_events.iter().map(|e| (e.scroll_tick(), e.time.0, e.factor)).collect();
        assert_eq!(
            at,
            [(3840.0, 2_000_000, 2.0), (3841.125, 2_000_585, 4.0), (3841.5, 4_000_781, 3.0)]
        );
        let at: Vec<_> =
            chart.speed_events.iter().map(|e| (e.scroll_tick(), e.time.0, e.factor)).collect();
        assert_eq!(at, [(3841.125, 2_000_585, 2.0), (3841.5, 4_000_781, 3.0)]);
        let bars: Vec<_> = chart.bar_lines.iter().map(|b| (b.measure, b.time.0)).collect();
        assert_eq!(bars, [(0, 0), (1, 2_000_000), (2, 4_000_781)]);
    }

    /// O10-3i: an event at the tick of such a note keeps the time of the tick.
    #[test]
    fn o10_3i_an_event_keeps_the_time_of_its_tick() {
        let text = "#BPM 120\n#WAV01 k.wav\n#SCROLL01 2\n#00102:0.001\n#001SC:01\n#00111:00010000\n#00211:01\n";
        let chart = load(text);
        assert_eq!(chart.scroll_events.len(), 1);
        assert_eq!(chart.scroll_events[0].time.0, 2_000_000);
    }

    /// An #LNOBJ note with nothing pending stays a normal note (`//CHECK: haha`).
    #[test]
    fn rebuild_keeps_an_orphan_lnobj_as_a_tap() {
        // 120 BPM: 2 s per measure. 01 @4/12, ZZ @8/12 (end), ZZ @10/12 (orphan).
        let chart = load("#BPM 120\n#LNOBJ ZZ\n#00111:0000000001000000ZZ00ZZ00\n#00211:01\n");
        assert_eq!(
            lane(&chart, Lane::Key1),
            [(LongStart, 2666), (LongEnd, 3333), (Tap, 3666), (Tap, 4000)]
        );
        assert_eq!(chart.total_notes, 3);
    }

    /// LN channels and #LNOBJ candidates share LR2's pending slot: the first
    /// LN-channel object closes a normal note waiting for an #LNOBJ end.
    #[test]
    fn rebuild_lets_an_ln_channel_close_a_pending_normal_note() {
        let chart = load("#BPM 120\n#LNOBJ 05\n#00111:01\n#00251:0101\n#00311:01\n");
        // 01 @2 s becomes an LN to 4 s; the second 51 object starts an LN
        // with no end, which plays as a single note.
        assert_eq!(
            lane(&chart, Lane::Key1),
            [(LongStart, 2000), (LongEnd, 4000), (Tap, 5000), (Tap, 6000)]
        );
        assert_eq!(chart.total_notes, 3);
    }

    /// Objects inside an LN, including its end time, are dropped; an LN start
    /// replaces a single note at the same time.
    #[test]
    fn rebuild_drops_notes_inside_ln_and_lets_ln_replace_a_tap() {
        let chart = load("#BPM 120\n#00111:01010101\n#00151:01000001\n#00211:01\n");
        assert_eq!(lane(&chart, Lane::Key1), [(LongStart, 2000), (LongEnd, 3500), (Tap, 4000)]);
        assert_eq!(chart.total_notes, 2);
    }

    /// A mine at the time of a note is dropped; mines are not counted.
    #[test]
    fn rebuild_places_mines_after_notes_and_does_not_count_them() {
        let chart = load("#BPM 120\n#00111:0100\n#001D1:0505\n#00211:01\n");
        assert_eq!(lane(&chart, Lane::Key1), [(Tap, 2000), (Mine, 3000), (Tap, 4000)]);
        assert_eq!(chart.total_notes, 2);
    }

    fn mine_damages(chart: &PlayableChart, lane: Lane) -> Vec<(i64, f64)> {
        chart.lane_notes[lane.index()]
            .iter()
            .filter(|n| n.kind == Mine)
            .map(|n| (n.time.0 / 1000, n.damage.unwrap()))
            .collect()
    }

    /// LR2 reads mine values like OpenLR2 (`Base36or62ToInt` at parse
    /// time): base 62 on the lines after `#BASE 62`, base 36 before it.
    /// beatoraja and LR2oraja always read base 36; that is the BMZ loader.
    #[test]
    fn mine_values_follow_the_base_declared_before_the_line() {
        // 120 BPM: 2 s per measure; each line puts mines at 0, 0.5, 1, 1.5, 2 s
        // into measure 1 on 1P key 1 (D1) and 2P key 1 (E1).
        let mines = "#001D1:100a0AZZzz\n#001E1:100a0AZZzz\n";
        let notes = "#00211:01\n#00221:01\n";
        let base36 = [(2000, 36.0), (2400, 10.0), (2800, 10.0), (3200, 1295.0), (3600, 1295.0)];
        let base62 = [(2000, 62.0), (2400, 36.0), (2800, 10.0), (3200, 2205.0), (3600, 3843.0)];

        let without = load(&format!("#BPM 120\n{mines}{notes}"));
        let before = load(&format!("#BPM 120\n#BASE 62\n{mines}{notes}"));
        let after = load(&format!("#BPM 120\n{mines}#BASE 62\n{notes}"));
        for lane in [Lane::Key1, Lane::Key8] {
            assert_eq!(mine_damages(&without, lane), base36, "{lane:?} without #BASE 62");
            assert_eq!(mine_damages(&before, lane), base62, "{lane:?} #BASE 62 before");
            assert_eq!(mine_damages(&after, lane), base36, "{lane:?} #BASE 62 after");
        }
    }

    /// `channelConvert`: 16 is the scratch, 18/19 are keys 6/7. LR2 has no
    /// object for 17, but BMZ reads it as a FREE ZONE and the rebuild keeps it;
    /// the scratch note inside is not scored.
    #[test]
    fn rebuild_uses_lr2_channel_mapping() {
        let chart = load("#BPM 120\n#00116:01\n#00117:01\n#00118:01\n#00119:01\n");
        assert_eq!(lane(&chart, Lane::Scratch), [(Tap, 2000), (FreeZoneEnd, 2500)]);
        assert_eq!(chart.metadata.free_zones.len(), 1);
        assert_eq!(chart.metadata.free_zones[0].inner_notes.len(), 1);
        assert_eq!(lane(&chart, Lane::Key6), [(Tap, 2000)]);
        assert_eq!(lane(&chart, Lane::Key7), [(Tap, 2000)]);
        // The FREE ZONE itself is one scored note, with KEY6 and KEY7.
        assert_eq!(chart.total_notes, 3);
    }

    fn loaded_objects(text: &str) -> super::super::openlr2_objects::Loaded {
        let path = Path::new("legacy.bms");
        let source = bms_rs_adapter::import_bms_bytes_to_intermediate(
            path,
            (text.as_bytes(), None),
            &BmsRandomSource::Lr2Seed(1),
            &mut Vec::new(),
            &mut Vec::new(),
            &mut None,
            &mut Vec::new(),
        )
        .unwrap();
        super::super::openlr2_objects::load(text, &source, false)
    }

    #[test]
    fn inconsistent_position_order_matches_openlr2_qsort() {
        // Two BGM lines split 9789 and 9781 ways put many positions less than
        // 1/100000 measure apart. OpenLR2 (oracle, v261101) times the notes at
        // 2399.9999999999864 and 3599.9999999999864 ms; walking the positions
        // in true order gives 2399.9999999999845 instead.
        let text = format!(
            "#BPM 200\n#WAV01 a.wav\n#00101:{}\n#00101:{}\n#00211:01\n#00311:01\n",
            "01".repeat(9789),
            "01".repeat(9781)
        );
        let loaded = loaded_objects(&text);
        let notes: Vec<f64> =
            loaded.objects.iter().filter(|o| o.op == 11).map(|o| o.realtime).collect();
        assert_eq!(notes, [2399.9999999999864, 3599.9999999999864]);
    }

    #[test]
    fn long_lines_are_cut_like_fgets() {
        // 102,399 characters per read: the first piece keeps (102399 - 7) / 2
        // objects, the note at the very end of the line is lost.
        let objects = 60_000;
        let mut data = "00".repeat(objects - 1);
        data.push_str("01");
        let chart = load(&format!("#BPM 120\n#00111:{data}\n#00211:01\n"));
        assert_eq!(chart.total_notes, 1);
    }

    #[test]
    fn utf16_charts_load_no_notes() {
        let text: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(
                "#BPM 120\r\n#WAV01 a.wav\r\n#00111:01\r\n#00101:01\r\n#00103:FF\r\n"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect();
        let path = Path::new("legacy.bms");
        let source = BmsRandomSource::Lr2Seed(1);
        let mut imported =
            import_chart_bytes_with_assets(path, &text, source.clone(), AssetLookup::Declared)
                .unwrap();
        assert!(!imported.chart.bgm_events.is_empty());
        apply_from_bytes(&mut imported.chart, path, &text, &source, None).unwrap();
        assert_eq!(imported.chart.total_notes, 0);
        // Nor any BGM or BPM change.
        assert!(imported.chart.bgm_events.is_empty());
        assert!(imported.chart.timing_events.is_empty());
    }

    /// A plain BMS with a BPM change, a STOP and a measure-length change. The
    /// helpers below add BMZ extensions to it.
    const L_BASE: &str = "#BPM 120\n#BPM01 180\n#STOP01 96\n#WAV01 a.wav\n#WAV05 e.wav\n#WAV06 f.wav\n\
        #00111:01000100\n#00112:0001\n#00116:01\n\
        #00202:0.75\n#00211:01010000\n#00213:0100\n\
        #00303:78\n#00311:0101\n#00316:0001\n\
        #00408:01\n#00411:01\n#00414:01\n\
        #00509:01\n#00511:01\n#00512:0100\n";

    /// Every note that is not a BMZ extension: `(lane, kind, id, time, tick)`,
    /// per lane in order, and the `legacy_note_ms` of those notes.
    fn plain_notes(chart: &PlayableChart) -> Vec<(Lane, NoteKind, u32, i64, u64)> {
        use crate::model::NoteKind::{Invisible, Potion};
        Lane::ALL
            .into_iter()
            .flat_map(|lane| {
                chart.lane_notes[lane.index()]
                    .iter()
                    .filter(|n| !matches!(n.kind, Potion | FreeZoneEnd | Invisible))
                    .map(move |n| (lane, n.kind, n.id.0, n.time.0, n.tick.0))
            })
            .collect()
    }

    fn note_ms(chart: &PlayableChart) -> Vec<(u32, f64)> {
        let mut ms: Vec<_> = chart
            .metadata
            .legacy_note_ms
            .as_ref()
            .expect("LR2 keeps the exact times")
            .iter()
            .map(|(id, ms)| (id.0, *ms))
            .collect();
        ms.sort_by_key(|&(id, _)| id);
        ms
    }

    /// L1: adding a POTION leaves the notes of the plain BMS as they were: their
    /// time, `legacy_note_ms`, IDs and order in the lane.
    #[test]
    fn l1_a_potion_leaves_the_plain_notes_unchanged() {
        let base = load(L_BASE);
        // Each potion sits where no plain note of its lane is.
        for potion in
            ["#002F1:00000A00\n", "#001F1:0000000A00000000\n", "#003F2:0A\n", "#005F1:000A\n"]
        {
            let extended = load(&format!("{L_BASE}{potion}"));
            assert!(
                extended.lane_notes.iter().flatten().any(|n| n.kind == NoteKind::Potion),
                "{potion}"
            );
            assert_eq!(plain_notes(&extended), plain_notes(&base), "{potion}");
            assert_eq!(note_ms(&extended), note_ms(&base), "{potion}");
            assert_eq!(extended.total_notes, base.total_notes, "{potion}");
        }
    }

    /// L1 (clock): a POTION where LR2 has no object takes LR2's time there, by
    /// LR2's reading of the BPM, STOP and measure length. BMZ reads an unset
    /// extended BPM slot differently (LR2 plays it as BPM 1).
    #[test]
    fn l1_a_potion_between_objects_takes_the_lr2_clock() {
        use crate::import::{AssetLookup, import_chart_bytes_with_assets};
        let potion_time = |text: &str| {
            let chart = load(text);
            let potion = chart.lane_notes[Lane::Key2.index()]
                .iter()
                .find(|n| n.kind == NoteKind::Potion)
                .expect("the potion stays");
            potion.time.0
        };
        // Unset BPM slot 02: LR2 plays BPM 1 from measure 1. A half measure at
        // BPM 1 is 120 s, after the 2 s of measure 0.
        let bpm = "#BPM 120\n#00108:02\n#00111:01\n#001F2:000A\n#00211:01\n";
        assert_eq!(potion_time(bpm), 122_000_000);
        let bmz = import_chart_bytes_with_assets(
            Path::new("legacy.bms"),
            bpm.as_bytes(),
            BmsRandomSource::Lr2Seed(1),
            AssetLookup::Declared,
        )
        .unwrap()
        .chart;
        let bmz_time = bmz.lane_notes[Lane::Key2.index()]
            .iter()
            .find(|n| n.kind == NoteKind::Potion)
            .unwrap()
            .time
            .0;
        assert_ne!(bmz_time, 122_000_000, "the case must differ between BMZ and LR2");
        // A STOP of one beat-measure (2 s at 120) at the start of measure 1.
        let stop = "#BPM 120\n#STOP01 192\n#00109:01\n#00111:01\n#001F2:000A\n#00211:01\n";
        assert_eq!(potion_time(stop), 5_000_000);
        // A shortened measure.
        let short = "#BPM 120\n#00102:0.5\n#00111:01\n#001F2:000A\n#00211:01\n";
        assert_eq!(potion_time(short), 2_500_000);
    }

    /// L2: a FREE ZONE stays, with the IDs of the plain notes inside it.
    #[test]
    fn l2_a_free_zone_stays_with_its_inner_notes() {
        let base = load(L_BASE);
        // Channel 17 puts a zone on the scratch at measure 1 (a quarter measure
        // long), which holds the scratch note of measure 1.
        let extended = load(&format!("{L_BASE}#00117:01\n"));
        assert_eq!(plain_notes(&extended), plain_notes(&base));
        assert_eq!(note_ms(&extended), note_ms(&base));
        let zones = &extended.metadata.free_zones;
        assert_eq!(zones.len(), 1);
        let scratch_note = base.lane_notes[Lane::Scratch.index()][0].id;
        assert_eq!(zones[0].inner_notes, [scratch_note]);
        assert_eq!(zones[0].start_time, TimeUs(2_000_000));
        assert_eq!(zones[0].end_time, TimeUs(2_500_000));
        assert!(
            extended.lane_notes[Lane::Scratch.index()].iter().any(|n| n.id == zones[0].note_id)
        );
        // The notes inside a zone are not scored; the zone itself is one scored note.
        assert_eq!(extended.total_notes, base.total_notes - 1 + 1);
    }

    /// L3: the kind of a pair follows the end object that closes it.
    #[test]
    fn l3_a_typed_end_object_gives_the_pair_its_kind() {
        let chart = load(
            "#BPM 120\n#LNOBJ 05\n#CNOBJ 06\n#WAV01 a.wav\n#WAV05 e.wav\n#WAV06 f.wav\n\
            #00111:0105\n#00112:0106\n",
        );
        assert_eq!(chart.long_notes.len(), 2);
        let pair = |lane| chart.long_notes.iter().find(|p| p.lane == lane).unwrap();
        assert_eq!(pair(Lane::Key1).mode, None);
        assert_eq!(pair(Lane::Key2).mode, Some(crate::model::LongNoteMode::Cn));
        for lane in [Lane::Key1, Lane::Key2] {
            assert_eq!(pair(lane).start_time, TimeUs(2_000_000));
            assert_eq!(pair(lane).end_time, TimeUs(3_000_000));
        }
    }

    /// L4 / L6: a long note the chart gives no kind is an LN; `#LNMODE 2` makes
    /// it a CN, and the count of notes is the same.
    #[test]
    fn l4_l6_the_effective_kind_follows_the_chart() {
        let channel = "#WAV01 a.wav\n#00151:0101\n";
        let plain = load(&format!("#BPM 120\n{channel}"));
        let cn = load(&format!("#BPM 120\n#LNMODE 2\n{channel}"));
        let effective = |chart: &PlayableChart| {
            chart
                .long_notes
                .iter()
                .map(|p| p.mode.unwrap_or(chart.metadata.long_note_mode))
                .collect::<Vec<_>>()
        };
        assert_eq!(effective(&plain), [crate::model::LongNoteMode::Ln]);
        assert_eq!(effective(&cn), [crate::model::LongNoteMode::Cn]);
        assert_eq!(plain.total_notes, 1);
        assert_eq!(cn.total_notes, 1);
    }

    /// L7: extensions add no margin before the first note.
    #[test]
    fn l7_extensions_add_no_start_margin() {
        let chart = load(&format!("{L_BASE}#001F1:0A\n#00117:01\n"));
        assert_eq!(chart.metadata.start_note_margin, TimeUs(0));
    }

    /// L8: adding LR2's dummy-note and potion lines to a plain BMS leaves its normal notes, their
    /// times and IDs, `legacy_note_ms`, BGM, BGA, BPM/STOP/measure-length events, key mode and note
    /// count as they were. The added lines appear only as dummy notes and potions.
    #[test]
    fn l8_extension_lines_add_only_dummies_and_potions_to_the_plain_bms() {
        let extension = "#001H8:01\n#001H9:01\n#001H2:02\n#001H3:80\n#001H1:01\n#001H4:01\n\
            #001J1:0101\n#001G1:01\n";
        let base = load(L_BASE);
        let extended = load(&format!("{L_BASE}{extension}"));
        let is_dummy_or_potion = |kind: NoteKind| kind.is_dummy() || kind == NoteKind::Potion;
        let non_dummy = |chart: &PlayableChart| {
            plain_notes(chart).into_iter().filter(|n| !n.1.is_dummy()).collect::<Vec<_>>()
        };
        assert_eq!(non_dummy(&extended), non_dummy(&base));
        assert_eq!(note_ms(&extended), note_ms(&base));
        assert_eq!(format!("{:?}", extended.bgm_events), format!("{:?}", base.bgm_events));
        assert_eq!(format!("{:?}", extended.bga_events), format!("{:?}", base.bga_events));
        assert_eq!(format!("{:?}", extended.timing_events), format!("{:?}", base.timing_events));
        assert_eq!(extended.source_key_mode().raw(), base.source_key_mode().raw());
        assert_eq!(extended.total_notes, base.total_notes);
        let added: Vec<NoteKind> = extended
            .lane_notes
            .iter()
            .flatten()
            .map(|n| n.kind)
            .filter(|kind| !base.lane_notes.iter().flatten().any(|b| b.kind == *kind))
            .collect();
        assert!(added.iter().all(|kind| is_dummy_or_potion(*kind)), "{added:?}");
        assert!(added.iter().any(|kind| kind.is_dummy()), "{added:?}");
        assert!(added.contains(&NoteKind::Potion), "{added:?}");
    }

    /// L9: a normal note at 3/8 of the first measure keeps its `legacy_note_ms` (bit for bit) and its
    /// time with or without a POTION at 1/3, and the POTION takes LR2's clock. A note in measure 0
    /// inserts one measure (1333.33 ms at `#BPM 180`) first, so the note is at 1333.33 + 500.0 ms and
    /// the POTION at 1333.33 + 444.44 ms.
    #[test]
    fn l9_a_note_at_three_eighths_keeps_its_time_beside_a_potion_at_one_third() {
        let slots = ["00", "00", "00", "01", "00", "00", "00", "00"].concat();
        let plain = format!("#BPM 180\n#00111:{slots}\n");
        let base = load(&plain);
        let extended = load(&format!("{plain}#001F1:000100\n"));
        let base_ms = note_ms(&base);
        let extended_ms = note_ms(&extended);
        assert_eq!(base_ms.len(), 1);
        assert_eq!(extended_ms.len(), base_ms.len());
        assert_eq!(extended_ms[0].0, base_ms[0].0);
        assert_eq!(extended_ms[0].1.to_bits(), base_ms[0].1.to_bits());
        assert_eq!(plain_notes(&extended), plain_notes(&base));
        let time_of = |chart: &PlayableChart, kind: NoteKind| {
            chart.lane_notes.iter().flatten().find(|n| n.kind == kind).map(|n| n.time.0)
        };
        let tap = time_of(&base, NoteKind::Tap).expect("the note");
        assert_eq!(time_of(&extended, NoteKind::Tap), Some(tap));
        let potion = time_of(&extended, NoteKind::Potion).expect("the potion stays");
        // The measure is 240 / 180 s = 1333.33 ms. The note is at 3/8 and the POTION at 1/3 of it, after
        // the inserted measure, so they are 1333.33 * (3/8 - 1/3) = 55.56 ms apart.
        assert!((tap as f64 - 1_833_333.33).abs() <= 1.0, "note at {tap} µs");
        assert!(
            (tap - potion) as f64 - 55_555.56 <= 1.0,
            "potion at {potion} µs, note at {tap} µs"
        );
        assert!(((tap - potion) as f64 - 55_555.56).abs() <= 1.0, "potion at {potion} µs");
    }

    /// L10: the text handed to the LR2 re-read is not changed by the extension-note removal when the
    /// chart has no extension notes: `#00117` and `#001SF` are not extension lines.
    #[test]
    fn l10_lines_that_are_not_extension_notes_reach_the_reread_unchanged() {
        use crate::import::bms_rs_adapter::openlr2_resolved_text;
        let text = format!("{L_BASE}#00117:01\n#001SF:01\n");
        let path = Path::new("legacy.bms");
        let source = BmsRandomSource::Lr2Seed(1);
        let reread = openlr2_resolved_text(path, text.as_bytes(), None, &source).unwrap();
        assert_eq!(reread, text);
        // Removing the extension notes again changes nothing either.
        let again = openlr2_resolved_text(path, reread.as_bytes(), None, &source).unwrap();
        assert_eq!(again, reread);
    }

    /// Loads `text` under `name` (the extension picks `.bms` or `.pms`).
    fn load_at(name: &str, text: &str) -> PlayableChart {
        let path = Path::new(name);
        let source = BmsRandomSource::Lr2Seed(1);
        let mut imported = import_chart_bytes_with_assets(
            path,
            text.as_bytes(),
            source.clone(),
            AssetLookup::Declared,
        )
        .unwrap();
        apply_from_bytes(&mut imported.chart, path, text.as_bytes(), &source, None).unwrap();
        imported.chart
    }

    /// L11: in a `#8K` chart, a normal note (11), an invisible note on the same lane number (31),
    /// a POTION (F1) and a dummy note (H1) placed at different positions all end up on KEY1, and
    /// the key mode is 7 keys.
    #[test]
    fn l11_8k_keeps_the_normal_invisible_potion_and_dummy_on_key1() {
        let chart = load_at(
            "legacy.bms",
            "#BPM 120\n#8K\n#WAV01 a.wav\n#00111:01\n#00131:01\n#002F1:01\n#003H1:01\n#00118:00\n",
        );
        assert_eq!(chart.source_key_mode().raw(), KeyMode::K7);
        let kinds: Vec<(Lane, NoteKind)> = chart
            .lane_notes
            .iter()
            .enumerate()
            .flat_map(|(i, notes)| notes.iter().map(move |n| (Lane::ALL[i], n.kind)))
            .collect();
        assert_eq!(kinds.iter().filter(|(lane, _)| *lane == Lane::Key1).count(), 4, "{kinds:?}");
        assert_eq!(kinds.len(), 4, "{kinds:?}");
        let key1: Vec<NoteKind> = kinds.iter().map(|(_, kind)| *kind).collect();
        assert!(key1.contains(&NoteKind::Tap), "{key1:?}");
        assert!(key1.contains(&NoteKind::Invisible), "{key1:?}");
        assert!(key1.contains(&NoteKind::Potion), "{key1:?}");
        assert!(key1.iter().any(|kind| kind.is_dummy()), "{key1:?}");
    }

    /// L12: in a `#8K` chart, a FREE ZONE and the normal note inside it on the same lane, and an
    /// LN on channel 51 with `#LNMODE 2`. The zone's lane is the inner note's lane, `inner_notes`
    /// points at that note, and the LN is on KEY1 with mode CN.
    #[test]
    fn l12_8k_free_zone_keeps_its_inner_note_and_the_ln_is_cn_on_key1() {
        let chart = load_at(
            "legacy.bms",
            "#BPM 120\n#8K\n#LNMODE 2\n#WAV01 a.wav\n#00117:01\n#00116:01\n#00151:0101\n",
        );
        let zone = chart.metadata.free_zones.first().expect("the zone stays");
        let inner = chart
            .lane_notes
            .iter()
            .flatten()
            .find(|n| zone.inner_notes.contains(&n.id))
            .expect("inner note");
        assert_eq!(zone.lane, inner.lane);
        assert!(
            zone.inner_notes.iter().all(|id| chart
                .lane_notes
                .iter()
                .flatten()
                .any(|n| n.id == *id))
        );
        let pair = chart.long_notes.first().expect("LN");
        assert_eq!(pair.lane, Lane::Key1);
        assert_eq!(pair.mode, Some(crate::model::LongNoteMode::Cn));
    }

    /// L13: the elements carried over from `#8K` keep the lane of the normal note with the same
    /// lane number (channel 11, KEY1), in `#6K` (with a channel 15 note) and `#4K` (channel 14).
    #[test]
    fn l13_6k_and_4k_keep_carried_elements_with_the_normal_notes_lane() {
        for (header, channel) in [("#6K", "15"), ("#4K", "14")] {
            let chart = load_at(
                "legacy.bms",
                &format!(
                    "#BPM 120\n{header}\n#WAV01 a.wav\n#00111:01\n#00131:01\n#002F1:01\n#003H1:01\n#001{channel}:01\n"
                ),
            );
            let lanes: Vec<(NoteKind, Lane)> = chart
                .lane_notes
                .iter()
                .enumerate()
                .flat_map(|(i, notes)| notes.iter().map(move |n| (n.kind, Lane::ALL[i])))
                .collect();
            let normal = lanes.iter().find(|(kind, _)| *kind == NoteKind::Tap).expect("normal");
            assert_eq!(normal.1, Lane::Key1, "{header}: {lanes:?}");
            for (kind, lane) in &lanes {
                if matches!(kind, NoteKind::Invisible | NoteKind::Potion | NoteKind::DummyTap) {
                    assert_eq!(*lane, normal.1, "{header}: {kind:?} in {lanes:?}");
                }
            }
        }
    }

    /// The lanes of the invisible notes of `text`, in time order.
    fn invisible_lanes(text: &str) -> Vec<Lane> {
        let chart = load_at("legacy.bms", text);
        let mut notes: Vec<_> =
            chart.lane_notes.iter().flatten().filter(|n| n.kind == NoteKind::Invisible).collect();
        notes.sort_by_key(|n| n.time);
        notes.iter().map(|n| n.lane).collect()
    }

    /// S8-1: in a `#4K` chart the invisible notes of channels 33 and 34, in different measures,
    /// stay on KEY3 and KEY4 (the lanes OpenLR2 reads), though BMZ's loader moves both to KEY3.
    #[test]
    fn s8_1_4k_invisible_notes_keep_their_declared_lanes() {
        let lanes =
            invisible_lanes("#BPM 120\n#4K\n#WAV01 a.wav\n#00111:01\n#00233:01\n#00334:01\n");
        assert_eq!(lanes, vec![Lane::Key3, Lane::Key4]);
    }

    /// S8-2: the same for `#6K` and channels 34 and 35.
    #[test]
    fn s8_2_6k_invisible_notes_keep_their_declared_lanes() {
        let lanes =
            invisible_lanes("#BPM 120\n#6K\n#WAV01 a.wav\n#00111:01\n#00234:01\n#00335:01\n");
        assert_eq!(lanes, vec![Lane::Key4, Lane::Key5]);
    }

    /// The L14 chart body, without and with the `#FP/DSC` header. The POTION and the FREE ZONE
    /// start 1000 ms after the normal note (measure 1 starts at 2000 ms).
    const L14_BODY: &str = "#BPM 120\n#WAV01 a.wav\n#00111:01\n#001F1:0001\n#00117:0001\n";

    /// DSC has no scratch zones. Channel 17 after the first line is the ninth key.
    #[test]
    fn l14_fp_dsc_keeps_potions_and_reads_key_nine_once() {
        let chart = load_at("legacy.bms", &format!("#FP/DSC\n{L14_BODY}"));
        let time_of = |kind: NoteKind| {
            chart.lane_notes.iter().flatten().find(|n| n.kind == kind).map(|n| n.time.0)
        };
        let normal = time_of(NoteKind::Tap).expect("normal");
        assert_eq!(normal, 2_000_000);
        assert_eq!(time_of(NoteKind::Potion), Some(normal + 1_000_000));
        assert!(chart.metadata.free_zones.is_empty());
        assert_eq!(chart.notes_for_lane(Lane::Key9)[0].time.0, normal + 1_000_000);
        assert_eq!(chart.total_notes, 2);
    }

    /// L15: the L14 chart without `#FP/DSC`, and the same chart as `.pms`: every note has the same
    /// time in both.
    #[test]
    fn l15_the_chart_without_fp_dsc_and_the_pms_form_have_the_same_times() {
        let times = |chart: &PlayableChart| {
            let mut t: Vec<(String, i64)> = chart
                .lane_notes
                .iter()
                .flatten()
                .map(|n| (format!("{:?}", n.kind), n.time.0))
                .collect();
            t.sort();
            t
        };
        // The FREE ZONE line is left out: in `.pms` channel 17 is a plain note, not a zone.
        let body = L14_BODY.replace("#00117:0001\n", "");
        let plain = load_at("legacy.bms", &body);
        let pms = load_at("legacy.pms", &body);
        assert_eq!(times(&pms), times(&plain));
    }

    #[test]
    fn atof_reads_the_leading_number_like_c() {
        assert_eq!(super::atof(" 150.5abc"), 150.5);
        assert_eq!(super::atof("-2e2"), -200.0);
        assert_eq!(super::atof("1e"), 1.0);
        assert_eq!(super::atof(".5"), 0.5);
        assert_eq!(super::atof("x"), 0.0);
    }

    /// The note times of KEY1 (in order) and the times of the event of `field` of the chart.
    fn note_times(chart: &PlayableChart) -> Vec<i64> {
        let mut times: Vec<i64> = chart
            .lane_notes
            .iter()
            .flatten()
            .filter(|note| note.kind == NoteKind::Tap)
            .map(|note| note.time.0 / 1000)
            .collect();
        times.sort();
        times
    }

    /// O6-B4a: an object in measure 0 shifts LR2's origin by one measure: the notes of measures 2
    /// and 3 are at 6000 and 8000 ms. A `#SPEED` event half way through measure 2, where LR2 has
    /// no object, is at 7000 ms (BMZ's own clock gave 5000).
    #[test]
    fn o6_b4a_an_event_without_an_object_takes_the_shifted_clock() {
        let text =
            "#BPM 120\n#WAV01 k.wav\n#SPEED01 2.0\n#00031:01\n#002SP:0001\n#00211:01\n#00311:01\n";
        let chart = load_at("legacy.bms", text);
        assert_eq!(note_times(&chart), vec![6_000, 8_000]);
        let times: Vec<i64> = chart.speed_events.iter().map(|event| event.time.0 / 1000).collect();
        assert_eq!(times, vec![7_000]);
    }

    /// O6-B4b: the other event kinds half way through measure 2 are at 7000 ms too.
    #[test]
    fn o6_b4b_the_other_events_take_the_shifted_clock() {
        let times = |chart: &PlayableChart| -> Vec<Vec<i64>> {
            let ms = |times: Vec<TimeUs>| times.into_iter().map(|t| t.0 / 1000).collect::<Vec<_>>();
            vec![
                ms(chart.bga_opacity_events.iter().map(|e| e.time).collect()),
                ms(chart.bga_argb_events.iter().map(|e| e.time).collect()),
                ms(chart.bga_keybound_events.iter().map(|e| e.time).collect()),
                ms(chart.scroll_events.iter().map(|e| e.time).collect()),
            ]
        };
        let head = "#BPM 120\n#WAV01 k.wav\n#00031:01\n#00211:01\n#00311:01\n";
        for (extra, index) in [
            ("#BMP01 a.bmp\n#ARGB01 255,255,255,255\n#002A1:0001\n", 1),
            ("#BMP01 a.bmp\n#SWBGA01 100:0:11:0:255,0,0,0 0101\n#002A5:0001\n", 2),
            ("#BMP01 a.bmp\n#0020B:0001\n", 0),
            ("#SCROLL01 1.5\n#002SC:0001\n", 3),
        ] {
            let chart = load_at("legacy.bms", &format!("{head}{extra}"));
            // The `00` before it is an event too, at the start of the measure (6000 ms).
            assert_eq!(times(&chart)[index].last(), Some(&7_000), "{extra} {:?}", times(&chart));
        }
    }

    /// O6-B4c: without the object in measure 0 the origin is not shifted: the same event is at
    /// 5000 ms as before.
    #[test]
    fn o6_b4c_an_unshifted_chart_keeps_the_event_time() {
        let text = "#BPM 120\n#WAV01 k.wav\n#SPEED01 2.0\n#002SP:0001\n#00211:01\n#00311:01\n";
        let chart = load_at("legacy.bms", text);
        assert_eq!(note_times(&chart), vec![4_000, 6_000]);
        let times: Vec<i64> = chart.speed_events.iter().map(|event| event.time.0 / 1000).collect();
        assert_eq!(times, vec![5_000]);
    }

    /// O6-B4d: a BPM reversal where LR2 has no object (half way through measure 2, the clock
    /// shifted by an object in measure 0) is at the time of a note placed at that position.
    #[test]
    fn o6_b4d_a_bpm_reversal_takes_the_clock_of_a_note_at_its_position() {
        let body = |notes: &str| {
            format!(
                "#BPM 120\n#BPM01 60\n#BPM02 -60\n#WAV01 k.wav\n#00031:01\n#00208:0002\n{notes}"
            )
        };
        let chart = load_at("legacy.bms", &body("#00211:0001\n"));
        let reversal: Vec<i64> = chart
            .timing_events
            .iter()
            .filter(|event| event.kind.is_bpm_reflection())
            .map(|event| event.time.0)
            .collect();
        let note = load_at("legacy.bms", &body("#00211:0001\n#00212:0001\n"));
        let at_position: Vec<i64> = note
            .lane_notes
            .iter()
            .flatten()
            .filter(|n| n.kind == NoteKind::Tap && n.lane == Lane::Key2)
            .map(|n| n.time.0)
            .collect();
        assert_eq!(reversal.len(), 1, "{reversal:?}");
        assert_eq!(at_position.len(), 1);
        assert_eq!(reversal[0], at_position[0]);
    }

    /// O6-B4e: an event at the position of a note has the note's time.
    #[test]
    fn o6_b4e_an_event_at_a_notes_position_has_the_notes_time() {
        let text = "#BPM 120\n#WAV01 k.wav\n#SPEED01 2.0\n#00031:01\n#002SP:01\n#00211:01\n";
        let chart = load_at("legacy.bms", text);
        assert_eq!(note_times(&chart), vec![6_000]);
        let times: Vec<i64> = chart.speed_events.iter().map(|event| event.time.0 / 1000).collect();
        assert_eq!(times, vec![6_000]);
    }
}
