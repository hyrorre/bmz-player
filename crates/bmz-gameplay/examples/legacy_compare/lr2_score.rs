//! The play result an OpenLR2 CustomIR module (such as Stellaverse) receives,
//! built from LR2 judgement events.
//!
//! OpenLR2 fills `IRScoreV1` from `PLAYERSTATUS` and a few play-scene tables
//! (`LR2_customir.cpp`). Their rules differ from BMZ's own score:
//!
//! - Early/late and FAST/SLOW are counted per branch of `ProcSinglenote` /
//!   `ProcLongnote` (`Scene04_Play.cpp`). PGREAT is never FAST/SLOW, a passed
//!   POOR is late and a combo break, an EMPTY POOR is early and not a note.
//!   A long note counts FAST/SLOW when its head is hit and is scored at its
//!   end with the head's early/late. The object after a BAD is judged by
//!   `ProcSinglenote` even when it is a long note, so it counts as a tap.
//! - All six gauges move on every judgement and mine (`ApplyJudgeNote`,
//!   `ApplyJudgeMine`); a play that ends with notes left zeroes all of them.
//! - The graphs keep 1000 samples over `song_runtime`, written on each poll
//!   (`LogGraphPlayData`) and filled to the end with the final state.
//! - The ghost is the judgement sequence in LR2's run-length format
//!   (`PLAYSCORE::EncodeGhostData`).
//!
//! The recorder sees the events in the order the engine applies them, so it
//! must be fed every event of an outcome, including the long-note head events
//! that do not affect the score.

use std::collections::HashMap;

use bmz_chart::model::{NoteKind, PlayableChart};
use bmz_core::{
    ids::NoteId,
    judge::{Judge, TimingSide},
    lane::{KeyMode, Lane},
};

use bmz_gameplay::{gauge::legacy_judge_damage, judge::model::JudgementEvent};

/// Number of graph samples.
pub const LR2_GRAPH_SAMPLES: usize = 1000;
/// OpenLR2 gauge indices.
pub const LR2_GAUGE_GROOVE: usize = 0;
pub const LR2_GAUGE_HARD: usize = 1;
#[expect(dead_code, reason = "the index list mirrors OpenLR2; no gauge here uses DEATH")]
pub const LR2_GAUGE_DEATH: usize = 2;
pub const LR2_GAUGE_EASY: usize = 3;
pub const LR2_GAUGE_PATTACK: usize = 4;
pub const LR2_GAUGE_GATTACK: usize = 5;

/// `IRScoreV1::JUDGEMENTS`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lr2Judgements {
    pub epg: u32,
    pub lpg: u32,
    pub egr: u32,
    pub lgr: u32,
    pub egd: u32,
    pub lgd: u32,
    pub ebd: u32,
    pub lbd: u32,
    pub epr: u32,
    pub lpr: u32,
    pub cb: u32,
    pub fast: u32,
    pub slow: u32,
    pub notes_played: u32,
    pub notes_total: u32,
}

impl Lr2Judgements {
    /// The fields in `IRScoreV1` order.
    pub fn values(&self) -> [u32; 15] {
        [
            self.epg,
            self.lpg,
            self.egr,
            self.lgr,
            self.egd,
            self.lgd,
            self.ebd,
            self.lbd,
            self.epr,
            self.lpr,
            self.cb,
            self.fast,
            self.slow,
            self.notes_played,
            self.notes_total,
        ]
    }

    fn scored(&mut self, judge: usize, early: bool) {
        let (e, l) = match judge {
            5 => (&mut self.epg, &mut self.lpg),
            4 => (&mut self.egr, &mut self.lgr),
            3 => (&mut self.egd, &mut self.lgd),
            _ => (&mut self.ebd, &mut self.lbd),
        };
        *if early { e } else { l } += 1;
        if judge == 2 {
            self.cb += 1;
        }
        self.notes_played += 1;
    }

    fn fast_slow(&mut self, early: bool) {
        *if early { &mut self.fast } else { &mut self.slow } += 1;
    }
}

/// `IRScoreV1::GRAPHDATA` (the rate graph is the high score's, not the play's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lr2Graphs {
    pub hp: [[i32; LR2_GRAPH_SAMPLES]; 6],
    pub combo: [i32; LR2_GRAPH_SAMPLES],
    pub exscore: [i32; LR2_GRAPH_SAMPLES],
}

/// The play-derived part of `IRScoreV1` for a single song.
#[derive(Debug, Clone, PartialEq)]
pub struct Lr2Score {
    pub judgements_total: Lr2Judgements,
    pub judgements_column: [Lr2Judgements; 20],
    pub max_combo: u32,
    pub hp: [f64; 6],
    pub gauge_type: usize,
    pub moneyscore: i32,
    pub exscore: i32,
    pub rate: f64,
    /// 1 FAILED, 2 EASY, 3 GROOVE, 4 HARD, 5 FULL COMBO.
    pub clear_type: i32,
    pub notes_total: u32,
    pub song_runtime: f64,
    pub graphs: Box<Lr2Graphs>,
    pub ghost: String,
}

/// LR2 column index. PMS uses P1 columns 1 through 9.
pub fn lr2_column(mode: KeyMode, lane: Lane) -> usize {
    match lane {
        Lane::Key8 | Lane::Key9 if mode == KeyMode::K9 => lane.index(),
        Lane::Scratch2 => 10,
        lane if lane.index() < 8 => lane.index(),
        lane => 11 + lane.index() - Lane::Key8.index(),
    }
}

/// LR2 judgement index: 0 EMPTY POOR .. 5 PGREAT.
pub fn lr2_judge(judge: Judge) -> usize {
    match judge {
        Judge::EmptyPoor => 0,
        Judge::Poor => 1,
        Judge::Bad => 2,
        Judge::Good => 3,
        Judge::Great => 4,
        Judge::PGreat => 5,
    }
}

pub struct Lr2ScoreRecorder {
    mode: KeyMode,
    kinds: HashMap<NoteId, NoteKind>,
    head_early: HashMap<NoteId, bool>,
    damage: [[f64; 6]; 6],
    total: Lr2Judgements,
    columns: [Lr2Judgements; 20],
    judgecount: [i32; 6],
    note_current: u32,
    totalnotes: u32,
    now_combo: i32,
    max_combo: i32,
    hp: [f64; 6],
    gauge_type: usize,
    moneyscore: i32,
    exscore: i32,
    rate: f64,
    song_runtime: f64,
    graphs: Box<Lr2Graphs>,
    cursor: usize,
    ghost: Vec<i8>,
}

impl Lr2ScoreRecorder {
    /// `gauge_type` is the selected OpenLR2 gauge, `total` the gauge TOTAL.
    pub fn new(chart: &PlayableChart, gauge_type: usize, total: f64) -> Self {
        let mut kinds = HashMap::new();
        let mut columns = [Lr2Judgements::default(); 20];
        for note in chart.lane_notes.iter().flatten() {
            kinds.insert(note.id, note.kind);
            // `bmsobj_note[lane].count`: notes, long notes and mines.
            if matches!(note.kind, NoteKind::Tap | NoteKind::LongStart | NoteKind::Mine) {
                columns[lr2_column(chart.layout_key_mode().raw(), note.lane)].notes_total += 1;
            }
        }
        let totalnotes = chart.total_notes;
        let hp = [20.0, 100.0, 100.0, 20.0, 100.0, 100.0];
        let mut graphs = Box::new(Lr2Graphs {
            hp: [[0; LR2_GRAPH_SAMPLES]; 6],
            combo: [0; 1000],
            exscore: [0; 1000],
        });
        for (gauge, value) in hp.iter().enumerate() {
            graphs.hp[gauge][0] = *value as i32;
        }
        Self {
            mode: chart.layout_key_mode().raw(),
            kinds,
            head_early: HashMap::new(),
            damage: legacy_judge_damage(total, totalnotes).unwrap_or_default(),
            total: Lr2Judgements { notes_total: totalnotes, ..Default::default() },
            columns,
            judgecount: [0; 6],
            note_current: 0,
            totalnotes,
            now_combo: 0,
            max_combo: 0,
            hp,
            gauge_type,
            moneyscore: 0,
            exscore: 0,
            rate: 0.0,
            song_runtime: chart.metadata.legacy_song_runtime_ms.unwrap_or(0.0),
            graphs,
            cursor: 0,
            ghost: Vec::new(),
        }
    }

    /// The counts of one OpenLR2 lane so far (`notes_total` is the lane's).
    pub fn event_column(&self, lane: Lane) -> usize {
        lr2_column(self.mode, lane)
    }

    pub fn column(&self, lane: usize) -> &Lr2Judgements {
        &self.columns[lane]
    }

    /// One judgement event, in the order the engine emitted it.
    pub fn apply_event(&mut self, event: &JudgementEvent) {
        let kind = event.note_id.and_then(|id| self.kinds.get(&id).copied());
        let column = self.event_column(event.lane);
        let early = event.side == TimingSide::Fast;
        let judge = lr2_judge(event.judge);
        if !event.affects_score {
            // A long-note head: ProcLongnote counts GREAT..BAD as FAST/SLOW now
            // and remembers whether the head was early for the end.
            if kind == Some(NoteKind::LongStart) && judge >= 2 {
                if judge <= 4 {
                    self.total.fast_slow(early);
                    self.columns[column].fast_slow(early);
                }
                if let Some(id) = event.note_id {
                    self.head_early.insert(id, early);
                }
            }
            return;
        }
        // A long note whose head was hit is scored at its end with the head's
        // early/late. One judged without a head (the next object of a BAD,
        // which ProcSinglenote judges as a single note) counts as a tap.
        let head_early = event.note_id.and_then(|id| self.head_early.remove(&id));
        for stats in [&mut self.total, &mut self.columns[column]] {
            match judge {
                0 => stats.epr += 1,
                1 => {
                    stats.lpr += 1;
                    stats.cb += 1;
                    stats.notes_played += 1;
                }
                _ if head_early.is_some() => stats.scored(judge, head_early == Some(true)),
                _ => {
                    stats.scored(judge, early);
                    if judge <= 4 {
                        stats.fast_slow(early);
                    }
                }
            }
        }
        self.apply_judge_note(judge);
    }

    /// `ApplyJudgeNote` for player 1 of a single song.
    fn apply_judge_note(&mut self, judge: usize) {
        if judge >= 1 {
            self.ghost.push(judge as i8);
            self.note_current += 1;
        } else {
            self.ghost.push(0);
        }
        self.judgecount[judge.max(1)] += 1;
        for gauge in 0..6 {
            let hp = (self.hp[gauge] as i32 / 2) * 2;
            let survival = !(gauge == LR2_GAUGE_GROOVE || gauge == LR2_GAUGE_EASY);
            let mut damage = self.damage[gauge][judge];
            if hp <= 30 && survival && judge <= 2 {
                damage *= 0.6;
            }
            let value = &mut self.hp[gauge];
            *value += damage;
            if *value <= 2.0 && !survival {
                *value = 2.0;
            }
            *value = value.clamp(0.0, 100.0);
            if hp <= 0 {
                *value = 0.0;
            }
        }
        let jc = &self.judgecount;
        if self.totalnotes > 0 {
            self.moneyscore = bmz_gameplay::score::lr2_point_score(
                jc[5] as u32,
                jc[4] as u32,
                jc[3] as u32,
                self.totalnotes,
            ) as i32;
        }
        self.exscore = jc[4] + jc[5] * 2;
        if self.note_current > 0 {
            self.rate = f64::from(self.exscore * 100) / f64::from(self.note_current * 2);
        }
        match judge {
            1 | 2 => self.now_combo = 0,
            3..=5 => {
                self.now_combo += 1;
                self.max_combo = self.max_combo.max(self.now_combo);
            }
            _ => {}
        }
    }

    /// `ApplyJudgeMine`: OpenLR2 passes the damage as an `int`.
    pub fn apply_mine(&mut self, damage: f64) {
        let damage = f64::from(damage as i32);
        for (gauge, value) in self.hp.iter_mut().enumerate() {
            *value -= damage;
            if *value <= 2.0 && (gauge == LR2_GAUGE_GROOVE || gauge == LR2_GAUGE_EASY) {
                *value = 2.0;
            }
            *value = value.clamp(0.0, 100.0);
        }
    }

    /// `LogGraphPlayData` after the polls at `ms`. Both arguments are `int` in
    /// OpenLR2, and `time * 1000` wraps like the C multiplication.
    pub fn log_graph(&mut self, ms: i64) {
        let time = ms as i32;
        let endtime = msvc_int(self.song_runtime);
        if self.cursor >= LR2_GRAPH_SAMPLES || time > endtime || endtime <= 0 {
            return;
        }
        while self.cursor < LR2_GRAPH_SAMPLES {
            if (time.wrapping_mul(1000) / endtime) < self.cursor as i32 {
                return;
            }
            self.write_sample(self.cursor);
            self.cursor += 1;
        }
    }

    fn write_sample(&mut self, index: usize) {
        for gauge in 0..6 {
            self.graphs.hp[gauge][index] = self.hp[gauge] as i32;
        }
        self.graphs.combo[index] = self.now_combo;
        self.graphs.exscore[index] = self.exscore;
    }

    /// Ends the play: zeroes the gauges when notes are left, fills the graphs
    /// (`LogGraphPlayerDataToEnd`) and decides the clear (`CheckClear`).
    pub fn finish(mut self) -> Lr2Score {
        if self.totalnotes > self.note_current {
            self.hp = [0.0; 6];
        }
        if self.cursor >= 1 {
            for index in self.cursor..LR2_GRAPH_SAMPLES {
                self.write_sample(index);
            }
        } else {
            // Nothing was logged (song_runtime <= 0): every sample repeats the
            // first one, which holds the starting gauges.
            let graphs = &mut *self.graphs;
            for samples in &mut graphs.hp {
                let first = samples[0];
                samples.fill(first);
            }
            let (combo, exscore) = (graphs.combo[0], graphs.exscore[0]);
            graphs.combo.fill(combo);
            graphs.exscore.fill(exscore);
        }
        let gauge = self.gauge_type;
        let hp = self.hp[gauge];
        let mut clear_type = 1;
        if self.totalnotes as i32 == self.max_combo {
            clear_type = 5;
        } else if matches!(gauge, LR2_GAUGE_HARD | LR2_GAUGE_GATTACK | LR2_GAUGE_PATTACK) {
            if self.note_current == self.totalnotes && hp >= 2.0 {
                clear_type = 4;
            }
        } else if self.note_current == self.totalnotes && hp >= 80.0 {
            clear_type = if gauge == LR2_GAUGE_EASY { 2 } else { 3 };
        }
        Lr2Score {
            judgements_total: self.total,
            judgements_column: self.columns,
            max_combo: self.max_combo as u32,
            hp: self.hp,
            gauge_type: gauge,
            moneyscore: self.moneyscore,
            exscore: self.exscore,
            rate: self.rate,
            clear_type,
            notes_total: self.totalnotes,
            song_runtime: self.song_runtime,
            graphs: self.graphs,
            ghost: encode_ghost(&self.ghost),
        }
    }
}

/// A C `(int)` conversion of a double as MSVC x64 compiles it (`cvttsd2si`):
/// truncation, and `INT_MIN` for NaN, infinities and values out of range.
/// A chart whose `song_runtime` is infinite therefore logs no graph samples.
fn msvc_int(value: f64) -> i32 {
    if value.is_finite() && value > -2_147_483_649.0 && value < 2_147_483_648.0 {
        value as i32
    } else {
        i32::MIN
    }
}

/// `PLAYSCORE::EncodeGhostData`: run-length letters (`@` EMPTY POOR, `A`..`E`
/// POOR..PGREAT, a count after runs of two or more), then two passes that
/// replace common pairs with single letters. Each pass drops the last
/// character, which is why the `ZZZ` terminator ends as `Z`.
pub fn encode_ghost(queue: &[i8]) -> String {
    let Some(&first) = queue.first() else {
        return String::new();
    };
    let letter = |judge: i8| match judge {
        0 => b'@',
        1 => b'A',
        2 => b'B',
        3 => b'C',
        4 => b'D',
        5 => b'E',
        _ => b'-',
    };
    let mut data = Vec::with_capacity(queue.len() + 3);
    let push_run = |data: &mut Vec<u8>, judge: i8, run: usize| {
        data.push(letter(judge));
        if run >= 2 {
            data.extend_from_slice(run.to_string().as_bytes());
        }
    };
    let mut last = first;
    let mut run = 0;
    for &judge in queue {
        if judge == last {
            run += 1;
        } else {
            push_run(&mut data, last, run);
            last = judge;
            run = 1;
        }
    }
    push_run(&mut data, last, run);
    data.extend_from_slice(b"ZZZ");

    const FIRST: &[(&[u8; 2], u8)] = &[
        (b"E1", b'F'),
        (b"E2", b'G'),
        (b"E3", b'H'),
        (b"E4", b'I'),
        (b"E5", b'J'),
        (b"E6", b'K'),
        (b"E7", b'L'),
        (b"E8", b'M'),
        (b"E9", b'N'),
        (b"EC", b'P'),
        (b"EB", b'Q'),
        (b"EA", b'R'),
        (b"D2", b'S'),
        (b"D3", b'T'),
        (b"D4", b'U'),
        (b"D5", b'V'),
        (b"D6", b'W'),
        (b"DE", b'X'),
        (b"DC", b'Y'),
        (b"DB", b'a'),
        (b"DA", b'b'),
        (b"C2", b'c'),
        (b"C3", b'd'),
        (b"C4", b'e'),
        (b"C5", b'f'),
        (b"CE", b'g'),
        (b"CD", b'h'),
        (b"CB", b'i'),
        (b"CA", b'j'),
        (b"AB", b'k'),
        (b"AC", b'l'),
        (b"AD", b'm'),
        (b"AE", b'n'),
        (b"A2", b'o'),
        (b"A3", b'p'),
    ];
    const SECOND: &[(&[u8; 2], u8)] = &[
        (b"XX", b'q'),
        (b"X1", b'r'),
        (b"X2", b's'),
        (b"X3", b't'),
        (b"X4", b'u'),
        (b"X5", b'v'),
        (b"X6", b'w'),
        (b"X7", b'x'),
        (b"X8", b'y'),
        (b"X9", b'z'),
    ];
    let pass = |data: &[u8], table: &[(&[u8; 2], u8)]| {
        let mut out = Vec::with_capacity(data.len());
        let mut i = 1;
        while i < data.len() {
            let pair = [data[i - 1], data[i]];
            match table.iter().find(|(from, _)| **from == pair) {
                Some(&(_, to)) => {
                    out.push(to);
                    i += 1;
                }
                None => out.push(data[i - 1]),
            }
            i += 1;
        }
        out
    };
    let data = pass(&data, FIRST);
    let data = pass(&data, SECOND);
    String::from_utf8(data).expect("ghost letters are ASCII")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghost_encoding_follows_lr2_pairs() {
        // E E E D D C A @ -> "E3D2CA@ZZZ" -> "HSj@ZZ" -> "HSj@Z": each pass
        // drops the last character.
        assert_eq!(encode_ghost(&[5, 5, 5, 4, 4, 3, 1, 0]), "HSj@Z");
        assert_eq!(encode_ghost(&[]), "");
        // D E D E -> "DEDEZZZ" -> X X Z Z -> q Z.
        assert_eq!(encode_ghost(&[4, 5, 4, 5]), "qZ");
    }
}

#[cfg(test)]
mod submission_tests {
    use bmz_chart::model::{
        ChartMetadata, LongNoteMode, LongNotePair, LongNoteStyle, NoteEvent, SoundAssetRef,
        SoundEvent,
    };
    use bmz_core::{
        chart::ChartIdentity,
        input::{InputDeviceKind, InputEvent, InputKind, InputSource},
        key_mode::RuleKeyMode,
        time::TimeUs,
    };
    use bmz_gameplay::{
        judge::{engine::JudgeEngine, window::note_judge_window_for_rule_mode},
        rule::RuleMode,
    };

    use super::*;

    fn note(id: u32, kind: NoteKind, time: TimeUs) -> NoteEvent {
        NoteEvent {
            id: NoteId(id),
            lane: Lane::Key1,
            kind,
            tick: Default::default(),
            sub_tick: 0,
            time,
            sound: None,
            layered_sounds: Vec::new(),
            damage: None,
        }
    }

    /// A chart with the given Key1 notes and long note pairs.
    fn chart_of(notes: Vec<NoteEvent>, long_notes: Vec<LongNotePair>) -> PlayableChart {
        let total_notes = notes.iter().filter(|n| n.kind != NoteKind::LongEnd).count() as u32;
        let end_time = notes.iter().map(|n| n.time).max().unwrap_or_default();
        let mut lane_notes = std::array::from_fn(|_| Vec::new());
        lane_notes[Lane::Key1.index()] = notes;
        let mut metadata = ChartMetadata::default();
        metadata.long_note_mode = LongNoteMode::Ln;
        PlayableChart {
            identity: ChartIdentity { file_md5: [0; 16], file_sha256: [0; 32] },
            metadata,
            lane_notes,
            long_notes,
            bgm_events: Vec::<SoundEvent>::new(),
            bga_events: Vec::new(),
            timing_events: Vec::new(),
            scroll_events: Vec::new(),
            speed_events: Vec::new(),
            judge_rank_events: Vec::new(),
            bgm_volume_events: Vec::new(),
            key_volume_events: Vec::new(),
            text_events: Vec::new(),
            bga_opacity_events: Vec::new(),
            bga_argb_events: Vec::new(),
            swbga_definitions: Vec::new(),
            bga_keybound_events: Vec::new(),
            bga_asset_by_bmp_key: std::collections::HashMap::new(),
            bar_lines: Vec::new(),
            sounds: Vec::<SoundAssetRef>::new(),
            bga_assets: Vec::new(),
            total_notes,
            end_time,
        }
    }

    fn chart_with_tap(time: TimeUs) -> PlayableChart {
        chart_of(vec![note(1, NoteKind::Tap, time)], Vec::new())
    }

    fn chart_with_two_taps(first: TimeUs, second: TimeUs) -> PlayableChart {
        chart_of(vec![note(1, NoteKind::Tap, first), note(2, NoteKind::Tap, second)], Vec::new())
    }

    fn long_pair(start_id: u32, start: TimeUs, end: TimeUs) -> LongNotePair {
        LongNotePair {
            lane: Lane::Key1,
            style: LongNoteStyle::ChannelPair,
            mode: None,
            start_note_id: NoteId(start_id),
            end_note_id: NoteId(start_id + 1),
            start_tick: Default::default(),
            start_sub_tick: 0,
            end_tick: Default::default(),
            end_sub_tick: 0,
            start_time: start,
            end_time: end,
            sound: None,
        }
    }

    fn chart_with_long_start(start: TimeUs, end: TimeUs) -> PlayableChart {
        chart_of(
            vec![note(1, NoteKind::LongStart, start), note(2, NoteKind::LongEnd, end)],
            vec![long_pair(1, start, end)],
        )
    }

    fn input(kind: InputKind, time: TimeUs) -> InputEvent {
        InputEvent {
            source: InputSource::Human,
            lane: Lane::Key1,
            kind,
            time,
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        }
    }

    /// Polls Key1 every millisecond in `0..=end` with the given presses
    /// (ms, pressed), feeding every event to the recorder and logging the graphs.
    fn play(chart: &PlayableChart, edges: &[(i64, bool)], end: i64) -> Lr2Score {
        let window = note_judge_window_for_rule_mode(RuleKeyMode::K7, RuleMode::Lr2);
        let mut engine = JudgeEngine::new_with_rule_mode(window, RuleMode::Lr2);
        engine.set_legacy_inline_mines(true);
        let mut recorder = Lr2ScoreRecorder::new(chart, 0, 160.0);
        let mut held = false;
        for ms in 0..=end {
            let now = TimeUs(ms * 1_000);
            let outcome = match edges.iter().find(|(at, _)| *at == ms) {
                Some(&(_, press)) => {
                    held = press;
                    let kind = if press { InputKind::Press } else { InputKind::Release };
                    engine.process_input(chart, input(kind, now))
                }
                None => engine.process_legacy_lane_poll(chart, Lane::Key1, now, held, false),
            };
            for event in &outcome.events {
                recorder.apply_event(event);
            }
            for hit in &outcome.mine_hits {
                recorder.apply_mine(hit.damage);
            }
            recorder.log_graph(ms);
        }
        recorder.finish()
    }

    #[test]
    fn taps_count_early_late_and_fast_slow_like_proc_singlenote() {
        let chart = chart_with_two_taps(TimeUs(1_000_000), TimeUs(1_100_000));
        // 10 ms early: PGREAT, never FAST/SLOW. 30 ms late: GREAT and SLOW.
        let score =
            play(&chart, &[(990, true), (991, false), (1_130, true), (1_131, false)], 1_500);
        let total = score.judgements_total;
        assert_eq!((total.epg, total.lgr, total.fast, total.slow), (1, 1, 0, 1));
        assert_eq!((total.notes_played, total.notes_total), (2, 2));
        assert_eq!(score.judgements_column[1], Lr2Judgements { notes_total: 2, ..total });
        assert_eq!((score.exscore, score.moneyscore, score.max_combo), (3, 150_000, 2));
        assert_eq!(score.rate, 75.0);
        // EASY ... FULL COMBO: two notes, two combo.
        assert_eq!(score.clear_type, 5);
        assert_eq!(score.ghost, "EDZ");
    }

    #[test]
    fn a_long_note_counts_fast_slow_at_the_head_and_its_early_late_at_the_end() {
        let chart = chart_with_long_start(TimeUs(1_000_000), TimeUs(2_000_000));
        // Head 30 ms early (GREAT): FAST now; held through the end: an early GREAT.
        let score = play(&chart, &[(970, true)], 2_500);
        let total = score.judgements_total;
        assert_eq!(
            (total.egr, total.lgr, total.fast, total.slow, total.notes_played),
            (1, 0, 1, 0, 1)
        );
    }

    #[test]
    fn notes_left_at_the_end_zero_every_gauge_and_fail() {
        let chart = chart_with_two_taps(TimeUs(1_000_000), TimeUs(1_100_000));
        // The first note passes at 1201 ms; the play ends before the second.
        let score = play(&chart, &[], 1_250);
        assert_eq!((score.judgements_total.lpr, score.judgements_total.cb), (1, 1));
        assert_eq!(score.hp, [0.0; 6]);
        assert_eq!(score.clear_type, 1);
        assert_eq!(score.ghost, "AZ");
    }

    #[test]
    fn graphs_sample_the_state_over_the_song_runtime() {
        let mut chart = chart_with_tap(TimeUs(1_000_000));
        chart.metadata.legacy_song_runtime_ms = Some(2_000.0);
        let score = play(&chart, &[(1_000, true), (1_001, false)], 1_500);
        // Sample i is written by the first poll with ms * 1000 / 2000 >= i, then
        // the rest is filled with the final state.
        assert_eq!(score.graphs.exscore[499], 0);
        assert_eq!(score.graphs.exscore[500], 2);
        assert_eq!(score.graphs.exscore[999], 2);
        assert_eq!(score.graphs.combo[500], 1);
        // GROOVE starts at 20 and gains TOTAL / notes (160) on the PGREAT.
        assert_eq!(score.graphs.hp[0][0], 20);
        assert_eq!(score.graphs.hp[0][500], 100);
        // P-ATTACK gains 0.1 on a PGREAT from its cap of 100.
        assert_eq!(score.hp[LR2_GAUGE_PATTACK], 100.0);
    }

    #[test]
    fn a_long_note_judged_by_the_bad_recursion_counts_as_a_tap() {
        let chart = chart_of(
            vec![
                note(3, NoteKind::Tap, TimeUs(1_000_000)),
                note(1, NoteKind::LongStart, TimeUs(1_180_000)),
                note(2, NoteKind::LongEnd, TimeUs(2_000_000)),
            ],
            vec![long_pair(1, TimeUs(1_180_000), TimeUs(2_000_000))],
        );
        // 150 ms late on the tap: BAD. ProcSinglenote then judges the long note
        // 30 ms early as a single note: GREAT, scored now and counted FAST.
        let score = play(&chart, &[(1_150, true), (1_151, false)], 1_500);
        let total = score.judgements_total;
        assert_eq!((total.lbd, total.egr, total.fast, total.slow, total.cb), (1, 1, 1, 1, 1));
        assert_eq!(total.notes_played, 2);
    }

    #[test]
    fn an_infinite_song_runtime_keeps_the_starting_graph() {
        // (int)inf is INT_MIN with MSVC, so OpenLR2 logs nothing and repeats the
        // first sample.
        let mut chart = chart_with_tap(TimeUs(1_000_000));
        chart.metadata.legacy_song_runtime_ms = Some(f64::INFINITY);
        let score = play(&chart, &[(1_000, true), (1_001, false)], 1_500);
        assert_eq!(score.exscore, 2);
        assert!(score.graphs.exscore.iter().all(|&v| v == 0));
        assert!(score.graphs.hp[0].iter().all(|&v| v == 20));
    }
}
