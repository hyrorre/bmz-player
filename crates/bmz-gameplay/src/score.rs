use bmz_chart::model::{ChartNoteCounts, LongNoteMode, NoteKind, PlayableChart};
use bmz_core::clear::ClearType;
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::key_mode::RuleKeyMode;
use bmz_core::lane::{LANE_COUNT, Lane};

use crate::gauge::GaugeState;
use crate::judge::model::JudgementEvent;
use crate::rule::RuleMode;

/// Note breakdown on the current chart, including the selected LN policy.
/// Capture this before an assist or a layout transformation changes the notes.
pub fn chart_note_counts(chart: &PlayableChart) -> ChartNoteCounts {
    let mut notes = ChartNoteCounts {
        total: chart.total_notes,
        mine: chart.lane_notes.iter().flatten().filter(|note| note.kind == NoteKind::Mine).count()
            as u32,
        ..Default::default()
    };
    for (pair, dummy) in chart.long_notes.iter().zip(chart.dummy_long_flags()) {
        if dummy || chart.is_free_zone_inner(pair.start_note_id) {
            continue;
        }
        if long_end_is_scored(pair.mode.unwrap_or(chart.metadata.long_note_mode)) {
            notes.total = notes.total.saturating_add(1);
        }
        notes.ln += 1;
        notes.cn += u32::from(pair.mode == Some(LongNoteMode::Cn));
        notes.hcn += u32::from(pair.mode == Some(LongNoteMode::Hcn));
        notes.hln +=
            u32::from(pair.mode.unwrap_or(chart.metadata.long_note_mode) == LongNoteMode::Hln);
    }
    notes
}

/// Returns the number of judgement events that contribute to score for an
/// already-resolved chart.
///
/// `PlayableChart::total_notes` counts taps and long-note starts. CN/HCN ends
/// are scored independently, while LN pairs are scored once as a whole, so
/// each effective CN/HCN pair contributes one additional scored note.
pub fn scored_note_count(chart: &PlayableChart) -> u32 {
    scored_note_count_excluding_lanes(chart, &[false; LANE_COUNT])
}

/// Keep the same denominator at play start and after a branch replaces the chart.
/// Only a copy of the primary lanes doubles the LR2 loader's count. Adding a
/// separately loaded opponent leaves it unchanged.
pub fn scored_note_count_for_play(
    chart: &PlayableChart,
    rule: RuleMode,
    display_only: &[bool; LANE_COUNT],
    independent_opponent: bool,
) -> u32 {
    if rule != RuleMode::Lr2 && chart.metadata.legacy_note_ms.is_some() {
        // OpenLR2 can subtract a replaced mine from its cap or keep 2P notes
        // on a single-player layout. Other judges score the active lanes.
        let counts = scored_notes_by_lane(chart);
        chart
            .layout_key_mode()
            .active_lanes()
            .iter()
            .filter(|lane| !display_only[lane.index()])
            .map(|lane| counts[lane.index()])
            .sum()
    } else if rule == RuleMode::Lr2 && chart.metadata.key_modes.has_display_only_opponent() {
        let primary = if independent_opponent {
            chart.total_notes
        } else {
            // A plain copy built without the play transform has no saved total.
            chart.metadata.battle_first_player_total.unwrap_or(chart.total_notes / 2)
        };
        scored_note_count_from_total(chart, primary, display_only)
    } else {
        scored_note_count_excluding_lanes(chart, display_only)
    }
}

/// Returns the score denominator after omitting presentation-only lanes.
///
/// A 5K/7K battle skin stores its opponent notes in the 2P lanes of the
/// primary chart. Genuine 10K/14K charts must not use this filter.
pub fn scored_note_count_excluding_lanes(
    chart: &PlayableChart,
    excluded_lanes: &[bool; LANE_COUNT],
) -> u32 {
    let base_notes = if excluded_lanes.iter().any(|excluded| *excluded) {
        // Battle presentation charts can contain display-only opponent notes
        // whose relationship to `total_notes` differs by construction path.
        // Count the included resolved notes directly only when lanes are
        // actually excluded.
        chart
            .layout_key_mode()
            .active_lanes()
            .iter()
            .copied()
            .filter(|lane| !excluded_lanes[lane.index()])
            .map(|lane| scored_heads_in_lane(chart, lane))
            .sum()
    } else {
        // `total_notes` is the authoritative semantic count for an ordinary
        // resolved chart, including callers that do not retain every note.
        chart.total_notes
    };
    let long_ends = scored_long_end_lanes(chart).filter(|lane| !excluded_lanes[lane.index()]);
    base_notes.saturating_add(long_ends.count() as u32)
}

/// The score denominator of the first player of a battle chart whose second player's lanes only
/// show the opponent: `base_total` (the first player's loaded note count) plus the ends of the
/// first player's CN / HCN. The notes are not counted again, so a count the loader adjusted
/// (a long note replacing a mine) is kept.
pub fn scored_note_count_from_total(
    chart: &PlayableChart,
    base_total: u32,
    excluded_lanes: &[bool; LANE_COUNT],
) -> u32 {
    let long_ends = scored_long_end_lanes(chart).filter(|lane| !excluded_lanes[lane.index()]);
    base_total.saturating_add(long_ends.count() as u32)
}

/// The scored heads (notes and long note starts, not the ends of CN / HCN) outside `excluded_lanes`.
pub fn scored_head_count_excluding_lanes(
    chart: &PlayableChart,
    excluded_lanes: &[bool; LANE_COUNT],
) -> u32 {
    Lane::ALL
        .into_iter()
        .filter(|lane| !excluded_lanes[lane.index()])
        .map(|lane| scored_heads_in_lane(chart, lane))
        .sum()
}

/// Score denominator by physical lane in an already-resolved chart.
pub fn scored_notes_by_lane(chart: &PlayableChart) -> [u32; LANE_COUNT] {
    let mut counts =
        chart.layout_key_mode().map_active_lanes(|i| scored_heads_in_lane(chart, Lane::ALL[i]));
    for lane in scored_long_end_lanes(chart) {
        counts[lane.index()] = counts[lane.index()].saturating_add(1);
    }
    counts
}

fn scored_heads_in_lane(chart: &PlayableChart, lane: Lane) -> u32 {
    chart
        .notes_for_lane(lane)
        .iter()
        .filter(|note| note.kind.is_scored_head() && !chart.is_free_zone_inner(note.id))
        .count() as u32
}

fn long_end_is_scored(mode: LongNoteMode) -> bool {
    matches!(mode, LongNoteMode::Cn | LongNoteMode::Hcn)
}

fn scored_long_end_lanes(chart: &PlayableChart) -> impl Iterator<Item = Lane> + '_ {
    chart.long_notes.iter().filter_map(|pair| {
        let mode = pair.mode.unwrap_or(chart.metadata.long_note_mode);
        (long_end_is_scored(mode)
            && !chart.is_dummy_long(pair)
            && !chart.is_free_zone_inner(pair.start_note_id))
        .then_some(pair.lane)
    })
}

#[derive(Debug, Clone, Default)]
pub struct JudgeCounts {
    pub fast_pgreat: u32,
    pub slow_pgreat: u32,
    pub fast_great: u32,
    pub slow_great: u32,
    pub fast_good: u32,
    pub slow_good: u32,
    pub fast_bad: u32,
    pub slow_bad: u32,
    pub fast_poor: u32,
    pub slow_poor: u32,
    pub fast_empty_poor: u32,
    pub slow_empty_poor: u32,
}

#[derive(Debug, Clone, Default)]
pub struct ScoreState {
    pub judges: JudgeCounts,
    pub combo: u32,
    pub max_combo: u32,
    pub past_notes: u32,
    /// beatoraja 互換 ghost。各スコア対象ノーツの判定 bucket を 1 byte で保持する。
    pub ghost: Vec<u8>,
    pub empty_poor_breaks_combo: bool,
    /// In-memory breakdown for a played attempt. Imported scores have no lane data.
    pub lane_scores: Option<Box<[LaneScore; LANE_COUNT]>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaneScore {
    pub ex_score: u32,
    pub bp: u32,
    pub past_notes: u32,
}

impl ScoreState {
    /// A 9K board can still score with 7K rules.
    ///
    /// ```compile_fail,E0308
    /// use bmz_core::key_mode::PlayKeyModes;
    /// use bmz_gameplay::{rule::RuleMode, score::ScoreState};
    /// fn new_score(modes: PlayKeyModes) -> ScoreState {
    ///     ScoreState::for_rule_mode(modes.input(), RuleMode::Beatoraja)
    /// }
    /// ```
    pub fn for_rule_mode(key_mode: RuleKeyMode, rule_mode: RuleMode) -> Self {
        Self {
            empty_poor_breaks_combo: empty_poor_breaks_combo_for_rule_mode(key_mode, rule_mode),
            lane_scores: Some(Box::new([LaneScore::default(); LANE_COUNT])),
            ..Default::default()
        }
    }

    pub fn lane_score(&self, lane: Lane) -> LaneScore {
        self.lane_scores.as_deref().map_or(LaneScore::default(), |scores| scores[lane.index()])
    }

    pub fn apply(&mut self, event: &JudgementEvent) {
        let lane = &mut self
            .lane_scores
            .get_or_insert_with(|| Box::new([LaneScore::default(); LANE_COUNT]))
            [event.lane.index()];
        if event.advances_score {
            self.past_notes += 1;
            lane.past_notes += 1;
            self.ghost.push(ghost_judge_code(event.judge));
        }
        if !event.affects_score {
            return;
        }
        match event.judge {
            Judge::PGreat => lane.ex_score += 2,
            Judge::Great => lane.ex_score += 1,
            Judge::Good => {}
            Judge::Bad | Judge::Poor | Judge::EmptyPoor => lane.bp += 1,
        }

        let side = if event.delta.0 == 0 { TimingSide::Fast } else { event.side };
        self.increment_judge(event.judge, side);

        match event.judge {
            Judge::PGreat | Judge::Great | Judge::Good => {
                self.combo += 1;
                self.max_combo = self.max_combo.max(self.combo);
            }
            Judge::Bad | Judge::Poor => {
                self.combo = 0;
            }
            Judge::EmptyPoor if self.empty_poor_breaks_combo => {
                self.combo = 0;
            }
            Judge::EmptyPoor => {}
        }
    }

    /// OpenLR2's `ApplyJudgeMine` adds a hit mine to the POOR total (shared with the empty POORs),
    /// and so to BP, but not to the early / late POOR counts, the combo break count, the combo,
    /// the EX score or the processed notes. beatoraja's LR2 judge counts it as an early empty
    /// POOR. BMZ keeps it with the empty POORs, early: BP counts it, CB, the late POOR and the
    /// SLOW total do not.
    pub fn record_legacy_mine_hit(&mut self) {
        self.judges.fast_empty_poor += 1;
    }

    pub fn ex_score(&self) -> u32 {
        (self.judges.fast_pgreat + self.judges.slow_pgreat) * 2
            + self.judges.fast_great
            + self.judges.slow_great
    }

    pub fn total_great(&self) -> u32 {
        self.judges.fast_great + self.judges.slow_great
    }

    pub fn total_good(&self) -> u32 {
        self.judges.fast_good + self.judges.slow_good
    }

    pub fn bp(&self) -> u32 {
        self.judges.fast_bad
            + self.judges.slow_bad
            + self.judges.fast_poor
            + self.judges.slow_poor
            + self.judges.fast_empty_poor
            + self.judges.slow_empty_poor
    }

    pub fn cb(&self) -> u32 {
        self.judges.fast_bad + self.judges.slow_bad + self.judges.fast_poor + self.judges.slow_poor
    }

    pub fn bp_with_unprocessed_notes(&self, total_notes: u32) -> u32 {
        self.bp().saturating_add(total_notes.saturating_sub(self.past_notes))
    }

    pub fn cb_with_unprocessed_notes(&self, total_notes: u32) -> u32 {
        self.cb().saturating_add(total_notes.saturating_sub(self.past_notes))
    }

    pub fn ex_score_rate(&self, total_notes: u32) -> f32 {
        if total_notes == 0 { 1.0 } else { self.ex_score() as f32 / (total_notes * 2) as f32 }
    }

    fn increment_judge(&mut self, judge: Judge, side: TimingSide) {
        match (judge, side) {
            (Judge::PGreat, TimingSide::Fast) => self.judges.fast_pgreat += 1,
            (Judge::PGreat, TimingSide::Slow) => self.judges.slow_pgreat += 1,
            (Judge::Great, TimingSide::Fast) => self.judges.fast_great += 1,
            (Judge::Great, TimingSide::Slow) => self.judges.slow_great += 1,
            (Judge::Good, TimingSide::Fast) => self.judges.fast_good += 1,
            (Judge::Good, TimingSide::Slow) => self.judges.slow_good += 1,
            (Judge::Bad, TimingSide::Fast) => self.judges.fast_bad += 1,
            (Judge::Bad, TimingSide::Slow) => self.judges.slow_bad += 1,
            (Judge::Poor, TimingSide::Fast) => self.judges.fast_poor += 1,
            (Judge::Poor, TimingSide::Slow) => self.judges.slow_poor += 1,
            (Judge::EmptyPoor, TimingSide::Fast) => self.judges.fast_empty_poor += 1,
            (Judge::EmptyPoor, TimingSide::Slow) => self.judges.slow_empty_poor += 1,
        }
    }
}

pub fn empty_poor_breaks_combo_for_rule_mode(key_mode: RuleKeyMode, rule_mode: RuleMode) -> bool {
    match rule_mode {
        RuleMode::Beatoraja => {
            matches!(key_mode, RuleKeyMode::K5 | RuleKeyMode::K10 | RuleKeyMode::K9)
        }
        RuleMode::Dx => key_mode == RuleKeyMode::K9,
        RuleMode::Lr2Oraja | RuleMode::Lr2 => false,
    }
}

fn ghost_judge_code(judge: Judge) -> u8 {
    match judge {
        Judge::PGreat => 0,
        Judge::Great => 1,
        Judge::Good => 2,
        Judge::Bad => 3,
        Judge::Poor | Judge::EmptyPoor => 4,
    }
}

pub fn compute_clear_type(failed_state: bool, score: &ScoreState, gauge: &GaugeState) -> ClearType {
    let result_gauge = gauge.result_gauge();
    if failed_state || !result_gauge.is_qualified() {
        return ClearType::Failed;
    }

    if score.past_notes == score.combo {
        return full_combo_clear_type(score);
    }

    result_gauge.definition.clear_type.unwrap_or(ClearType::Failed)
}

/// The stage of a full combo: no GOOD and no GREAT is MAX, no GOOD is PERFECT.
fn full_combo_clear_type(score: &ScoreState) -> ClearType {
    if score.total_good() == 0 {
        if score.total_great() == 0 {
            return ClearType::Max;
        }
        return ClearType::Perfect;
    }
    ClearType::FullCombo
}

/// The clear type of a play under `rule_mode`. OpenLR2's `CheckClear` takes FULL COMBO before the
/// gauge: the maximum combo equals the note count, whatever the gauge, the BP or the notes
/// processed. A closed play (`failed_state`) with a full combo is FULL COMBO too, never PERFECT or
/// MAX. Otherwise the notes processed must equal the note count before the gauge counts, and the
/// other rules are unchanged.
pub fn compute_clear_type_for_rule(
    rule_mode: RuleMode,
    scored_total_notes: u32,
    failed_state: bool,
    score: &ScoreState,
    gauge: &GaugeState,
) -> ClearType {
    if rule_mode == RuleMode::Lr2 && scored_total_notes > 0 && score.max_combo == scored_total_notes
    {
        // beatoraja's LR2 judge and OpenLR2 both give FULL COMBO to a full combo whose gauge
        // missed the border. PERFECT and MAX are BMZ's stages of a cleared one.
        if failed_state || !gauge.result_gauge().is_qualified() {
            return ClearType::FullCombo;
        }
        return full_combo_clear_type(score);
    }
    // Without a full combo, `CheckClear` clears only a play that processed exactly the notes
    // there are (more or fewer, as with an LN that overlaps a note, is FAILED), then by the gauge.
    if rule_mode == RuleMode::Lr2
        && !failed_state
        && scored_total_notes > 0
        && score.past_notes != scored_total_notes
    {
        return ClearType::Failed;
    }
    compute_clear_type(failed_state, score, gauge)
}

/// OpenLR2's normal SCORE (`ApplyJudgeNote`): `(GOOD + (GREAT + PGREAT * 2) * 2) * 50000 / notes`,
/// in unsigned 64 bits and rounded down, for every key mode. 0 without notes.
pub fn lr2_point_score(pgreat: u32, great: u32, good: u32, total_notes: u32) -> u32 {
    if total_notes == 0 {
        return 0;
    }
    let points = u64::from(good) + (u64::from(great) + u64::from(pgreat) * 2) * 2;
    (points * 50_000 / u64::from(total_notes)).min(u64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use bmz_core::ids::NoteId;
    use bmz_core::judge::{Judge, TimingSide};
    use bmz_core::key_mode::RuleKeyMode;
    use bmz_core::lane::Lane;
    use bmz_core::time::TimeUs;

    use super::*;

    fn event(judge: Judge, side: TimingSide, note_id: Option<NoteId>) -> JudgementEvent {
        JudgementEvent {
            note_id,
            lane: Lane::Key1,
            judge,
            side,
            delta: TimeUs(0),
            time: TimeUs(0),
            affects_score: true,
            advances_score: note_id.is_some(),
        }
    }

    #[test]
    fn bp_counts_empty_poor_but_cb_does_not() {
        let mut score = ScoreState::default();

        score.apply(&event(Judge::Bad, TimingSide::Fast, Some(NoteId(1))));
        score.apply(&event(Judge::Poor, TimingSide::Slow, Some(NoteId(2))));
        score.apply(&event(Judge::EmptyPoor, TimingSide::Slow, None));

        assert_eq!(score.cb(), 2);
        assert_eq!(score.bp(), 3);
    }

    #[test]
    fn failed_record_counts_unprocessed_notes_as_bp_and_cb() {
        let mut score = ScoreState::default();

        score.apply(&event(Judge::PGreat, TimingSide::Fast, Some(NoteId(1))));
        score.apply(&event(Judge::Bad, TimingSide::Slow, Some(NoteId(2))));
        score.apply(&event(Judge::EmptyPoor, TimingSide::Slow, None));

        assert_eq!(score.past_notes, 2);
        assert_eq!(score.cb_with_unprocessed_notes(10), 9);
        assert_eq!(score.bp_with_unprocessed_notes(10), 10);
    }

    #[test]
    fn default_empty_poor_keeps_combo() {
        let mut score = ScoreState::default();

        score.apply(&event(Judge::PGreat, TimingSide::Slow, Some(NoteId(1))));
        score.apply(&event(Judge::EmptyPoor, TimingSide::Slow, None));

        assert_eq!(score.combo, 1);
    }

    #[test]
    fn non_scoring_event_does_not_change_score_state() {
        let mut score = ScoreState::default();
        let mut event = event(Judge::PGreat, TimingSide::Slow, Some(NoteId(1)));
        event.affects_score = false;
        event.advances_score = false;

        score.apply(&event);

        assert_eq!(score.past_notes, 0);
        assert_eq!(score.combo, 0);
        assert_eq!(score.ex_score(), 0);
    }

    #[test]
    fn fivekey_empty_poor_breaks_combo() {
        let mut score = ScoreState::for_rule_mode(RuleKeyMode::K5, RuleMode::Beatoraja);

        score.apply(&event(Judge::PGreat, TimingSide::Slow, Some(NoteId(1))));
        score.apply(&event(Judge::EmptyPoor, TimingSide::Slow, None));

        assert_eq!(score.combo, 0);
    }

    #[test]
    fn beatoraja_empty_poor_combo_policy_matches_keymode() {
        assert!(empty_poor_breaks_combo_for_rule_mode(RuleKeyMode::K5, RuleMode::Beatoraja));
        assert!(empty_poor_breaks_combo_for_rule_mode(RuleKeyMode::K10, RuleMode::Beatoraja));
        assert!(empty_poor_breaks_combo_for_rule_mode(RuleKeyMode::K9, RuleMode::Beatoraja));
        assert!(!empty_poor_breaks_combo_for_rule_mode(RuleKeyMode::K7, RuleMode::Beatoraja));
        assert!(!empty_poor_breaks_combo_for_rule_mode(RuleKeyMode::K6, RuleMode::Beatoraja));
        assert!(!empty_poor_breaks_combo_for_rule_mode(RuleKeyMode::K5, RuleMode::Lr2Oraja));
        assert!(empty_poor_breaks_combo_for_rule_mode(RuleKeyMode::K9, RuleMode::Dx));
        assert!(!empty_poor_breaks_combo_for_rule_mode(RuleKeyMode::K7, RuleMode::Dx));
    }
}
