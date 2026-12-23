//! LR2 standard LN release, decided on integer milliseconds as in OpenLR2.
use super::*;
use bmz_core::ids::SoundId;

fn legacy_engine() -> JudgeEngine {
    let window =
        crate::judge::window::note_judge_window_for_rule_mode(RuleKeyMode::K7, RuleMode::Lr2);
    JudgeEngine::new_with_rule_mode(window, RuleMode::Lr2)
}

/// Head at 1000 ms with a keysound, tail at 2000.5 ms.
fn chart() -> PlayableChart {
    let mut chart = chart_with_long_start(TimeUs(1_000_000), TimeUs(2_000_500));
    chart.lane_notes[Lane::Key1.index()][0].sound = Some(SoundId(1));
    chart.long_notes[0].sound = Some(SoundId(1));
    chart
}

/// Presses 150 ms early (a BAD head) and releases at `release_ms`.
fn release(release_ms: i64) -> JudgeOutcome {
    let chart = chart();
    let mut engine = legacy_engine();
    engine.process_input(&chart, press_at(TimeUs(850_000)));
    engine.process_input(&chart, release_at(TimeUs(release_ms * 1_000)))
}

#[test]
fn a_release_within_the_good_width_in_integer_ms_keeps_the_head_sound() {
    // 1900 - (int)2000.5 = -100 ms is not earlier than the GOOD width, so
    // OpenLR2 scores the head's BAD without stopping its sound. The µs
    // difference (-100.5 ms) must not decide the mute.
    let outcome = release(1_900);
    assert_eq!(outcome.events.iter().map(|e| e.judge).collect::<Vec<_>>(), [Judge::Bad]);
    assert!(outcome.keysound_volumes.is_empty(), "{:?}", outcome.keysound_volumes);
}

#[test]
fn an_early_release_beyond_the_good_width_stops_the_head_sound() {
    let outcome = release(1_899);
    assert_eq!(outcome.events.iter().map(|e| e.judge).collect::<Vec<_>>(), [Judge::Bad]);
    assert_eq!(outcome.keysound_volumes, [(NoteId(1), 0.0)]);
}

/// RANK 0: PGREAT 8 / GREAT 24 / GOOD 40 / BAD 200 ms, EMPTY POOR 1000 ms early.
fn rank0_engine() -> JudgeEngine {
    let window = JudgeWindow::symmetric(8_000, 24_000, 40_000, 200_000, 1_000_000, 200_000);
    let mut engine = JudgeEngine::new_with_rule_mode(window, RuleMode::Lr2);
    engine.set_legacy_inline_mines(true);
    engine
}

/// KEY1: a first long note `first` and a second one `second` (ms), the first of `mode`.
fn two_long_chart(mode: LongNoteMode, first: (i64, i64), second: (i64, i64)) -> PlayableChart {
    let mut chart = chart_with_long_start(TimeUs(first.0 * 1_000), TimeUs(first.1 * 1_000));
    chart.long_notes[0].mode = Some(mode);
    let note = |id, kind, ms: i64| NoteEvent {
        id: NoteId(id),
        lane: Lane::Key1,
        kind,
        tick: Default::default(),
        sub_tick: 0,
        time: TimeUs(ms * 1_000),
        sound: None,
        layered_sounds: Vec::new(),
        damage: None,
    };
    chart.lane_notes[Lane::Key1.index()].push(note(3, NoteKind::LongStart, second.0));
    chart.lane_notes[Lane::Key1.index()].push(note(4, NoteKind::LongEnd, second.1));
    chart.long_notes.push(LongNotePair {
        lane: Lane::Key1,
        style: LongNoteStyle::ChannelPair,
        mode: Some(LongNoteMode::Ln),
        start_note_id: NoteId(3),
        end_note_id: NoteId(4),
        start_tick: Default::default(),
        start_sub_tick: 0,
        end_tick: Default::default(),
        end_sub_tick: 0,
        start_time: TimeUs(second.0 * 1_000),
        end_time: TimeUs(second.1 * 1_000),
        sound: None,
    });
    chart.total_notes = 2;
    chart
}

/// O15-1: a held LN keeps the lane's current note: the next note is not settled behind it.
/// KEY1 holds LN1 (1000-2000) and presses every ms from 2001 to 2042, while LN2 (2001-3000,
/// GOOD 40 ms) goes past its GOOD width at 2042. Only EMPTY POORs come out of the presses;
/// LN2 stays at the cursor.
#[test]
fn o15_1a_a_held_ln_keeps_the_next_note_from_being_missed_by_presses() {
    let chart = two_long_chart(LongNoteMode::Ln, (1_000, 2_000), (2_001, 3_000));
    let mut engine = rank0_engine();
    engine.process_input(&chart, press_at(TimeUs(1_000_000)));
    assert!(engine.core.lanes[Lane::Key1.index()].active_long.is_some());
    let mut all = Vec::new();
    for ms in 2_001..=2_042 {
        let outcome = engine.process_input(&chart, press_at(TimeUs(ms * 1_000)));
        all.extend(outcome.events.iter().map(|e| (ms, e.judge, e.note_id)));
    }
    assert!(all.iter().all(|e| e.1 == Judge::EmptyPoor), "{all:?}");
    assert!(!engine.core.judged_notes.contains_key(&NoteId(3)));
    assert!(engine.core.lanes[Lane::Key1.index()].active_long.is_some());
}

/// O15-1b: the hold poll at 2042 confirms LN1's tail and returns; LN2 is missed at 2043.
#[test]
fn o15_1b_a_hold_poll_ends_the_held_ln_before_it_misses_the_next_one() {
    let chart = two_long_chart(LongNoteMode::Ln, (1_000, 2_000), (2_001, 3_000));
    let mut engine = rank0_engine();
    engine.process_input(&chart, press_at(TimeUs(1_000_000)));
    let at = |engine: &mut JudgeEngine, ms: i64| {
        engine.process_legacy_lane_poll(&chart, Lane::Key1, TimeUs(ms * 1_000), true, false)
    };
    let first = at(&mut engine, 2_042);
    let judged: Vec<_> = first.events.iter().map(|e| (e.note_id, e.judge)).collect();
    assert_eq!(judged, vec![(Some(NoteId(1)), Judge::PGreat)], "{judged:?}");
    let second = at(&mut engine, 2_043);
    let judged: Vec<_> = second.events.iter().map(|e| (e.note_id, e.judge)).collect();
    assert_eq!(judged, vec![(Some(NoteId(3)), Judge::Poor)], "{judged:?}");
}

/// O15-1c: without the key down, a lane poll does not end an LN at its tail (`keypress == 2`
/// only); with it down it does.
#[test]
fn o15_1c_a_poll_ends_an_ln_at_its_tail_only_with_the_key_down() {
    let chart = two_long_chart(LongNoteMode::Ln, (1_000, 2_000), (5_000, 6_000));
    let mut engine = rank0_engine();
    engine.process_input(&chart, press_at(TimeUs(1_000_000)));
    let idle = engine.process_legacy_lane_poll(&chart, Lane::Key1, TimeUs(2_100_000), false, false);
    assert!(idle.events.is_empty(), "{:?}", idle.events);
    assert!(engine.core.lanes[Lane::Key1.index()].active_long.is_some());
    let held = engine.process_legacy_lane_poll(&chart, Lane::Key1, TimeUs(2_101_000), true, false);
    assert_eq!(held.events.len(), 1);
    assert!(engine.core.lanes[Lane::Key1.index()].active_long.is_none());
}

/// O15-1d: a CN released 51 ms after its tail, when the next LN (2010-3000) is past its GOOD
/// width, ends the CN: the release is not consumed by a miss of the next note.
#[test]
fn o15_1d_a_cn_released_after_its_tail_is_not_left_held_by_the_next_notes_miss() {
    let chart = two_long_chart(LongNoteMode::Cn, (1_000, 2_000), (2_010, 3_000));
    let mut engine = rank0_engine();
    engine.process_input(&chart, press_at(TimeUs(1_000_000)));
    assert!(engine.core.lanes[Lane::Key1.index()].active_long.is_some());
    let outcome = engine.process_input(&chart, release_at(TimeUs(2_051_000)));
    assert!(engine.core.lanes[Lane::Key1.index()].active_long.is_none());
    assert!(outcome.events.iter().all(|e| e.note_id != Some(NoteId(3))), "{:?}", outcome.events);
    assert!(!engine.core.judged_notes.contains_key(&NoteId(3)));
}

/// O15-2: a negative judge time (a negative input offset before the start, or after a negative BPM
/// reversal) on a lane in its free slots. OpenLR2: an EMPTY POOR inside the early EMPTY POOR
/// width, nothing before it, and never a chain of BADs.
fn free_slot_lane() -> (JudgeEngine, PlayableChart) {
    let mut chart = chart_with_mine(TimeUs(500_000), 8.0);
    chart.total_notes = 1_000;
    let mut engine = legacy_engine();
    engine.set_legacy_inline_mines(true);
    for ms in 0..=501 {
        engine.process_legacy_lane_poll(&chart, Lane::Key1, TimeUs(ms * 1_000), false, false);
    }
    (engine, chart)
}

#[test]
fn o15_2a_a_press_at_a_negative_judge_time_gives_one_empty_poor_in_the_free_slots() {
    let (mut engine, chart) = free_slot_lane();
    let press = InputEvent { time: TimeUs(600_000), ..press_at(TimeUs(600_000)) };
    // Judge time -300 ms: 299 ms before the slot (-1 ms), inside the 1000 ms EMPTY POOR width.
    let outcome = engine.process_input_at(&chart, press, TimeUs(-300_000), false);
    let judged: Vec<_> = outcome.events.iter().map(|e| (e.judge, e.side)).collect();
    assert_eq!(judged, vec![(Judge::EmptyPoor, TimingSide::Fast)], "{:?}", outcome.events);
    // The slot was not used: a press at 1 ms still hits the first slot, as a PGREAT.
    let later = engine.process_input_at(&chart, press, TimeUs(1_000), false);
    let judged: Vec<_> = later.events.iter().map(|e| e.judge).collect();
    assert_eq!(judged, vec![Judge::PGreat]);
}

#[test]
fn o15_2b_a_press_before_the_empty_poor_width_does_nothing() {
    let (mut engine, chart) = free_slot_lane();
    let press = InputEvent { time: TimeUs(600_000), ..press_at(TimeUs(600_000)) };
    let outcome = engine.process_input_at(&chart, press, TimeUs(-1_500_000), false);
    assert!(outcome.events.is_empty(), "{:?}", outcome.events);
}

/// The ms of a negative judge time truncate toward zero, as the `int` of OpenLR2: -1.5 ms is -1.
#[test]
fn o15_2c_a_negative_judge_time_truncates_toward_zero() {
    let (mut engine, chart) = free_slot_lane();
    let press = InputEvent { time: TimeUs(600_000), ..press_at(TimeUs(600_000)) };
    let outcome = engine.process_input_at(&chart, press, TimeUs(-1_500), false);
    assert_eq!(outcome.events.len(), 1);
    // timing -1, slot -1: offset 0, a PGREAT on time.
    assert_eq!((outcome.events[0].judge, outcome.events[0].delta), (Judge::PGreat, TimeUs(0)));
}

/// O15-4: the miss keysound of a note settled by a press is stamped with the event time of the
/// press (the clock), not the judge time (folded back by a negative BPM).
#[test]
fn o15_4_a_press_settles_a_miss_with_the_event_time() {
    let mut chart = chart_with_tap(TimeUs(1_000_000));
    chart.lane_notes[Lane::Key1.index()][0].sound = Some(SoundId(1));
    let mut engine = legacy_engine();
    let press = press_at(TimeUs(500_000));
    // Judge time 2000 ms (the note is 1000 ms late), event time 500 ms.
    // (`process_input_at` stamps the event time on the outcome afterwards, so the press path is
    // called as it is: judge time in the input, event time apart.)
    let judged_press = InputEvent { time: TimeUs(2_000_000), ..press };
    let outcome = engine.process_press(&chart, judged_press, press.time, true);
    let miss: Vec<_> = outcome
        .keysounds
        .iter()
        .filter(|k| k.trigger == KeySoundTrigger::Miss)
        .map(|k| k.time)
        .collect();
    assert_eq!(miss, vec![TimeUs(500_000)], "{:?}", outcome.keysounds);
}

/// O15-2d: the BAD recursion into the free slots needs `abs(timing + 1)` inside the BAD width,
/// also for a negative time: a BAD at -300 ms (299 ms from the slot) does not continue there.
#[test]
fn o15_2d_a_bad_at_a_negative_time_does_not_recurse_into_the_free_slots() {
    let mut chart = chart_with_tap(TimeUs(-450_000));
    chart.total_notes = 1_000;
    let mut engine = legacy_engine();
    engine.set_legacy_inline_mines(true);
    let outcome = engine.process_input_at(
        &chart,
        InputEvent { time: TimeUs(600_000), ..press_at(TimeUs(600_000)) },
        TimeUs(-300_000),
        false,
    );
    let judged: Vec<_> = outcome.events.iter().map(|e| e.judge).collect();
    assert_eq!(judged, vec![Judge::Bad], "{judged:?}");
}

/// O16-1: the seek cursor of a lane. For a lane sorted by time it is the partition point, as it
/// was; for a stored order that goes back in time it is the first note not before the target, so
/// a note at the target (an LN end stored before later-timed notes) is never skipped.
#[test]
fn the_seek_cursor_equals_the_partition_point_on_a_sorted_lane() {
    let mut chart = chart_with_tap(TimeUs(1_000_000));
    let times = [1_000_000, 2_000_000, 2_000_000, 3_000_000];
    let lane = Lane::Key1.index();
    chart.lane_notes[lane] = times
        .iter()
        .enumerate()
        .map(|(index, &time)| NoteEvent {
            id: NoteId(index as u32),
            time: TimeUs(time),
            ..chart.lane_notes[lane][0].clone()
        })
        .collect();
    for target in [-1, 0, 999_999, 1_000_000, 1_000_001, 2_000_000, 2_500_000, 3_000_000, 4_000_000]
    {
        let expected = chart.lane_notes[lane].partition_point(|note| note.time < TimeUs(target));
        assert_eq!(
            chart.first_note_index_at_or_after(Lane::Key1, TimeUs(target)),
            expected,
            "{target}"
        );
    }
    // 2002 before 2002.25 and 2001.5 (the stored order of OpenLR2's sub-millisecond neighbours).
    let mut unsorted = chart.clone();
    let template = unsorted.lane_notes[lane][0].clone();
    unsorted.lane_notes[lane] = [1_000_000, 2_002_000, 2_002_250, 2_001_500, 2_004_000]
        .iter()
        .enumerate()
        .map(|(index, &time)| NoteEvent {
            id: NoteId(index as u32),
            time: TimeUs(time),
            ..template.clone()
        })
        .collect();
    assert_eq!(unsorted.first_note_index_at_or_after(Lane::Key1, TimeUs(2_002_000)), 1);
    assert_eq!(unsorted.first_note_index_at_or_after(Lane::Key1, TimeUs(2_001_000)), 1);
    assert_eq!(unsorted.first_note_index_at_or_after(Lane::Key1, TimeUs(2_003_000)), 4);
    assert_eq!(unsorted.first_note_index_at_or_after(Lane::Key1, TimeUs(5_000_000)), 5);
}
