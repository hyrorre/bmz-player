use super::*;

/// First microsecond outside the inclusive BAD window. A BPM stop can put
/// the tail at i64::MAX, in which case its miss is unreachable.
pub(super) fn miss_due(time: TimeUs, windows: JudgeWindow) -> Option<TimeUs> {
    time.0.checked_add(windows.bad_slow_us)?.checked_add(1).map(TimeUs)
}

pub(super) fn note_expired(now: TimeUs, time: TimeUs, windows: JudgeWindow) -> bool {
    miss_due(time, windows).is_some_and(|due| now >= due)
}

pub(super) fn press_window(window_set: JudgeWindows, scratch: bool) -> JudgeWindow {
    if scratch { window_set.scratch } else { window_set.note }
}

pub(super) fn append_outcome(target: &mut JudgeOutcome, mut source: JudgeOutcome) {
    target.hold_ticks.append(&mut source.hold_ticks);
    target.hold_sounds.append(&mut source.hold_sounds);
    target.mine_hits.append(&mut source.mine_hits);
    target.potion_hits.append(&mut source.potion_hits);
    target.events.append(&mut source.events);
    target.keysounds.append(&mut source.keysounds);
    target.keysound_volumes.append(&mut source.keysound_volumes);
    target.consumed_input |= source.consumed_input;
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PressCandidate {
    pub(super) note_id: NoteId,
    pub(super) judge: Judge,
    pub(super) delta: TimeUs,
}

pub(super) fn combine_ln_judgement(
    active: ActiveLongNote,
    end_judge: Judge,
    end_delta: TimeUs,
) -> (Judge, TimeUs) {
    let mut judge = worse_judge(active.start_judge, end_judge);
    let mut delta =
        if active.start_delta.0.abs() > end_delta.0.abs() { active.start_delta } else { end_delta };

    if end_delta.0 < 0 && matches!(judge, Judge::Bad | Judge::Poor) {
        judge = Judge::Bad;
        delta = end_delta;
    }

    (judge, delta)
}

pub(super) fn worse_judge(left: Judge, right: Judge) -> Judge {
    if judge_order(left) >= judge_order(right) { left } else { right }
}

pub(super) fn judge_order(judge: Judge) -> u8 {
    match judge {
        Judge::PGreat => 0,
        Judge::Great => 1,
        Judge::Good => 2,
        Judge::Bad => 3,
        Judge::Poor => 4,
        Judge::EmptyPoor => 5,
    }
}

pub(super) fn next_unjudged_press_reference_note<'a>(
    chart: &'a PlayableChart,
    lane: Lane,
    start_index: usize,
    judged_notes: &HashMap<NoteId, Judge>,
) -> Option<(usize, &'a NoteEvent)> {
    chart
        .notes_for_lane(lane)
        .iter()
        .enumerate()
        .skip(start_index)
        .find(|(_, note)| is_press_reference_note(note) && !judged_notes.contains_key(&note.id))
}

pub(super) fn advance_press_cursor(
    chart: &PlayableChart,
    lane: Lane,
    next_note_index: &mut usize,
    judged_notes: &HashMap<NoteId, Judge>,
) {
    let notes = chart.notes_for_lane(lane);
    while let Some(note) = notes.get(*next_note_index) {
        if is_press_reference_note(note) && !judged_notes.contains_key(&note.id) {
            break;
        }
        *next_note_index += 1;
    }
}

pub(super) fn is_press_reference_note(note: &NoteEvent) -> bool {
    matches!(note.kind, NoteKind::Tap | NoteKind::LongStart)
}

pub(super) fn classify_normal_delta(delta_us: i64, windows: JudgeWindow) -> Option<Judge> {
    let abs = delta_us.abs();

    let [pgreat, great, good] = windows.bands(delta_us < 0);
    if abs <= pgreat {
        Some(Judge::PGreat)
    } else if abs <= great {
        Some(Judge::Great)
    } else if abs <= good {
        Some(Judge::Good)
    } else if (delta_us < 0 && abs <= windows.bad_fast_us)
        || (delta_us >= 0 && abs <= windows.bad_slow_us)
    {
        Some(Judge::Bad)
    } else {
        None
    }
}

pub(super) fn in_good_range(delta_us: i64, windows: JudgeWindow) -> bool {
    delta_us.abs() <= good_width(delta_us, windows)
}

pub(super) fn good_width(delta_us: i64, windows: JudgeWindow) -> i64 {
    windows.bands(delta_us < 0)[2]
}

pub(super) fn in_bad_range(delta_us: i64, windows: JudgeWindow) -> bool {
    (delta_us < 0 && -delta_us <= windows.bad_fast_us)
        || (delta_us >= 0 && delta_us <= windows.bad_slow_us)
}

pub(super) fn bad_judge_vanish_for_keymode_and_rule_mode(
    key_mode: KeyMode,
    rule_mode: RuleMode,
) -> bool {
    !(matches!(rule_mode, RuleMode::Beatoraja | RuleMode::Dx) && key_mode == KeyMode::K9)
}

pub(super) fn side_from_delta(delta_us: i64) -> TimingSide {
    if delta_us < 0 { TimingSide::Fast } else { TimingSide::Slow }
}

pub(super) fn make_active_long(
    chart: &PlayableChart,
    start_note_id: NoteId,
    start_judge: Judge,
    start_delta: TimeUs,
    started_at: TimeUs,
) -> Option<ActiveLongNote> {
    let (pair_index, pair) = chart
        .long_notes
        .iter()
        .enumerate()
        .find(|(_, pair)| pair.start_note_id == start_note_id)?;

    Some(ActiveLongNote {
        pair_index,
        mode: pair.mode.unwrap_or(chart.metadata.long_note_mode),
        start_note_id,
        start_judge,
        start_delta,
        end: LongNoteEndRef {
            end_note_id: pair.end_note_id,
            end_tick: pair.end_tick,
            end_time: pair.end_time,
        },
        started_at,
        scratch_direction: None,
        pending_release: None,
    })
}

pub(super) fn active_long_scores_on_start(chart: &PlayableChart, start_note_id: NoteId) -> bool {
    chart
        .long_notes
        .iter()
        .find(|pair| pair.start_note_id == start_note_id)
        .map(|pair| {
            matches!(
                pair.mode.unwrap_or(chart.metadata.long_note_mode),
                LongNoteMode::Cn | LongNoteMode::Hcn
            )
        })
        .unwrap_or(true)
}

pub(super) fn empty_poor(
    lane: Lane,
    side: TimingSide,
    delta: TimeUs,
    time: TimeUs,
    keysound_note_id: NoteId,
    mut events: Vec<JudgementEvent>,
) -> JudgeOutcome {
    events.push(JudgementEvent {
        note_id: None,
        lane,
        judge: Judge::EmptyPoor,
        side,
        delta,
        time,
        affects_score: true,
        advances_score: false,
    });
    JudgeOutcome {
        events,
        keysounds: vec![KeySoundEvent {
            note_id: keysound_note_id,
            time,
            trigger: KeySoundTrigger::NoteJudged,
        }],
        mine_hits: Vec::new(),
        consumed_input: false,
        ..Default::default()
    }
}
