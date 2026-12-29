//! OpenLR2's processed-note cap and the empty slots after a lane's objects.
//!
//! `ProcSinglenote` judges a note only while `note_current < totalnotes`
//! (`note_current` counts every judgement except EMPTY POOR). `totalnotes` can
//! be lower than the number of judgeable notes: a long note that replaces an
//! object at the same time decrements it even when that object was a mine.
//! Once the count is reached, a passed single note is never settled and blocks
//! its lane. `ProcLongnote` has no such check.
//!
//! A lane buffer grows in steps of 100 objects, so at least one free slot
//! follows the last object. A free slot is a single note at `realTiming == -1`
//! with no keysound. OpenLR2 moves the lane cursor into the free slots in two
//! ways:
//! - `ProcNoteOnTiming` stops at the end of a lane only when the lane's last
//!   keysound (`noteVal`) is positive. A lane of only mines never sets it.
//! - After a BAD, `ProcSinglenote` recurses when the next slot is within the
//!   BAD width; it checks the buffer size, not the object count. A slot is
//!   within it until 199 ms.
//!
//! From then on every call judges the next free slot: POOR once passed (200 ms),
//! a hit or a BAD chain before that. Past the buffer OpenLR2 reads unallocated
//! memory; BMZ stops there and reports it.

use super::*;

/// Whether OpenLR2's lane buffers, and so the free slots and the processed-note
/// cap, apply to the chart. A chart with a dynamic `#CONDITIONAL` has only a
/// provisional DEFAULT before its branches are evaluated: the last object of a
/// lane and the count of scored notes are not decided, and neither is an
/// OpenLR2 behaviour to keep. The condition holds from the start of the play
/// to its end, after a seek too, because a replaced chart keeps
/// `metadata.conditional`.
pub(in super::super) fn has_lane_buffer(chart: &PlayableChart) -> bool {
    chart.metadata.conditional.is_none()
}

/// The judgements that advance OpenLR2's `note_current`.
pub(in super::super) fn legacy_scored(outcome: &JudgeOutcome) -> u32 {
    outcome.events.iter().filter(|e| e.affects_score && e.judge != Judge::EmptyPoor).count() as u32
}

impl LegacyPoll<'_> {
    /// The lane's free buffer slots and whether its objects are all mines.
    fn lane_buffer(&mut self, chart: &PlayableChart, lane: Lane) -> (u32, bool) {
        if let Some(buffer) = self.legacy.lane_buffers[lane.index()] {
            return buffer;
        }
        let mut objects = 0_u32;
        let mut only_mines = true;
        for note in chart.notes_for_lane(lane) {
            match note.kind {
                NoteKind::Mine => objects += 1,
                NoteKind::Tap | NoteKind::LongStart => {
                    objects += 1;
                    only_mines = false;
                }
                _ => {}
            }
        }
        let buffer = ((objects / 100 + 1) * 100 - objects, only_mines && objects > 0);
        self.legacy.lane_buffers[lane.index()] = Some(buffer);
        buffer
    }

    /// Whether the lane cursor is in the free slots. A lane of only mines moves
    /// there once its last mine is passed. `ProcNoteOnTiming` checks the lane's
    /// last keysound on every call until the first free slot is judged, and an
    /// invisible note passed before the poll sets it: the slot after the last
    /// object is then not judged. The keysound is never cleared, so a lane that
    /// has not judged a slot stops once such a note is passed, however early the
    /// mines ended, and stays stopped even if a BPM reflection takes the judge
    /// time back before the note (`silenced`); later invisible notes change
    /// nothing once a slot is judged.
    fn in_free_slots(&mut self, chart: &PlayableChart, lane: Lane, judge_time: TimeUs) -> bool {
        // An AUTO lane has no judge to walk off the end of its objects.
        if !has_lane_buffer(chart)
            || !self.legacy.inline_mines
            || self.core.auto_lanes[lane.index()]
        {
            return false;
        }
        let state = self.legacy.free_slots[lane.index()];
        if state.used > 0 {
            return true;
        }
        if state.silenced {
            return false;
        }
        let (_, only_mines) = self.lane_buffer(chart, lane);
        if !only_mines && !state.entered {
            return false;
        }
        // OpenLR2's `int timing` truncates the double ms toward zero, also below 0.
        let poll_time = judge_time.0 / 1_000 * 1_000;
        if chart
            .notes_for_lane(lane)
            .iter()
            .any(|note| note.kind == NoteKind::Invisible && note.time.0 < poll_time)
        {
            self.legacy.free_slots[lane.index()].silenced = true;
            return false;
        }
        state.entered || self.pending_mine(chart, lane).is_none()
    }

    /// One `ProcNoteOnTiming` call on a lane whose cursor is in the free slots.
    /// `None` when it is not. `press` is a new key-down edge.
    pub(in super::super) fn process_free_slot(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        press: bool,
        judge_time: TimeUs,
        event_time: TimeUs,
    ) -> Option<JudgeOutcome> {
        if !self.in_free_slots(chart, lane, judge_time) {
            return None;
        }
        let (slots, _) = self.lane_buffer(chart, lane);
        if self.legacy.free_slots[lane.index()].used >= slots {
            // OpenLR2 now reads (and writes `stage` of) memory past the buffer.
            self.legacy.read_past_lane_buffer = true;
            return Some(JudgeOutcome::default());
        }
        Some(self.judge_free_slot(chart, lane, press, judge_time, event_time, 0))
    }

    /// The BAD recursion of `ProcSinglenote` from the lane's last object into
    /// the free slots. `None` when the next slot is beyond the BAD width.
    pub(in super::super) fn recurse_into_free_slot(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
        pending: u32,
    ) -> Option<JudgeOutcome> {
        if !has_lane_buffer(chart) || !self.legacy.inline_mines {
            return None;
        }
        let windows =
            press_window(self.core.window_set, self.core.scratch_lane_mask[input.lane.index()]);
        // `abs(timing - (int)realTiming)` with realTiming == -1.
        if (input.time.0 / 1_000 + 1).abs() > windows.bad_slow_us / 1_000 {
            return None;
        }
        self.legacy.free_slots[input.lane.index()].entered = true;
        Some(self.judge_free_slot(chart, input.lane, true, input.time, event_time, pending))
    }

    /// `ProcSinglenote` on free slots: the slot at the cursor, and the next
    /// ones while a press gives BAD.
    fn judge_free_slot(
        &mut self,
        chart: &PlayableChart,
        lane: Lane,
        press: bool,
        judge_time: TimeUs,
        event_time: TimeUs,
        pending: u32,
    ) -> JudgeOutcome {
        let (slots, _) = self.lane_buffer(chart, lane);
        let windows = press_window(self.core.window_set, self.core.scratch_lane_mask[lane.index()]);
        // `timing - (int)realTiming` with realTiming == -1.
        let delta_us = (judge_time.0 / 1_000 + 1).saturating_mul(1_000);
        let mut outcome = JudgeOutcome::default();
        loop {
            if self.legacy.capped(chart, lane, pending + legacy_scored(&outcome)) {
                return outcome;
            }
            let judge = if delta_us > windows.bad_slow_us {
                Judge::Poor
            } else if press {
                match classify_normal_delta(delta_us, windows) {
                    Some(judge) => judge,
                    // Before the BAD width (a negative judge time): OpenLR2 gives one EMPTY POOR
                    // inside the early POOR width and nothing before it, and keeps the slot.
                    None if delta_us < 0 => {
                        if -delta_us < windows.empty_poor_fast_us {
                            outcome.events.push(JudgementEvent {
                                note_id: None,
                                lane,
                                judge: Judge::EmptyPoor,
                                side: side_from_delta(delta_us),
                                delta: TimeUs(delta_us),
                                time: event_time,
                                affects_score: true,
                                advances_score: false,
                            });
                        }
                        return outcome;
                    }
                    None => Judge::Bad,
                }
            } else {
                return outcome;
            };
            self.legacy.free_slots[lane.index()].used += 1;
            outcome.events.push(JudgementEvent {
                note_id: None,
                lane,
                judge,
                side: side_from_delta(delta_us),
                delta: TimeUs(delta_us),
                time: event_time,
                affects_score: true,
                advances_score: true,
            });
            if judge != Judge::Bad || self.legacy.free_slots[lane.index()].used >= slots {
                return outcome;
            }
        }
    }
}
