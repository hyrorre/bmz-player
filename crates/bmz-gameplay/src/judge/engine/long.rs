//! CN / HCN end judgement and the long note helpers every rule shares.

use super::*;

const BSS_REVERSE_PRESS_SUPPRESSION_US: i64 = 30_000;

impl PendingLongRelease {
    pub(super) fn deadline(self, margin_us: i64) -> Option<TimeUs> {
        self.released_at.0.checked_add(margin_us).map(TimeUs)
    }
}

/// LN 終端の離し時刻差 `delta_us`（負が早離し）に使う窓。
pub(super) fn long_end_window(
    window_set: JudgeWindows,
    scratch: bool,
    delta_us: i64,
) -> JudgeWindow {
    let (window, fast) = if scratch {
        (window_set.long_scratch_end, window_set.long_scratch_end_fast)
    } else {
        (window_set.long_note_end, window_set.long_note_end_fast)
    };
    if delta_us < 0 { fast.unwrap_or(window) } else { window }
}

/// The offset of a CN / HCN release from its end. LR2 compares integer
/// milliseconds, as it does for the start of a note.
fn end_offset(input: TimeUs, end: TimeUs, legacy_ms: bool) -> i64 {
    if legacy_ms { super::legacy::legacy_offset(input, end) } else { input.0 - end.0 }
}

pub(super) fn long_release_margin_us(window_set: JudgeWindows, scratch: bool) -> i64 {
    if scratch {
        window_set.long_scratch_release_margin_us
    } else {
        window_set.long_note_release_margin_us
    }
}

impl JudgeCore {
    /// BMZ accepts stopping the scratch as a BSS tail input. Judges the tail
    /// when the input continues the direction the CN / HCN started with, and
    /// arms a short one-shot suppression so the customary reverse edge cannot
    /// BAD a following scratch note. `None` when the input is not such a tail.
    pub(super) fn release_charge_bss(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
        active: ActiveLongNote,
        legacy_ms: bool,
    ) -> Option<JudgeOutcome> {
        // Autoplay emits one edge per chart object, never a physical reverse
        // edge. Its next press must remain eligible even inside the 30 ms window.
        if input.source == InputSource::Auto
            || !(matches!(input.lane, Lane::Scratch | Lane::Scratch2)
                && matches!(active.mode, LongNoteMode::Cn | LongNoteMode::Hcn))
        {
            return None;
        }
        let start_direction = active.scratch_direction?;
        if input.scratch_direction != Some(start_direction) {
            return None;
        }
        let delta = end_offset(input.time, active.end.end_time, legacy_ms);
        let windows =
            long_end_window(self.window_set, self.scratch_lane_mask[input.lane.index()], delta);
        let judge = classify_normal_delta(delta, windows)?;
        let reverse_direction = match start_direction {
            ScratchDirection::Up => ScratchDirection::Down,
            ScratchDirection::Down => ScratchDirection::Up,
        };
        let lane_state = &mut self.lanes[input.lane.index()];
        lane_state.active_long = None;
        lane_state.scratch_press_suppression = Some(ScratchPressSuppression {
            direction: reverse_direction,
            started_at: event_time,
            expires_at: TimeUs(event_time.0.saturating_add(BSS_REVERSE_PRESS_SUPPRESSION_US)),
        });
        self.judged_notes.insert(active.end.end_note_id, judge);
        Some(finalize_long_release(
            chart,
            input.lane,
            active,
            judge,
            TimeUs(delta),
            TimeUs(delta),
            0,
            input.time,
        ))
    }

    /// A Release that ends a CN / HCN: judges the tail with the long-end window.
    pub(super) fn release_charge_end(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        event_time: TimeUs,
        mut active: ActiveLongNote,
        legacy_ms: bool,
    ) -> JudgeOutcome {
        let release_margin_us =
            long_release_margin_us(self.window_set, self.scratch_lane_mask[input.lane.index()]);
        let delta = end_offset(input.time, active.end.end_time, legacy_ms);
        let windows =
            long_end_window(self.window_set, self.scratch_lane_mask[input.lane.index()], delta);
        let judge = classify_normal_delta(delta, windows).unwrap_or(Judge::Poor);
        let lane_state = &mut self.lanes[input.lane.index()];
        if release_margin_us > 0 && delta < 0 && matches!(judge, Judge::Bad | Judge::Poor) {
            active.pending_release =
                Some(PendingLongRelease { released_at: event_time, judge, delta: TimeUs(delta) });
            lane_state.active_long = Some(active);
            return JudgeOutcome { consumed_input: true, ..Default::default() };
        }
        lane_state.active_long = None;
        self.judged_notes.insert(active.end.end_note_id, judge);
        finalize_long_release(
            chart,
            input.lane,
            active,
            judge,
            TimeUs(delta),
            TimeUs(delta),
            0,
            input.time,
        )
    }

    /// A Press of the opposite scratch direction ends a held CN / HCN (BSS).
    pub(super) fn press_charge_bss_end(
        &mut self,
        chart: &PlayableChart,
        input: InputEvent,
        active: ActiveLongNote,
        legacy_ms: bool,
    ) -> Option<JudgeOutcome> {
        if !(matches!(input.lane, Lane::Scratch | Lane::Scratch2)
            && matches!(active.mode, LongNoteMode::Cn | LongNoteMode::Hcn)
            && input.scratch_direction.is_some()
            && active.scratch_direction.is_some()
            && input.scratch_direction != active.scratch_direction)
        {
            return None;
        }
        let delta = end_offset(input.time, active.end.end_time, legacy_ms);
        let windows =
            long_end_window(self.window_set, self.scratch_lane_mask[input.lane.index()], delta);
        let judge = classify_normal_delta(delta, windows).unwrap_or(Judge::Poor);
        self.lanes[input.lane.index()].active_long = None;
        self.judged_notes.insert(active.end.end_note_id, judge);
        let mut outcome = finalize_long_release(
            chart,
            input.lane,
            active,
            judge,
            TimeUs(delta),
            TimeUs(delta),
            0,
            input.time,
        );
        outcome.consumed_input = true;
        Some(outcome)
    }
}

/// Stop the long start keysound when the release itself failed.
///
/// `release_delta` is the offset of the release from the long end, and
/// `early_release_limit_us` is the early-release tolerance. Comparing the
/// release against the tolerance (rather than the reported delta or the final
/// judgement) keeps a start-BAD long note from being silenced when it was held
/// to the end, and an early-release BAD from staying audible.
pub(super) fn push_early_bad_long_start_mute(
    chart: &PlayableChart,
    active: ActiveLongNote,
    judge: Judge,
    release_delta: TimeUs,
    early_release_limit_us: i64,
    outcome: &mut JudgeOutcome,
) {
    if release_delta.0 < -early_release_limit_us && matches!(judge, Judge::Bad | Judge::Poor) {
        let Some(pair) = chart.long_notes.get(active.pair_index) else {
            return;
        };
        if chart
            .note_by_id(pair.start_note_id)
            .map_or(pair.sound.is_some(), |note| note.sounds().next().is_some())
        {
            outcome.keysound_volumes.push((pair.start_note_id, 0.0));
        }
    }
}

/// Finalize a released long note.
///
/// `delta` is the timing offset reported with the judgement (LR2 reports the
/// head offset for an early BAD on an LR2 LN). `release_delta` is compared
/// against the long end and its tolerance only to decide whether the release
/// failed early; the two must not be conflated.
pub(super) fn finalize_long_release(
    chart: &PlayableChart,
    lane: Lane,
    active: ActiveLongNote,
    judge: Judge,
    delta: TimeUs,
    release_delta: TimeUs,
    early_release_limit_us: i64,
    time: TimeUs,
) -> JudgeOutcome {
    let mut outcome = match active.mode {
        LongNoteMode::Hln => JudgeOutcome {
            events: vec![ln_final_event(lane, active, judge, delta, time)],
            consumed_input: true,
            ..Default::default()
        },
        LongNoteMode::Ln => JudgeOutcome {
            events: vec![ln_final_event(lane, active, judge, delta, time)],
            keysounds: vec![KeySoundEvent {
                note_id: active.end.end_note_id,
                time,
                trigger: KeySoundTrigger::NoteJudged,
            }],
            consumed_input: true,
            ..Default::default()
        },
        LongNoteMode::Cn | LongNoteMode::Hcn => JudgeOutcome {
            events: vec![JudgementEvent {
                note_id: Some(active.end.end_note_id),
                lane,
                judge,
                side: side_from_delta(delta.0),
                delta,
                time,
                affects_score: true,
                advances_score: true,
            }],
            keysounds: vec![KeySoundEvent {
                note_id: active.end.end_note_id,
                time,
                trigger: KeySoundTrigger::NoteJudged,
            }],
            consumed_input: true,
            ..Default::default()
        },
    };
    if matches!(active.mode, LongNoteMode::Ln | LongNoteMode::Cn) {
        push_early_bad_long_start_mute(
            chart,
            active,
            judge,
            release_delta,
            early_release_limit_us,
            &mut outcome,
        );
    }
    outcome
}

pub(super) fn active_scored_note_id(active: ActiveLongNote) -> NoteId {
    match active.mode {
        LongNoteMode::Ln | LongNoteMode::Hln => active.start_note_id,
        LongNoteMode::Cn | LongNoteMode::Hcn => active.end.end_note_id,
    }
}

pub(super) fn missed_charge_end_for_start(
    chart: &PlayableChart,
    start_note_id: NoteId,
) -> Option<NoteId> {
    charge_pair_for_start(chart, start_note_id).map(|pair| pair.end_note_id)
}

pub(super) fn charge_pair_for_start(
    chart: &PlayableChart,
    start_note_id: NoteId,
) -> Option<&bmz_chart::model::LongNotePair> {
    chart.long_notes.iter().find(|pair| {
        pair.start_note_id == start_note_id
            && matches!(
                pair.mode.unwrap_or(chart.metadata.long_note_mode),
                LongNoteMode::Cn | LongNoteMode::Hcn
            )
    })
}

pub(super) fn ln_final_event(
    lane: Lane,
    active: ActiveLongNote,
    judge: Judge,
    delta: TimeUs,
    time: TimeUs,
) -> JudgementEvent {
    JudgementEvent {
        note_id: Some(active.start_note_id),
        lane,
        judge,
        side: side_from_delta(delta.0),
        delta,
        time,
        affects_score: true,
        advances_score: true,
    }
}
