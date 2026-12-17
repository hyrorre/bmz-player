//! Beatoraja, LR2oraja and DX MODE judgement: input-time ordered, microsecond
//! windows.

use super::*;

/// The rules that share the standard (non-LR2) judgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandardRule {
    Beatoraja,
    Lr2Oraja,
    Dx,
}

impl StandardRule {
    pub fn rule_mode(self) -> RuleMode {
        match self {
            Self::Beatoraja => RuleMode::Beatoraja,
            Self::Lr2Oraja => RuleMode::Lr2Oraja,
            Self::Dx => RuleMode::Dx,
        }
    }

    /// LR2oraja and DX MODE BAD every other note in range on one press
    /// (`MultiBad`) and judge a long note start only up to its GOOD width.
    fn judges_multi_bad(self) -> bool {
        matches!(self, Self::Lr2Oraja | Self::Dx)
    }
}

/// State of the standard rules.
#[derive(Debug, Clone, Copy)]
pub struct StandardJudge {
    rule: StandardRule,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct MultiBadCandidate {
    pub(super) note_id: NoteId,
    pub(super) note_kind: NoteKind,
    pub(super) delta: TimeUs,
}

impl StandardJudge {
    pub(super) fn new(rule: StandardRule) -> Self {
        Self { rule }
    }

    pub(super) fn rule(&self) -> StandardRule {
        self.rule
    }

    /// Whether the press also BADs the other notes in range.
    pub(super) fn judges_multi_bad(&self) -> bool {
        self.rule.judges_multi_bad()
    }

    pub(super) fn select_press_candidate(
        &self,
        core: &JudgeCore,
        chart: &PlayableChart,
        lane: Lane,
        input_time: TimeUs,
        windows: JudgeWindow,
    ) -> Option<PressCandidate> {
        let mut selected: Option<PressCandidate> = None;
        let (scan_slow, scan_fast) = core.window_set.press_scan_limits();
        let notes = chart.notes_for_lane(lane);
        if core.algorithm == JudgeAlgorithm::Duration
            && windows.pgreat_us >= 0
            && scan_fast > 0
            && scan_slow >= 0
        {
            // A normal hit at zero distance wins over every other candidate.
            // Start at the first equal timestamp to preserve the original tie order.
            let exact = notes.partition_point(|note| note.time < input_time);
            if let Some(note) =
                notes[exact..].iter().take_while(|note| note.time == input_time).find(|note| {
                    is_press_reference_note(note) && !core.judged_notes.contains_key(&note.id)
                })
            {
                return Some(PressCandidate {
                    note_id: note.id,
                    judge: Judge::PGreat,
                    delta: TimeUs(0),
                });
            }
        }
        let earliest = input_time.0.saturating_sub(scan_slow);
        let start = notes.partition_point(|note| note.time.0 < earliest);
        for note in &notes[start..] {
            let delta = input_time.0 - note.time.0;
            if delta <= -scan_fast {
                break;
            }
            if !is_press_reference_note(note) {
                continue;
            }

            let consumed = core.judged_notes.contains_key(&note.id);
            if !core.bad_judge_vanish
                && (consumed
                    || (core.attempted_notes.contains(&note.id) && !in_good_range(delta, windows)))
            {
                continue;
            }
            let mut judge = if consumed { None } else { classify_normal_delta(delta, windows) };
            if !consumed
                && note.kind == NoteKind::LongStart
                && self.rule.judges_multi_bad()
                && delta > good_width(delta, windows)
            {
                judge = None;
            } else if judge.is_none()
                && delta >= -windows.empty_poor_fast_us
                && delta <= windows.empty_poor_slow_us
            {
                judge = Some(Judge::EmptyPoor);
            }
            if selected.is_some_and(|current| {
                let current_consumed = core.judged_notes.contains_key(&current.note_id);
                !current_consumed
                    && (consumed
                        || !judge_algorithm_prefers_new_candidate(
                            core.algorithm,
                            current.delta.0,
                            delta,
                            windows,
                        ))
            }) {
                continue;
            }
            match judge {
                None => selected = None,
                Some(judge)
                    if judge != Judge::EmptyPoor
                        || selected.is_none_or(|current| delta.abs() < current.delta.0.abs()) =>
                {
                    selected =
                        Some(PressCandidate { note_id: note.id, judge, delta: TimeUs(delta) });
                }
                Some(_) => {}
            }
        }

        selected
    }
}

/// Whether a press note was missed: it is past the BAD width.
pub(super) fn note_expired(judge_time: TimeUs, note_time: TimeUs, windows: JudgeWindow) -> bool {
    judge_time.0 > note_time.0 + windows.bad_slow_us
}

pub(super) fn judge_algorithm_prefers_new_candidate(
    algorithm: JudgeAlgorithm,
    current_delta: i64,
    candidate_delta: i64,
    windows: JudgeWindow,
) -> bool {
    match algorithm {
        JudgeAlgorithm::Combo => {
            current_delta > windows.good_us && candidate_delta >= -windows.bands(true)[2]
        }
        JudgeAlgorithm::Duration => candidate_delta.abs() < current_delta.abs(),
        JudgeAlgorithm::Lowest => false,
        JudgeAlgorithm::Score => {
            current_delta > windows.great_us && candidate_delta >= -windows.bands(true)[1]
        }
    }
}

pub(super) fn lr2oraja_multi_bad_candidates(
    chart: &PlayableChart,
    lane: Lane,
    input_time: TimeUs,
    windows: JudgeWindow,
    selected_note: &NoteEvent,
    selected_candidate: PressCandidate,
    judged_notes: &HashMap<NoteId, Judge>,
) -> Vec<MultiBadCandidate> {
    let selected_dmtime = -selected_candidate.delta.0;
    let notes = chart.notes_for_lane(lane);
    let earliest = input_time.0.saturating_sub(windows.bad_slow_us);
    let start = notes.partition_point(|note| note.time.0 < earliest);
    let mut candidates = notes[start..]
        .iter()
        .take_while(|note| note.time.0 - input_time.0 <= windows.bad_fast_us)
        .filter(|note| {
            is_press_reference_note(note)
                && note.id != selected_note.id
                && !judged_notes.contains_key(&note.id)
        })
        .filter_map(|note| {
            let delta = input_time.0 - note.time.0;
            (in_bad_range(delta, windows) && !in_good_range(delta, windows)).then_some(
                MultiBadCandidate { note_id: note.id, note_kind: note.kind, delta: TimeUs(delta) },
            )
        })
        .collect::<Vec<_>>();

    candidates.sort_by_key(|candidate| -candidate.delta.0);

    let selected_in_bad = in_bad_range(selected_candidate.delta.0, windows)
        && !in_good_range(selected_candidate.delta.0, windows);
    if !selected_in_bad || selected_note.kind == NoteKind::LongStart {
        candidates.retain(|candidate| -candidate.delta.0 < selected_dmtime);
    }

    let array_start = candidates
        .iter()
        .position(|candidate| {
            -candidate.delta.0 >= selected_dmtime || candidate.note_kind != NoteKind::LongStart
        })
        .unwrap_or(candidates.len());
    candidates.into_iter().skip(array_start).collect()
}
