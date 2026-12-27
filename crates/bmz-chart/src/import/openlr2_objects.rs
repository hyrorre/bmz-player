//! OpenLR2's BMS object pipeline (`ParseBmsFile` in LR2_bmsload.cpp), used only
//! by LR2. LR2 reads the chart text again and repeats LR2's steps so that
//! note times, long notes and the note count come out bit for bit the same:
//!
//! 1. Lines are read as `fgets` with a 102,400-byte buffer does, and every
//!    non-zero object of every channel becomes one entry of `bmsobj`, in file
//!    order. Values use LR2's base conversion: a character outside the base
//!    counts as 0 instead of making the object invalid. One measure-length
//!    entry per measure 0..1000 and the "sound only" BGA entry are appended.
//! 2. `bmsobj` is sorted with the UCRT `qsort` and `CMP_NotesByBmsTiming`.
//!    The comparator truncates position differences to 1/100000 measure, so it
//!    is not a consistent order; the result depends on the sort algorithm,
//!    which is ported exactly ([`ucrt_qsort`]).
//! 3. The real-time loop walks that order: positions can step backwards, and
//!    every step is added to the running double-precision time. LN channel
//!    pairs and `#LNOBJ` ends share one pending slot per key (`intArr2`).
//! 4. `bmsobj` is sorted again with `CMP_NotesByRealTiming`, which truncates
//!    the difference to whole milliseconds.
//! 5. Per lane (`intArr`), an object inside the previous LN, up to and
//!    including its end, is dropped; a second object at the same time is
//!    dropped unless it starts an LN, which then replaces the earlier one.
//!    Mines take part but are not counted as notes. Dropped objects play no
//!    sound, as in LR2.
//! 6. The placement ([`super::openlr2_placement`]) puts every kept object on
//!    its lane. With an S-RANDOM option it is the loop of `ParseBmsFile` that
//!    draws a lane for each object in real-time order; without one the lanes
//!    stay as written.
use std::collections::HashMap;

use bmz_core::ids::{NoteId, SoundId};
use bmz_core::lane::{KeyMode, Lane};
use bmz_core::time::{ChartTick, TimeUs};

use super::intermediate::{IntermediateChart, IntermediateObject, IntermediateObjectKind};
use super::normalize::object_to_tick;
use super::openlr2_placement::{Placed, PlacedObject};
use crate::model::{LongNoteMode, LongNotePair, LongNoteStyle, NoteEvent, NoteKind, PlayableChart};

/// `fgets(buf, 102400, file)` stores at most 102,399 characters per call.
const FGETS_LIMIT: usize = 102_399;
const MEASURE_OBJECTS: u32 = 1000;

/// Where a `bmsobj` entry came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    /// The measure-length entry LR2 adds for every measure.
    Measure(u32),
    /// An object of a channel line.
    Data,
    /// The BGA base LR2 adds when a chart has no BGA (`soundonly`).
    SoundOnly,
}

/// Where an object is written in the source: the measure and the reduced position inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SourcePos {
    pub measure: u32,
    pub num: u32,
    pub den: u32,
}

impl SourcePos {
    /// The `index`-th of `divisions` objects of a measure, reduced as the conditional programs'
    /// position keys are.
    pub(crate) fn new(measure: u32, index: u32, divisions: u32) -> Self {
        let (mut a, mut b) = (index, divisions);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let gcd = a.max(1);
        Self { measure, num: index / gcd, den: divisions / gcd }
    }
}

/// What a note of the rebuilt lanes is made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Lr2NoteKeyKind {
    /// A single note, a mine or the start of a long note.
    Start,
    /// The end of a long note: the object that closes it.
    End,
    /// The end of a long note that has no closing object, which plays at the start's own place.
    Synthetic,
    /// A PMS keysound without a judgement.
    Invisible,
}

/// The key of a note OpenLR2 builds from an object of the chart text. The same key is the same
/// note in every chart text made of the same lines (the branches of a dynamic `#CONDITIONAL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Lr2NoteKey {
    /// OpenLR2's lane, 0..20.
    pub lane: u8,
    pub mine: bool,
    pub pos: SourcePos,
    pub kind: Lr2NoteKeyKind,
}

/// Gives the notes of the rebuilt lanes their IDs.
pub(crate) trait NoteIds {
    /// The ID of a note OpenLR2 builds.
    fn lr2(&mut self, key: Lr2NoteKey) -> NoteId;
    /// The ID of a note kept from BMZ's own load.
    fn kept(&mut self, note: &NoteEvent) -> NoteId;
}

/// A chart text read alone: the IDs follow OpenLR2's order from 0, and the kept notes come after.
#[derive(Default)]
pub(crate) struct SequentialIds(u32);

impl SequentialIds {
    fn next(&mut self) -> NoteId {
        let id = NoteId(self.0);
        self.0 += 1;
        id
    }
}

impl NoteIds for SequentialIds {
    fn lr2(&mut self, _key: Lr2NoteKey) -> NoteId {
        self.next()
    }
    fn kept(&mut self, _note: &NoteEvent) -> NoteId {
        self.next()
    }
}

/// The IDs of a conditional program: a note has the ID its key has in the program's table, in
/// every branch, and a kept note keeps the ID the program gave it.
pub(crate) struct KeyedIds<'a> {
    table: &'a std::collections::BTreeMap<Lr2NoteKey, u32>,
    used: std::collections::HashSet<u32>,
    extra: u32,
}

impl<'a> KeyedIds<'a> {
    pub(crate) fn new(
        table: &'a std::collections::BTreeMap<Lr2NoteKey, u32>,
        first_extra: u32,
    ) -> Self {
        Self { table, used: std::collections::HashSet::new(), extra: first_extra }
    }
}

impl NoteIds for KeyedIds<'_> {
    fn lr2(&mut self, key: Lr2NoteKey) -> NoteId {
        // A second note of one chart with the same key (or a key the table does not know) gets
        // an ID of its own after the table's, so no ID is used twice.
        if let Some(&id) = self.table.get(&key)
            && self.used.insert(id)
        {
            return NoteId(id);
        }
        let id = self.extra;
        self.extra += 1;
        self.used.insert(id);
        NoteId(id)
    }
    fn kept(&mut self, note: &NoteEvent) -> NoteId {
        note.id
    }
}

/// One `NoteStruct` of `bmsobj`.
#[derive(Clone, Copy, Debug)]
pub(super) struct LrObject {
    /// Where the object is written; `None` for the entries LR2 adds.
    pub source: Option<SourcePos>,
    /// The converted channel as it was read, before the real-time loop changes `op`.
    pub source_op: i32,
    /// Where the object that closes the long note this one starts is written.
    pub ln_end_source: Option<SourcePos>,
    /// `bmsTiming` before the real-time loop.
    pub position: f64,
    /// Converted LR2 channel; changed by the loop as in LR2.
    pub op: i32,
    pub val: f64,
    pub origin: Origin,
    /// BMZ tick of the object, when it maps to one.
    pub tick: Option<u64>,
    /// The fraction of `tick` in `IMPORT_TICK_SCALE` units.
    pub sub_tick: u32,
    /// bms-rs object id index of the token, used to find the `#WAV` definition.
    pub wav_key: Option<u16>,
    pub realtime: f64,
    pub realtime_ln: f64,
    pub ln_end_tick: Option<u64>,
    pub ln_end_sub_tick: u32,
    pub mine: f64,
    pub lnobj_end: bool,
    /// The kind a `#CNOBJ` / `#HCNOBJ` / `#HLNOBJ` end gives the pair that
    /// starts here. `None` for every other pair.
    pub end_mode: Option<LongNoteMode>,
    /// The STOP time a `#xxx09` object adds, in ms: 0 when a later STOP at the
    /// same position replaces it, as LR2 keeps only the last one.
    pub stop_ms: f64,
    /// The BPM a `#xxx03` / `#xxx08` object sets.
    pub bpm: f64,
    /// The object's place in the real-time loop. LR2 builds its BPM timeline
    /// in this order, before the real-time sort can swap objects at one time.
    pub clock_order: usize,
}

/// `bmsobj` after the real-time loop and the second sort.
pub(crate) struct Loaded {
    pub(super) objects: Vec<LrObject>,
    /// Whether this branch actually read a DSC directive.
    pub(super) dsc: bool,
    /// LR2 moved every object one measure later for a note at position 0.
    pub(crate) origin_shift: bool,
    /// LR2's clock between its objects, to time a place no object is at.
    clock: Vec<ClockSegment>,
}

/// The clock LR2's real-time loop runs from `start` (a position, in measures,
/// after the origin shift) up to the next object position.
#[derive(Clone, Copy, Debug)]
struct ClockSegment {
    start: f64,
    start_ms: f64,
    bpm: f64,
    measure_length: f64,
    /// The STOP the loop adds on leaving `start`.
    stop_ms: f64,
}

impl Loaded {
    /// LR2's time in ms of a BMZ tick (`tick` and the fraction `sub_tick`,
    /// as a note stores them), by the BPM, STOP and measure lengths of this
    /// chart, whether or not an LR2 object is there. `None` beyond the
    /// measures LR2 reads.
    pub(super) fn time_ms_at(
        &self,
        source: &IntermediateChart,
        tick: u64,
        sub_tick: u32,
    ) -> Option<f64> {
        let scale = crate::timing::IMPORT_TICK_SCALE;
        let precise = tick.checked_mul(scale)?.checked_add(u64::from(sub_tick))?;
        let measure = source
            .measures
            .iter()
            .take(MEASURE_OBJECTS as usize)
            .rev()
            .find(|m| m.start_tick.0 <= precise)?;
        if measure.tick_len == 0 {
            return None;
        }
        let fraction = (precise - measure.start_tick.0) as f64 / measure.tick_len as f64;
        let shift = if self.origin_shift { 1.0 } else { 0.0 };
        self.time_ms_at_position(f64::from(measure.index) + fraction + shift)
    }

    /// LR2's time in ms of a position in measures (a measure plus a fraction) after the origin
    /// shift. At a position an object is at, the time is that object's, before a STOP it starts.
    pub(crate) fn time_ms_at_position(&self, position: f64) -> Option<f64> {
        let segment = self.clock.iter().rev().find(|segment| segment.start <= position)?;
        if position == segment.start {
            return Some(segment.start_ms);
        }
        let run =
            240.0 / segment.bpm * segment.measure_length * (position - segment.start) * 1000.0;
        Some(segment.start_ms + run + segment.stop_ms)
    }

    /// The keys of every note the objects of the text can make: each object of a note channel as
    /// a note, as the end of a long note, and as the end of a long note without a closing object.
    /// Chart texts made of some of the lines have notes whose keys are among these.
    pub(crate) fn note_keys(&self, nine_keys: bool) -> Vec<Lr2NoteKey> {
        let mut keys = Vec::new();
        for o in self.objects.iter().filter(|o| matches!(o.origin, Origin::Data)) {
            let Some(pos) = o.source else { continue };
            let (lane, mine) = match o.source_op {
                10..=29 => (o.source_op - 10, false),
                30..=39 if nine_keys => {
                    keys.push(Lr2NoteKey {
                        lane: if o.source_op == 30 { 9 } else { (o.source_op - 30) as u8 },
                        mine: false,
                        pos,
                        kind: Lr2NoteKeyKind::Invisible,
                    });
                    continue;
                }
                50..=69 => (o.source_op - 50, false),
                130..=148 => (o.source_op - 130, true),
                _ => continue,
            };
            let lane = if nine_keys && lane == 0 { 9 } else { lane as u8 };
            for (kind, mine) in [
                (Lr2NoteKeyKind::Start, mine),
                (Lr2NoteKeyKind::End, false),
                (Lr2NoteKeyKind::Synthetic, mine),
            ] {
                keys.push(Lr2NoteKey { lane, mine, pos, kind });
            }
        }
        keys
    }
}

/// `Base36ToInt` / `Base62ToInt`: characters outside the base count as 0.
fn lr2_base(ch1: u8, ch2: u8, base62: bool) -> i32 {
    let digit = |c: u8| -> i32 {
        match c {
            b'a'..=b'z' if base62 => i32::from(c - b'a') + 36,
            b'a'..=b'z' => i32::from(c - b'a') + 10,
            b'1'..=b'9' => i32::from(c - b'0'),
            b'A'..=b'Z' => i32::from(c - b'A') + 10,
            _ => 0,
        }
    };
    digit(ch1) * if base62 { 62 } else { 36 } + digit(ch2)
}

/// `HEXcharToInt`: characters outside hexadecimal count as 0.
fn lr2_hex(ch1: u8, ch2: u8) -> i32 {
    let digit = |c: u8| -> i32 {
        match c {
            b'a'..=b'f' => i32::from(c - b'a') + 10,
            b'1'..=b'9' => i32::from(c - b'0'),
            b'A'..=b'F' => i32::from(c - b'A') + 10,
            _ => 0,
        }
    };
    (digit(ch1) << 4) + digit(ch2)
}

/// `channelConvert`.
pub(super) fn channel_convert(channel: i32, dsc: bool, pms: bool) -> i32 {
    // Within each block of ten: x0 and x7 are dropped (x7 is a PMS key), x6
    // is the scratch, x8/x9 are keys 6/7. DSC and PMS remap further.
    let block = channel / 10 * 10;
    let note_block = matches!(block, 10 | 20 | 30 | 40 | 50 | 60 | 130 | 140);
    if !note_block {
        return if channel == 0 { -1 } else { channel };
    }
    let p1 = matches!(block, 10 | 30 | 50 | 130);
    let unit = channel - block;
    match (p1, unit) {
        (_, 0) => -1,
        (true, 1..=5) if dsc && block != 130 => channel + 1,
        (true, 1..=5) => channel,
        (true, 6) if dsc => block + 1,
        (true, 6) if pms => block + 8,
        (true, 6) => block,
        (true, 7) if pms => block + 9,
        (true, 7) => -1,
        (true, 8) if dsc => block + 7,
        (true, 8) => block + 6,
        (true, 9) if dsc => block + 8,
        (true, 9) => block + 7,
        (false, 1) => channel,
        (false, 2..=5) if pms => block - 10 + unit + 4,
        (false, 2..=5) => channel,
        (false, 6) if dsc => block - 10 + 9,
        (false, 6) => block,
        (false, 7) => -1,
        (false, 8) => block + 6,
        (false, 9) => block + 7,
        _ => channel,
    }
}

/// The C `atof` used for measure lengths.
fn atof(text: &[u8]) -> f64 {
    super::openlr2::atof(std::str::from_utf8(text).unwrap_or(""))
}

/// The UCRT `qsort` (ucrt/stdlib/qsort.cpp), step for step, so that an
/// inconsistent comparator gives the same order as in OpenLR2.
pub(super) fn ucrt_qsort<T>(v: &mut [T], mut cmp: impl FnMut(&T, &T) -> i32) {
    if v.len() < 2 {
        return;
    }
    let mut c = |v: &[T], a: isize, b: isize| cmp(&v[a as usize], &v[b as usize]);
    let swap = |v: &mut [T], a: isize, b: isize| v.swap(a as usize, b as usize);
    let mut stack: Vec<(isize, isize)> = Vec::new();
    let mut lo: isize = 0;
    let mut hi: isize = v.len() as isize - 1;
    loop {
        let size = hi - lo + 1;
        let mut next = None;
        if size <= 8 {
            let mut h = hi;
            while h > lo {
                let mut max = lo;
                for p in lo + 1..=h {
                    if c(v, p, max) > 0 {
                        max = p;
                    }
                }
                swap(v, max, h);
                h -= 1;
            }
        } else {
            let mut mid = lo + size / 2;
            if c(v, lo, mid) > 0 {
                swap(v, lo, mid);
            }
            if c(v, lo, hi) > 0 {
                swap(v, lo, hi);
            }
            if c(v, mid, hi) > 0 {
                swap(v, mid, hi);
            }
            let mut loguy = lo;
            let mut higuy = hi;
            loop {
                if mid > loguy {
                    loop {
                        loguy += 1;
                        if !(loguy < mid && c(v, loguy, mid) <= 0) {
                            break;
                        }
                    }
                }
                if mid <= loguy {
                    loop {
                        loguy += 1;
                        if !(loguy <= hi && c(v, loguy, mid) <= 0) {
                            break;
                        }
                    }
                }
                loop {
                    higuy -= 1;
                    if !(higuy > mid && c(v, higuy, mid) > 0) {
                        break;
                    }
                }
                if higuy < loguy {
                    break;
                }
                swap(v, loguy, higuy);
                if mid == higuy {
                    mid = loguy;
                }
            }
            higuy += 1;
            if mid < higuy {
                loop {
                    higuy -= 1;
                    if !(higuy > mid && c(v, higuy, mid) == 0) {
                        break;
                    }
                }
            }
            if mid >= higuy {
                loop {
                    higuy -= 1;
                    if !(higuy > lo && c(v, higuy, mid) == 0) {
                        break;
                    }
                }
            }
            if higuy - lo >= hi - loguy {
                if lo < higuy {
                    stack.push((lo, higuy));
                }
                if loguy < hi {
                    next = Some((loguy, hi));
                }
            } else {
                if loguy < hi {
                    stack.push((loguy, hi));
                }
                if lo < higuy {
                    next = Some((lo, higuy));
                }
            }
        }
        match next.or_else(|| stack.pop()) {
            Some((l, h)) => (lo, hi) = (l, h),
            None => return,
        }
    }
}

/// The implicit `double` to `int` conversion of a comparator's return value, as
/// x64 `cvttsd2si` does it: truncation toward zero, and `INT_MIN` for NaN or
/// a value outside the `int` range. Rust's `as i32` saturates instead, which
/// turns a difference above `INT_MAX` (a chart whose last measure is over 24
/// days in) from "n1 sorts first" into "n1 sorts last".
fn c_double_to_int(value: f64) -> i32 {
    if value.is_nan() || value >= 2_147_483_648.0 || value <= -2_147_483_649.0 {
        i32::MIN
    } else {
        value as i32
    }
}

/// `CMP_NotesByBmsTiming`.
fn cmp_bms_timing(n1: &LrObject, n2: &LrObject) -> i32 {
    let (a, b) = (n1.position, n2.position);
    if a >= 0.0 && b < 0.0 {
        return -1;
    }
    if a < 0.0 && b < 0.0 {
        return 0;
    }
    if a < 0.0 && b >= 0.0 {
        return 1;
    }
    if b == a {
        return n1.op - n2.op;
    }
    c_double_to_int(a * 100000.0 - b * 100000.0)
}

/// `CMP_NotesByRealTiming`.
fn cmp_real_timing(n1: &LrObject, n2: &LrObject) -> i32 {
    c_double_to_int(n1.realtime - n2.realtime)
}

/// The resolved chart text split as `fgets` reads it.
fn lr2_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().flat_map(|line| {
        // The newline counts toward the buffer; a longer line is read in
        // pieces, each handled as a line of its own.
        let pieces = if line.len() < FGETS_LIMIT || !line.is_ascii() {
            vec![line]
        } else {
            (0..line.len())
                .step_by(FGETS_LIMIT)
                .map(|s| &line[s..(s + FGETS_LIMIT).min(line.len())])
                .collect()
        };
        pieces.into_iter()
    })
}

/// Runs steps 1-4 on the resolved chart text. `pms` is whether the file is a `.pms`.
pub(super) fn load(text: &str, source: &IntermediateChart, pms: bool) -> Loaded {
    // `isPMS` and `is9key` of LR2: `isPMS` follows `is9key` after every data line, so a
    // `#FP/DSC` converts the lines after the next data line as PMS too.
    let mut measures = std::borrow::Cow::Borrowed(source.measures.as_slice());
    let mut is_9key = pms;
    let mut pms = pms;
    let mut objects = Vec::new();
    let mut measure_length = vec![1.0f64; 5000];
    let mut bpm_slots: HashMap<i32, f64> = HashMap::new();
    let mut stop_slots: HashMap<i32, f64> = HashMap::new();
    let mut now_bpm: Option<f64> = None;
    let mut lnobj = -1;
    let mut base62 = false;
    let mut dsc = false;
    let mut sound_only = true;
    for line in lr2_lines(text) {
        let org = line.trim_matches([' ', '\t', '\r', '\n']).as_bytes();
        if org.first() != Some(&b'#') {
            continue;
        }
        let upper = org.to_ascii_uppercase();
        let at = |i: usize| upper.get(i).copied().unwrap_or(0);
        let org_at = |i: usize| org.get(i).copied().unwrap_or(0);
        let rest =
            |from: usize| std::str::from_utf8(upper.get(from..).unwrap_or(&[])).unwrap_or("");
        if at(1).is_ascii_digit()
            && at(2).is_ascii_digit()
            && at(3).is_ascii_digit()
            && (at(5).is_ascii_digit() || (at(4) == b'S' && at(5) == b'C'))
        {
            let measure = u32::from(at(1) - b'0') * 100
                + u32::from(at(2) - b'0') * 10
                + u32::from(at(3) - b'0');
            let mut channel = if at(4) == b'S' && at(5) == b'C' {
                2888
            } else {
                i32::from(at(5) - b'0') + lr2_hex(b'0', at(4)) * 10
            };
            if channel == 4 || channel == 7 {
                sound_only = false;
            }
            channel = channel_convert(channel, dsc, pms);
            pms = is_9key;
            let divisions = (upper.len() as i64 - 7) / 2;
            if channel == 2 {
                let value = atof(upper.get(7..).unwrap_or(&[]));
                if value > 0.0 && measure <= 4999 {
                    measure_length[measure as usize] = value;
                }
                continue;
            }
            if channel != 3 && channel <= 0 {
                continue;
            }
            for index in 0..divisions.max(0) as usize {
                let ii = index * 2 + 7;
                let value = if channel == 3 {
                    lr2_hex(at(ii), at(ii + 1))
                } else {
                    lr2_base(org_at(ii), org_at(ii + 1), base62)
                };
                if value == 0 {
                    continue;
                }
                let object = IntermediateObject {
                    measure,
                    position_num: index as u32,
                    position_den: divisions as u32,
                    kind: IntermediateObjectKind::BarLine,
                };
                // The first import selects one PMS layout. A key only present in the
                // other layout may be the sole object in the final measures. Explicit
                // lengths already extend the import, so the missing tail has unit bars.
                if is_9key && measure as usize >= measures.len() {
                    let bars = measures.to_mut();
                    while bars.len() <= measure as usize {
                        let start =
                            bars.last().map_or(0, |m| m.start_tick.0.saturating_add(m.tick_len));
                        bars.push(super::intermediate::MeasureInfo {
                            index: bars.len() as u32,
                            length: 1.0,
                            length_ratio_num: 1,
                            length_ratio_den: 1,
                            start_tick: ChartTick(start),
                            tick_len: u64::from(crate::timing::TICKS_PER_MEASURE)
                                * crate::timing::IMPORT_TICK_SCALE,
                        });
                    }
                }
                let import_tick = ((measure as usize) < measures.len())
                    .then(|| object_to_tick(&object, &measures).ok())
                    .flatten();
                let scale = crate::timing::IMPORT_TICK_SCALE;
                let tick = import_tick.map(|t| t.0 / scale);
                let sub_tick = import_tick.map_or(0, |t| (t.0 % scale) as u32);
                // bms-rs indexes object ids in base 62 order, upper case unless #BASE 62.
                let token = [org_at(ii), org_at(ii + 1)];
                let key = if base62 { token } else { token.map(|b| b.to_ascii_uppercase()) };
                objects.push(LrObject {
                    source: Some(SourcePos::new(measure, index as u32, divisions as u32)),
                    source_op: channel,
                    ln_end_source: None,
                    position: f64::from(measure) + index as f64 / divisions as f64,
                    op: channel,
                    val: f64::from(value),
                    origin: Origin::Data,
                    tick,
                    sub_tick,
                    wav_key: super::openlr2::slot_key(&key, true),
                    realtime: -1.0,
                    realtime_ln: -1.0,
                    ln_end_tick: None,
                    ln_end_sub_tick: 0,
                    mine: 0.0,
                    lnobj_end: false,
                    end_mode: None,
                    stop_ms: 0.0,
                    bpm: 0.0,
                    clock_order: 0,
                });
            }
        } else if upper.starts_with(b"#BPM ") {
            now_bpm = Some(super::openlr2::atof(rest(5)));
        } else if upper.starts_with(b"#FP/DSC") {
            dsc = true;
            is_9key = true;
        } else if upper.starts_with(b"#LNOBJ ") {
            lnobj = lr2_base(org_at(7), org_at(8), base62);
        } else if upper.starts_with(b"#BASE 62") {
            base62 = true;
        } else if upper.starts_with(b"#BPM") {
            let key = lr2_base(org_at(4), org_at(5), base62);
            if (1..SINGLE_SLOTS).contains(&key) {
                bpm_slots.insert(key, super::openlr2::atof(rest(7)));
            }
        } else if upper.starts_with(b"#STOP") {
            let key = lr2_base(org_at(5), org_at(6), base62);
            let value = super::openlr2::atol(rest(8));
            if (1..SINGLE_SLOTS).contains(&key) && value > 0 {
                stop_slots.insert(key, f64::from(value));
            }
        }
    }
    if sound_only {
        objects.push(LrObject {
            source: None,
            source_op: 4,
            ln_end_source: None,
            position: 0.0,
            op: 4,
            val: 1295.0,
            origin: Origin::SoundOnly,
            tick: None,
            sub_tick: 0,
            wav_key: None,
            realtime: -1.0,
            realtime_ln: -1.0,
            ln_end_tick: None,
            ln_end_sub_tick: 0,
            mine: 0.0,
            lnobj_end: false,
            end_mode: None,
            stop_ms: 0.0,
            bpm: 0.0,
            clock_order: 0,
        });
    }
    for measure in 0..MEASURE_OBJECTS {
        objects.push(LrObject {
            source: None,
            source_op: 2,
            ln_end_source: None,
            position: f64::from(measure),
            op: 2,
            val: measure_length[measure as usize],
            origin: Origin::Measure(measure),
            tick: measures
                .get(measure as usize)
                .map(|m| m.start_tick.0 / crate::timing::IMPORT_TICK_SCALE),
            // The measure's own place in its tick: a short measure starts inside a tick.
            sub_tick: measures
                .get(measure as usize)
                .map_or(0, |m| (m.start_tick.0 % crate::timing::IMPORT_TICK_SCALE) as u32),
            wav_key: None,
            realtime: -1.0,
            realtime_ln: -1.0,
            ln_end_tick: None,
            ln_end_sub_tick: 0,
            mine: 0.0,
            lnobj_end: false,
            end_mode: None,
            stop_ms: 0.0,
            bpm: 0.0,
            clock_order: 0,
        });
    }

    // Step 2.
    ucrt_qsort(&mut objects, cmp_bms_timing);
    let mut origin_shift = false;
    for i in 0..objects.len() {
        if objects[i].position != 0.0 {
            break;
        }
        let op = objects[i].op;
        if (10..29).contains(&op) || (30..49).contains(&op) {
            for o in &mut objects {
                o.position += 1.0;
            }
            origin_shift = true;
            break;
        }
    }

    // Step 3. A chart without `#BPM` has nowBPM 0 in LR2 (infinite times);
    // BMZ keeps its import default instead.
    let mut now_bpm = now_bpm.filter(|b| *b != 0.0).unwrap_or(source.metadata.initial_bpm);
    let mut mea_length = measure_length[0];
    let mut stop_realtime = 0.0f64;
    let mut stop_val = 0.0f64;
    let mut prev = 0.0f64;
    let mut realtime = 0.0f64;
    let mut pending = [usize::MAX; 30];
    let mut stop_object = None;
    let mut clock = Vec::new();
    for i in 0..objects.len() {
        if objects[i].position != prev {
            if stop_realtime != 0.0 {
                stop_realtime = (stop_val / 192.0) * (240000.0 / now_bpm);
            }
            clock.push(ClockSegment {
                start: prev,
                start_ms: realtime,
                bpm: now_bpm,
                measure_length: mea_length,
                stop_ms: stop_realtime,
            });
            if let Some(stop) = stop_object.take() {
                let o: &mut LrObject = &mut objects[stop];
                o.stop_ms = stop_realtime;
            }
            let add = 240.0 / now_bpm * mea_length * (objects[i].position - prev) * 1000.0;
            realtime += add + stop_realtime;
            prev = objects[i].position;
            stop_realtime = 0.0;
        }
        objects[i].realtime = realtime;
        let op = objects[i].op;
        if (50..=69).contains(&op) {
            let slot = (op - 40) as usize;
            if pending[slot] == usize::MAX {
                objects[i].op -= 40;
                pending[slot] = i;
            } else {
                let start = pending[slot];
                objects[start].realtime_ln = realtime;
                objects[start].ln_end_tick = objects[i].tick;
                objects[start].ln_end_sub_tick = objects[i].sub_tick;
                objects[start].ln_end_source = objects[i].source;
                pending[slot] = usize::MAX;
            }
        } else if (lnobj != -1 || !source.typed_lnobj.is_empty()) && (10..=29).contains(&op) {
            let slot = op as usize;
            // BMZ's typed end objects: the kind the end names wins over `#LNOBJ`.
            let end_mode = objects[i].wav_key.and_then(|key| {
                source
                    .typed_lnobj
                    .iter()
                    .filter(|(marker, _)| *marker == key)
                    .map(|&(_, mode)| mode)
                    .max_by_key(|&mode| super::long_note::marker_priority(mode))
            });
            let is_end = end_mode.is_some() || (lnobj != -1 && objects[i].val == f64::from(lnobj));
            if !is_end || pending[slot] == usize::MAX {
                pending[slot] = i;
            } else {
                let start = pending[slot];
                objects[start].realtime_ln = realtime;
                objects[start].ln_end_tick = objects[i].tick;
                objects[start].ln_end_sub_tick = objects[i].sub_tick;
                objects[start].ln_end_source = objects[i].source;
                objects[start].lnobj_end = true;
                objects[start].end_mode = end_mode;
                pending[slot] = usize::MAX;
                objects[i].op += 40;
            }
        }
        if (130..149).contains(&objects[i].op) {
            objects[i].op -= 120;
            objects[i].mine = objects[i].val;
            objects[i].val = 0.0;
        }
        match objects[i].op {
            2 => mea_length = objects[i].val,
            3 if objects[i].val > 0.0 => {
                now_bpm = objects[i].val;
                objects[i].bpm = now_bpm;
            }
            8 => {
                now_bpm = bpm_slots.get(&(objects[i].val as i32)).copied().unwrap_or(-1.0).abs();
                objects[i].bpm = now_bpm;
            }
            9 => {
                stop_val = stop_slots.get(&(objects[i].val as i32)).copied().unwrap_or(-1.0);
                stop_realtime = stop_val / 192.0 * 240000.0 / now_bpm;
                stop_object = Some(i);
            }
            _ => {}
        }
    }

    // The open end after the last object.
    clock.push(ClockSegment {
        start: prev,
        start_ms: realtime,
        bpm: now_bpm,
        measure_length: mea_length,
        stop_ms: if stop_realtime != 0.0 { (stop_val / 192.0) * (240000.0 / now_bpm) } else { 0.0 },
    });

    for (order, object) in objects.iter_mut().enumerate() {
        object.clock_order = order;
    }
    // Step 4.
    ucrt_qsort(&mut objects, cmp_real_timing);
    Loaded { objects, dsc, origin_shift, clock }
}

/// `SINGLESLOTS`: slot keys 1..3844 are kept in either base.
const SINGLE_SLOTS: i32 = 3844;

/// PMS has just one set of keys (1..=9). Beat charts have P1 (0..=7) and P2 (10..=17).
fn lane_of(op: i32, nine_keys: bool) -> Option<Lane> {
    if nine_keys {
        return Lane::from_pms_key(u8::try_from(op - 10).ok()?);
    }
    match op - 10 {
        0 => Some(Lane::Scratch),
        lane @ 1..=7 => Some(Lane::ALL[lane as usize]),
        10 => Some(Lane::Scratch2),
        lane @ 11..=17 => Some(Lane::ALL[(lane - 11) as usize + Lane::Key8.index()]),
        _ => None,
    }
}

/// `endtime` from `ParseBmsFile`'s note placement loop, which becomes
/// `song_runtime`: the last BGM object, or 2 s after the last note object
/// (mines included), in the real-time order. A single object has
/// `realTiming_ln == -1`, so while `endtime` is below 1999 ms it is raised to
/// 1999 instead of to the object's time + 2000.
fn song_runtime(objects: &[LrObject]) -> f64 {
    let mut endtime = 0.0f64;
    for o in objects {
        if (10..=29).contains(&o.op) {
            if o.realtime_ln + 2000.0 > endtime {
                endtime = o.realtime_ln + 2000.0;
            } else if o.realtime + 2000.0 > endtime {
                endtime = o.realtime + 2000.0;
            }
        } else if o.op == 1 && o.realtime > endtime {
            endtime = o.realtime;
        }
    }
    endtime
}

/// Notes the rebuild keeps from BMZ: invisible notes, and the POTION, FREE ZONE
/// end and dummy notes of BMZ's extension, which LR2 does not read and LR2
/// plays as without LR2.
fn kept_from_bmz(kind: NoteKind) -> bool {
    matches!(kind, NoteKind::Invisible | NoteKind::Potion | NoteKind::FreeZoneEnd)
        || kind.is_dummy()
}

/// Whether the chart has BMZ's extension notes (POTION, FREE ZONE, dummy notes), which
/// are not in OpenLR2's object list and stay on the lane they are written on.
pub(super) fn has_bmz_extension_notes(chart: &PlayableChart, nine_keys: bool) -> bool {
    // A scratch zone inferred before the DSC scan is discarded by rebuild().
    (!nine_keys && !chart.metadata.free_zones.is_empty())
        || chart.lane_notes.iter().flatten().any(|n| {
            kept_from_bmz(n.kind)
                && n.kind != NoteKind::Invisible
                && !(nine_keys && n.kind == NoteKind::FreeZoneEnd)
        })
}

/// Step 5: rebuilds `lane_notes` / `long_notes` / `total_notes` from the
/// loaded objects. `shift_ticks` is the origin measure BMZ inserts for the
/// origin shift. Notes LR2 has no channel for are kept as imported (see
/// [`kept_from_bmz`]).
pub(super) fn rebuild(
    chart: &mut PlayableChart,
    source: &IntermediateChart,
    loaded: &Loaded,
    shift_ticks: u64,
    placed: &Placed,
    ids: &mut dyn NoteIds,
) {
    let objects = &loaded.objects;
    let floor_us = |ms: f64| TimeUs((ms * 1000.0).floor() as i64);
    let sound_of: HashMap<u16, SoundId> = source
        .resources
        .wavs
        .iter()
        .enumerate()
        .map(|(index, wav)| (wav.key, SoundId(index as u32)))
        .collect();
    // The rebuilt notes take their IDs from `ids`: for a chart text read alone 0.. in LR2's
    // order, so adding a BMZ extension never moves them, and the notes kept from BMZ follow (see
    // below); for a conditional program the ID of the note's key. `placed` has decided which
    // objects stay and on which lane.
    // BMZ's loader moves the lanes of a `#4K` / `#6K` / `#8K` chart's standard notes (invisible notes
    // included); OpenLR2 does not read the declaration. The invisible notes go back to the lane they
    // were declared on, like the rebuilt notes, by the record the loader left (when two lanes
    // fold into one, the object that comes first in the source decides). The extension notes
    // (POTION, dummy notes, FREE ZONE) are not moved by the loader, so they stay.
    let key_mode = source.metadata.key_mode;
    let nine_keys = chart.source_key_mode().raw() == KeyMode::K9;
    if nine_keys {
        // The ordinary BMS import can interpret channel 17 as a scratch zone before
        // #FP/DSC is known. There are no scratch lanes on the nine-key chart.
        chart.metadata.free_zones.clear();
    }
    let scale = crate::timing::IMPORT_TICK_SCALE;
    let mut declared_lanes: HashMap<(Lane, u64, u32), Lane> = HashMap::new();
    for record in &source.qwilight_invisible_sources {
        let object = IntermediateObject {
            measure: record.measure,
            position_num: record.position_num,
            position_den: record.position_den,
            kind: IntermediateObjectKind::BarLine,
        };
        if let Ok(tick) = object_to_tick(&object, &source.measures) {
            declared_lanes
                .entry((record.moved, tick.0 / scale, (tick.0 % scale) as u32))
                .or_insert(record.declared);
        }
    }
    let mut kept: [Vec<NoteEvent>; bmz_core::lane::LANE_COUNT] =
        std::array::from_fn(|_| Vec::new());
    for note in chart.lane_notes.iter().flatten().filter(|n| kept_from_bmz(n.kind)) {
        if nine_keys && (note.kind == NoteKind::Invisible || !matches!(note.lane.index(), 1..=9)) {
            continue;
        }
        let mut note = note.clone();
        if note.kind == NoteKind::Invisible {
            let key = (note.lane, note.tick.0.saturating_sub(shift_ticks), note.sub_tick);
            if let Some(&declared) = declared_lanes.get(&key) {
                note.lane = declared;
            }
        }
        kept[note.lane.index()].push(note);
    }
    // The pairs of kept long notes (dummy LNs), already in OpenLR2's time.
    let kept_ids: std::collections::HashSet<NoteId> = kept.iter().flatten().map(|n| n.id).collect();
    let mut kept_pairs: Vec<_> = chart
        .long_notes
        .iter()
        .filter(|p| kept_ids.contains(&p.start_note_id) && kept_ids.contains(&p.end_note_id))
        .cloned()
        .collect();
    // The kind BMZ's loader decided for each long note, by lane and start tick.
    // BMZ's lane is the one `#4K` / `#6K` / `#8K` moved the note to, so the lookup moves the same way.
    let bmz_modes: HashMap<(Lane, u64, u32), Option<LongNoteMode>> = chart
        .long_notes
        .iter()
        .filter(|p| !nine_keys && !kept_ids.contains(&p.start_note_id))
        .map(|p| ((p.lane, p.start_tick.0, p.start_sub_tick), p.mode))
        .collect();
    let mut lane_notes: [Vec<NoteEvent>; bmz_core::lane::LANE_COUNT] =
        std::array::from_fn(|_| Vec::new());
    let mut long_notes = Vec::new();
    let mut exact_ms = HashMap::new();
    let note_count = placed.note_count;
    for (lane_index, kept_objects) in placed.lanes.iter().enumerate() {
        let Some(lane) = lane_of(lane_index as i32 + 10, nine_keys) else {
            continue;
        };
        for &PlacedObject { index, source_op } in kept_objects {
            let o = objects[index];
            // An object BMZ has no tick for (beyond its measures) still counts.
            let Some(tick) = o.tick else {
                continue;
            };
            // ProcNoteOnTiming takes any object with realTiming < realTiming_ln
            // as a long note. A single object has realTiming_ln == -1, so one
            // before -1 ms (after a negative STOP) is a long note ending there,
            // even a mine.
            let long = o.realtime < o.realtime_ln;
            let mine = o.mine > 0.0 && !long;
            let tick = ChartTick(tick.saturating_add(shift_ticks));
            let time = floor_us(o.realtime);
            let sound = if mine { None } else { o.wav_key.and_then(|k| sound_of.get(&k).copied()) };
            let source_pos = o.source.unwrap_or(SourcePos { measure: 0, num: 0, den: 1 });
            let start_id = ids.lr2(Lr2NoteKey {
                lane: lane_index as u8,
                mine: o.mine > 0.0,
                pos: source_pos,
                kind: Lr2NoteKeyKind::Start,
            });
            exact_ms.insert(start_id, o.realtime);
            // An unpaired LN start has realTiming_ln == -1 and plays as a single note.
            if long {
                let end_id = ids.lr2(match o.ln_end_source {
                    Some(pos) => Lr2NoteKey {
                        lane: lane_index as u8,
                        mine: false,
                        pos,
                        kind: Lr2NoteKeyKind::End,
                    },
                    None => Lr2NoteKey {
                        lane: lane_index as u8,
                        mine: o.mine > 0.0,
                        pos: source_pos,
                        kind: Lr2NoteKeyKind::Synthetic,
                    },
                });
                let (end_tick, end_sub_tick) = match o.ln_end_tick {
                    Some(raw) => (ChartTick(raw.saturating_add(shift_ticks)), o.ln_end_sub_tick),
                    None => (tick, o.sub_tick),
                };
                let end_time = floor_us(o.realtime_ln);
                lane_notes[lane.index()].push(NoteEvent {
                    id: start_id,
                    lane,
                    kind: NoteKind::LongStart,
                    tick,
                    sub_tick: o.sub_tick,
                    time,
                    sound,
                    layered_sounds: Vec::new(),
                    damage: None,
                });
                lane_notes[lane.index()].push(NoteEvent {
                    id: end_id,
                    lane,
                    kind: NoteKind::LongEnd,
                    tick: end_tick,
                    sub_tick: end_sub_tick,
                    time: end_time,
                    sound: None,
                    layered_sounds: Vec::new(),
                    damage: None,
                });
                long_notes.push(LongNotePair {
                    lane,
                    style: if o.lnobj_end {
                        LongNoteStyle::LnObj
                    } else {
                        LongNoteStyle::ChannelPair
                    },
                    // A typed end names its kind; otherwise BMZ's reading of the
                    // same pair decides, and none leaves the kind undefined.
                    mode: o.end_mode.or_else(|| {
                        // In PMS and DSC the original lane may identify a different
                        // simultaneous pair. The converted end and #LNMODE are authoritative.
                        if nine_keys {
                            return source
                                .metadata
                                .long_note_mode_defined
                                .then_some(source.metadata.long_note_mode);
                        }
                        // The lane the object is written on, not the one S-RANDOM gave it.
                        let written = lane_of(source_op, nine_keys).unwrap_or(lane);
                        let bmz_lane = super::bms_rs_adapter::qwilight_lane(key_mode, written);
                        bmz_modes.get(&(bmz_lane, tick.0, o.sub_tick)).copied().flatten()
                    }),
                    start_note_id: start_id,
                    end_note_id: end_id,
                    start_tick: tick,
                    start_sub_tick: o.sub_tick,
                    end_tick,
                    end_sub_tick,
                    start_time: time,
                    end_time,
                    sound,
                });
            } else {
                lane_notes[lane.index()].push(NoteEvent {
                    id: start_id,
                    lane,
                    kind: if mine { NoteKind::Mine } else { NoteKind::Tap },
                    tick,
                    sub_tick: o.sub_tick,
                    time,
                    sound,
                    layered_sounds: Vec::new(),
                    damage: mine.then_some(o.mine),
                });
            }
        }
    }
    // The notes kept from BMZ take the IDs after the rebuilt ones.
    let mut remap: HashMap<NoteId, NoteId> = HashMap::new();
    for note in kept.iter_mut().flatten() {
        let new = ids.kept(note);
        remap.insert(note.id, new);
        note.id = new;
    }
    let mapped = |old: NoteId| remap.get(&old).copied().unwrap_or(old);
    for pair in &mut kept_pairs {
        pair.start_note_id = mapped(pair.start_note_id);
        pair.end_note_id = mapped(pair.end_note_id);
    }
    if nine_keys {
        // A mixed PMS or DSC file can have hidden keysounds the first import discarded
        // or assigned to a different key. They do not participate in note placement.
        for o in objects.iter().filter(|o| (31..=39).contains(&o.op)) {
            let (Some(tick), Some(pos)) = (o.tick, o.source) else { continue };
            let key = (o.op - 30) as u8;
            let Some(lane) = Lane::from_pms_key(key) else { continue };
            let id = ids.lr2(Lr2NoteKey {
                lane: key,
                mine: false,
                pos,
                kind: Lr2NoteKeyKind::Invisible,
            });
            kept[lane.index()].push(NoteEvent {
                id,
                lane,
                kind: NoteKind::Invisible,
                tick: ChartTick(tick.saturating_add(shift_ticks)),
                sub_tick: o.sub_tick,
                time: floor_us(o.realtime),
                sound: o.wav_key.and_then(|k| sound_of.get(&k).copied()),
                layered_sounds: Vec::new(),
                damage: None,
            });
        }
    }
    // Keep LR2's lane order: the lane cursor judges objects in this order,
    // which after the truncating real-time sort can be up to a few ms out of
    // time order. The notes kept from BMZ are not judged by the cursor; they
    // go in by time.
    for (notes, kept) in lane_notes.iter_mut().zip(kept) {
        for note in kept {
            let at = notes.partition_point(|n| {
                (n.time, n.tick, n.sub_tick) <= (note.time, note.tick, note.sub_tick)
            });
            notes.insert(at, note);
        }
    }
    long_notes.extend(kept_pairs);
    long_notes.sort_by_key(|p| (p.start_time, p.lane.index()));
    chart.lane_notes = lane_notes;
    chart.long_notes = long_notes;
    chart.metadata.legacy_note_ms = Some(std::sync::Arc::new(exact_ms));
    chart.metadata.legacy_song_runtime_ms = Some(song_runtime(objects));
    // FREE ZONEs stay, with the rebuilt notes' IDs as their inner notes. The
    // kind of each long note and `long_note_mode` stay as BMZ decided them.
    // The inner heads are counted once each, as the plain loader counts them. Each FREE ZONE is one
    // scored note itself, which OpenLR2's object count does not contain.
    let mut inner_head_ids = std::collections::HashSet::new();
    let mut zone_count = 0i64;
    for zone in &mut chart.metadata.free_zones {
        zone.note_id = mapped(zone.note_id);
        let notes = &chart.lane_notes[zone.lane.index()];
        let mut inner: Vec<NoteId> = notes
            .iter()
            .filter(|n| {
                // The same range as the plain loader's: both ends are inside, by position in the
                // tick (`sub_tick`) too.
                matches!(n.kind, NoteKind::Tap | NoteKind::LongStart | NoteKind::LongEnd)
                    && (n.tick, n.sub_tick) >= (zone.start_tick, zone.start_sub_tick)
                    && (n.tick, n.sub_tick) <= (zone.end_tick, zone.end_sub_tick)
            })
            .map(|n| n.id)
            .collect();
        // Both ends of a touching LN are included, even when one end lies outside.
        for pair in chart.long_notes.iter().filter(|p| p.lane == zone.lane) {
            if inner.contains(&pair.start_note_id) || inner.contains(&pair.end_note_id) {
                inner.extend([pair.start_note_id, pair.end_note_id]);
            }
        }
        inner.sort_unstable_by_key(|id| id.0);
        inner.dedup();
        inner_head_ids.extend(
            notes
                .iter()
                .filter(|n| {
                    matches!(n.kind, NoteKind::Tap | NoteKind::LongStart) && inner.contains(&n.id)
                })
                .map(|n| n.id),
        );
        if notes.iter().any(|n| n.id == zone.note_id && n.kind == NoteKind::FreeZoneEnd) {
            zone_count += 1;
        }
        zone.inner_notes = inner;
    }
    chart.total_notes = (note_count - inner_head_ids.len() as i64 + zone_count).max(0) as u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ucrt_qsort_sorts_consistent_input() {
        let mut v: Vec<i32> = (0..200).map(|i| (i * 7919) % 211).collect();
        let mut expected = v.clone();
        expected.sort();
        ucrt_qsort(&mut v, |a, b| a - b);
        assert_eq!(v, expected);
    }

    #[test]
    fn lr2_base_counts_unknown_characters_as_zero() {
        assert_eq!(lr2_base(b'0', b'S', false), 28);
        assert_eq!(lr2_base(b'-', b'1', false), 1);
        assert_eq!(lr2_base(b'z', b'z', true), 61 * 62 + 61);
        assert_eq!(lr2_hex(b'G', b'1'), 1);
    }

    #[test]
    fn channel_convert_matches_lr2_table() {
        for (channel, plain, dsc, pms) in [
            (11, 11, 12, 11),
            (16, 10, 11, 18),
            (17, -1, -1, 19),
            (18, 16, 17, 16),
            (19, 17, 18, 17),
            (22, 22, 22, 16),
            (25, 25, 25, 19),
            (26, 20, 19, 20),
            (27, -1, -1, -1),
            (28, 26, 26, 26),
            (56, 50, 51, 58),
            (136, 130, 131, 138),
            (131, 131, 131, 131),
            (146, 140, 139, 140),
            (1, 1, 1, 1),
            (0, -1, -1, -1),
            (2888, 2888, 2888, 2888),
        ] {
            assert_eq!(channel_convert(channel, false, false), plain, "{channel}");
            assert_eq!(channel_convert(channel, true, false), dsc, "{channel} dsc");
            assert_eq!(channel_convert(channel, false, true), pms, "{channel} pms");
        }
    }
}
