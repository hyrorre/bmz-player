use super::*;

fn chart() -> PlayableChart {
    let mut chart = chart_with_long_start(TimeUs(0), TimeUs(1_000_000));
    chart.long_notes[0].mode = Some(LongNoteMode::Hln);
    chart
}

#[test]
fn unjudged_scratch_edge_counts_only_a_scoring_hln_deadline() {
    for inner in [false, true] {
        let mut chart = chart_with_lane_long_start(Lane::Scratch, TimeUs(0), TimeUs(1_000_000));
        chart.long_notes[0].mode = Some(LongNoteMode::Hln);
        if inner {
            chart.metadata.free_zones.push(bmz_chart::model::FreeZone {
                note_id: NoteId(3),
                lane: Lane::Scratch,
                start_tick: Default::default(),
                start_sub_tick: 0,
                end_tick: Default::default(),
                end_sub_tick: 0,
                start_time: TimeUs(0),
                end_time: TimeUs(1_500_000),
                inner_notes: vec![NoteId(1), NoteId(2)],
            });
        }
        let window =
            crate::judge::window::note_judge_window_for_rule_mode(RuleKeyMode::K7, RuleMode::Lr2);
        let mut engine = JudgeEngine::new_with_rule_mode(window, RuleMode::Lr2);
        let edge = press_lane_at(Lane::Scratch, TimeUs(200_800));
        let missed = engine.process_unjudged_hold_edge(&chart, edge);
        assert_eq!(missed.events.len(), usize::from(!inner));
        assert_eq!(engine.legacy_poll().unwrap().legacy.note_current[0], u32::from(!inner));
        assert!(engine.advance_hln(&chart, TimeUs(201_000)).events.is_empty());
    }
}

fn overlapping_hln_chart(lane: Lane) -> PlayableChart {
    let mut chart = chart_with_lane_long_start(lane, TimeUs(0), TimeUs(1_000_000));
    chart.long_notes[0].mode = Some(LongNoteMode::Hln);
    let mut second = chart.long_notes[0].clone();
    second.start_note_id = NoteId(3);
    second.end_note_id = NoteId(4);
    second.start_time = TimeUs(500_000);
    second.end_time = TimeUs(1_500_000);
    let mut head = chart.lane_notes[lane.index()][0].clone();
    head.id = NoteId(3);
    head.time = second.start_time;
    let mut tail = chart.lane_notes[lane.index()][1].clone();
    tail.id = NoteId(4);
    tail.time = second.end_time;
    chart.lane_notes[lane.index()].extend([head, tail]);
    chart.lane_notes[lane.index()].sort_by_key(|note| note.time);
    chart.long_notes.push(second);
    chart.total_notes = 2;
    chart.end_time = TimeUs(1_500_000);
    chart
}

#[test]
fn regrabbing_the_second_hln_does_not_also_hit_a_tap() {
    use ScratchDirection::{Down, Up};
    let lane = Lane::Scratch;
    let mut chart = overlapping_hln_chart(lane);
    let notes = &mut chart.lane_notes[lane.index()];
    notes.insert(
        2,
        NoteEvent { id: NoteId(5), time: TimeUs(700_000), kind: NoteKind::Tap, ..notes[0].clone() },
    );
    chart.total_notes += 1;
    let edge = |time, kind, direction| InputEvent {
        kind,
        scratch_direction: Some(direction),
        ..press_lane_at(lane, TimeUs(time))
    };
    // A nonzero test margin isolates the second pair's grace period. With the
    // standard zero scratch margin the same press is available for the tap.
    for margin in [0, 200_000] {
        let mut set = JudgeWindows::uniform(windows());
        set.long_scratch_release_margin_us = margin;
        let mut engine = JudgeEngine::new_with_window_set(set, RuleMode::Beatoraja);
        engine.process_input(&chart, edge(0, InputKind::Press, Up));
        engine.process_input(&chart, edge(500_000, InputKind::Press, Down));
        engine.process_input(&chart, edge(600_000, InputKind::Release, Down));
        let pending: Vec<_> =
            engine.core.active_longs(lane).map(|a| a.pending_release.is_some()).collect();
        if margin > 0 {
            assert_eq!(pending, [false, true]);
        } else {
            assert_eq!(pending, [false]);
        }
        let press = engine.process_input(&chart, edge(700_000, InputKind::Press, Down));
        assert_eq!(press.events.iter().any(|e| e.note_id == Some(NoteId(5))), margin == 0);
        assert!(engine.core.active_longs(lane).all(|a| a.pending_release.is_none()));
        if margin > 0 {
            let end = engine.process_misses(&chart, TimeUs(1_500_000));
            assert!(
                end.events.iter().any(|e| e.note_id == Some(NoteId(3)) && e.judge == Judge::PGreat)
            );
            assert!(
                end.events.iter().any(|e| e.note_id == Some(NoteId(5)) && e.judge == Judge::Poor)
            );
        }
    }
}

#[test]
fn hln_overlapping_bodies_keep_independent_pending_scores_and_counters() {
    let chart = overlapping_hln_chart(Lane::Key1);
    let mut engine = JudgeEngine::new(windows());
    engine.process_input(&chart, press_at(TimeUs(0)));
    let second_head = engine.process_input(&chart, press_at(TimeUs(500_000)));
    assert_eq!(second_head.events.len(), 1);
    assert!(!second_head.events[0].affects_score);
    assert!(engine.core.lanes[Lane::Key1.index()].active_long.is_none());
    assert_eq!(engine.core.active_longs(Lane::Key1).count(), 2);
    assert_eq!(engine.core.representative_long(Lane::Key1).unwrap().start_note_id, NoteId(1));
    let first_end = engine.process_misses(&chart, TimeUs(1_000_000));
    assert_eq!(first_end.events[0].note_id, Some(NoteId(1)));
    assert_eq!(engine.core.representative_long(Lane::Key1).unwrap().start_note_id, NoteId(3));
    let released = engine.process_input(&chart, release_at(TimeUs(1_450_000)));
    assert_eq!(released.events.len(), 1);
    assert_eq!(released.events[0].note_id, Some(NoteId(3)));
    assert_eq!(released.events[0].judge, Judge::Good);
}

#[test]
fn hln_scratch_reverse_has_no_bss_judgement_or_suppression() {
    let mut chart = chart_with_lane_long_start(Lane::Scratch, TimeUs(0), TimeUs(1_000_000));
    chart.long_notes[0].mode = Some(LongNoteMode::Hln);
    let mut engine = JudgeEngine::new(windows());
    let mut down = press_lane_at(Lane::Scratch, TimeUs(0));
    down.scratch_direction = Some(ScratchDirection::Down);
    engine.process_input(&chart, down);
    let mut up = down;
    up.time = TimeUs(500_000);
    up.scratch_direction = Some(ScratchDirection::Up);
    assert!(engine.process_input(&chart, up).events.is_empty());
    let mut release = down;
    release.kind = InputKind::Release;
    release.time = TimeUs(600_000);
    let out = engine.process_input(&chart, release);
    assert_eq!(out.events[0].judge, Judge::Bad);
    assert!(engine.hln_body_state(0, TimeUs(600_000)).unwrap().0);
    assert!(engine.core.lanes[Lane::Scratch.index()].scratch_press_suppression.is_none());
}

#[test]
fn hln_defers_one_score_until_end_and_ticks_strictly_after_200ms() {
    let chart = chart();
    let mut engine = JudgeEngine::new(windows());
    let head = engine.process_input(&chart, press_at(TimeUs(0)));
    assert_eq!(head.events.len(), 1);
    assert!(!head.events[0].affects_score);
    assert!(engine.process_misses(&chart, TimeUs(200_000)).hold_ticks.is_empty());
    let tick = engine.process_misses(&chart, TimeUs(200_001));
    assert_eq!(tick.hold_ticks.len(), 1);
    assert!(tick.hold_ticks[0].increase);
    let end = engine.process_misses(&chart, TimeUs(1_000_000));
    assert_eq!(end.hold_ticks.len(), 3);
    assert_eq!(end.events.len(), 1);
    assert_eq!(end.events[0].note_id, Some(NoteId(1)));
    assert_eq!(end.events[0].judge, Judge::PGreat);
    assert_eq!(end.events[0].time, TimeUs(1_000_000));
    assert!(engine.process_input(&chart, release_at(TimeUs(1_000_000))).events.is_empty());
    assert!(engine.is_exhausted(&chart));
}

#[test]
fn hln_body_holds_until_all_sources_in_a_lane_release() {
    let chart = chart();
    let mut engine = JudgeEngine::new(windows());
    engine.process_input(&chart, press_at(TimeUs(0)));
    engine.process_input(&chart, press_at(TimeUs(50_000)));
    let first_release = engine.process_input(&chart, release_at(TimeUs(100_000)));
    assert!(first_release.hold_sounds.is_empty());
    assert!(engine.hln_body_state(0, TimeUs(100_000)).unwrap().0);
    let last_release = engine.process_input(&chart, release_at(TimeUs(150_000)));
    assert_eq!(last_release.hold_sounds.len(), 1);
    assert!(!last_release.hold_sounds[0].audible);
    assert!(!engine.hln_body_state(0, TimeUs(150_000)).unwrap().0);
}

#[test]
fn hln_counts_the_full_duration_when_a_tick_coincides_with_tail() {
    let mut chart = chart_with_long_start(TimeUs(0), TimeUs(200_001));
    chart.long_notes[0].mode = Some(LongNoteMode::Hln);
    let mut engine = JudgeEngine::new(windows());
    engine.process_input(&chart, press_at(TimeUs(0)));
    let end = engine.process_misses(&chart, TimeUs(200_001));
    assert_eq!(end.hold_ticks.len(), 1);
    assert_eq!(end.events.len(), 1);
}

#[test]
fn hln_combines_head_and_release_as_ln() {
    let chart = chart();
    let mut engine = JudgeEngine::new(windows());
    engine.process_input(&chart, press_at(TimeUs(30_000)));
    let release = engine.process_input(&chart, release_at(TimeUs(940_000)));
    assert_eq!(release.events.len(), 1);
    assert_eq!(release.events[0].judge, Judge::Good);
    assert_eq!(release.events[0].delta, TimeUs(-60_000));
    assert!(release.keysounds.is_empty());
    assert_eq!(release.hold_sounds.len(), 1);
    assert!(!release.hold_sounds[0].audible);
    assert!(!engine.is_exhausted(&chart));
    let tail = engine.process_misses(&chart, TimeUs(1_000_000));
    assert!(tail.events.is_empty());
    assert_eq!(tail.keysounds[0].note_id, NoteId(2));
}

#[test]
fn hln_regrab_changes_body_without_rescoring_or_empty_poor() {
    let chart = chart();
    let mut engine = JudgeEngine::new(windows());
    engine.process_input(&chart, press_at(TimeUs(0)));
    let release = engine.process_input(&chart, release_at(TimeUs(100_000)));
    assert_eq!(release.events[0].judge, Judge::Bad);
    let regrab = engine.process_input(&chart, press_at(TimeUs(150_000)));
    assert!(regrab.events.is_empty());
    assert!(regrab.consumed_input);
    assert!(regrab.hold_sounds[0].audible);
    assert!(regrab.hold_sounds[0].start_at.is_none());
    // +100ms -50ms +150ms = +200ms; strict boundary, no tick yet.
    assert!(engine.process_misses(&chart, TimeUs(300_000)).hold_ticks.is_empty());
    let tick = engine.process_misses(&chart, TimeUs(300_001));
    assert_eq!(tick.hold_ticks.len(), 1);
    assert!(tick.hold_ticks[0].increase);
    assert!(engine.process_misses(&chart, TimeUs(1_100_000)).events.is_empty());
}

#[test]
fn hln_head_miss_is_single_poor_and_recovery_uses_original_sample_position() {
    let chart = chart();
    let mut engine = JudgeEngine::new(windows());
    let missed = engine.process_misses(&chart, TimeUs(500_000));
    assert_eq!(missed.events.len(), 1);
    assert_eq!(missed.events[0].judge, Judge::Poor);
    assert_eq!(missed.events[0].time, TimeUs(120_001));
    assert_eq!(missed.hold_ticks.len(), 1);
    assert!(!missed.hold_ticks[0].increase);
    let regrab = engine.process_input(&chart, press_at(TimeUs(600_000)));
    assert!(regrab.events.is_empty());
    assert_eq!(regrab.hold_sounds[0].start_at, Some(TimeUs(0)));
    assert!(engine.process_misses(&chart, TimeUs(1_000_000)).events.is_empty());
}

#[test]
fn hln_early_capture_never_accumulates_before_chart_start() {
    let chart = chart();
    let mut engine = JudgeEngine::new(windows());
    engine.process_input(&chart, press_at(TimeUs(-100_000)));
    assert!(engine.process_misses(&chart, TimeUs(200_000)).hold_ticks.is_empty());
    assert_eq!(engine.process_misses(&chart, TimeUs(200_001)).hold_ticks.len(), 1);
}

#[test]
fn hln_release_grace_uses_fixed_deadline_even_without_intermediate_frames() {
    for (regrab, expected) in [(299_999, Judge::PGreat), (300_000, Judge::Bad)] {
        let chart = chart();
        let mut windows = JudgeWindows::uniform(windows());
        windows.long_note_release_margin_us = 200_000;
        let mut engine = JudgeEngine::new_with_window_set(windows, RuleMode::Beatoraja);
        engine.process_input(&chart, press_at(TimeUs(0)));
        assert!(engine.process_input(&chart, release_at(TimeUs(100_000))).events.is_empty());
        let mut events = engine.process_input(&chart, press_at(TimeUs(regrab))).events;
        events.extend(engine.process_misses(&chart, TimeUs(1_000_000)).events);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].judge, expected);
    }
}

#[test]
fn hln_bad_consumes_head_even_in_9k() {
    let chart = chart();
    let mut engine = JudgeEngine::new_with_window_set_algorithm_and_keymode(
        JudgeWindows::uniform(windows()),
        RuleMode::Beatoraja,
        JudgeAlgorithm::Combo,
        RuleKeyMode::K9,
    );
    let first = engine.process_input(&chart, press_at(TimeUs(-100_000)));
    assert!(!first.events[0].affects_score);
    assert!(engine.process_input(&chart, press_at(TimeUs(0))).events.is_empty());
    let end = engine.process_misses(&chart, TimeUs(1_000_000));
    assert_eq!(end.events.len(), 1);
    assert_eq!(end.events[0].judge, Judge::Bad);
}

#[test]
fn hln_viewer_seek_restores_pending_head_without_retroactive_ticks() {
    let chart = chart();
    let mut engine = JudgeEngine::new(windows());
    engine.skip_before(&chart, TimeUs(600_000));
    assert!(engine.is_note_started(chart.long_notes[0].start_note_id));
    assert!(engine.core.lanes[Lane::Key1.index()].active_long.is_none());
    assert!(engine.core.representative_long(Lane::Key1).is_some());
    assert!(engine.process_misses(&chart, TimeUs(800_000)).hold_ticks.is_empty());
    let end = engine.process_misses(&chart, TimeUs(1_000_000));
    assert_eq!(end.events.len(), 1);
    assert_eq!(end.events[0].judge, Judge::PGreat);
    assert_eq!(end.hold_ticks.len(), 1);
}

#[test]
fn hln_body_and_score_do_not_depend_on_frame_partition() {
    fn run(step: i64) -> (Vec<JudgementEvent>, Vec<crate::judge::model::HoldGaugeEvent>) {
        let chart = chart();
        let mut engine = JudgeEngine::new(windows());
        let inputs = [press_at(TimeUs(0)), release_at(TimeUs(350_000)), press_at(TimeUs(700_000))];
        let mut events = Vec::new();
        let mut ticks = Vec::new();
        let mut next_frame = step;
        for input in inputs {
            while next_frame < input.time.0 {
                let out = engine.process_misses(&chart, TimeUs(next_frame));
                events.extend(out.events);
                ticks.extend(out.hold_ticks);
                next_frame += step;
            }
            let out = engine.process_input(&chart, input);
            events.extend(out.events);
            ticks.extend(out.hold_ticks);
        }
        while next_frame < 1_100_000 {
            let out = engine.process_misses(&chart, TimeUs(next_frame));
            events.extend(out.events);
            ticks.extend(out.hold_ticks);
            next_frame += step;
        }
        let out = engine.process_misses(&chart, TimeUs(1_100_000));
        events.extend(out.events);
        ticks.extend(out.hold_ticks);
        (events, ticks)
    }
    assert_eq!(run(1_000), run(1_100_000));
    assert_eq!(run(16_667), run(1_100_000));
}

/// O13: LR2 judges one merged scratch edge, so a release while the other direction is held is
/// not judged; it still moves the hold. The last release leaves every direction up and ends the
/// HLN early, whichever direction started it.
#[test]
fn o13_lr2_hln_follows_a_release_the_poll_does_not_judge() {
    let window =
        crate::judge::window::note_judge_window_for_rule_mode(RuleKeyMode::K7, RuleMode::Lr2);
    for start in [ScratchDirection::Up, ScratchDirection::Down] {
        let other = match start {
            ScratchDirection::Up => ScratchDirection::Down,
            ScratchDirection::Down => ScratchDirection::Up,
        };
        let mut chart = chart_with_lane_long_start(Lane::Scratch, TimeUs(0), TimeUs(1_000_000));
        chart.long_notes[0].mode = Some(LongNoteMode::Hln);
        let mut engine = JudgeEngine::new_with_rule_mode(window, RuleMode::Lr2);
        let mut first = press_lane_at(Lane::Scratch, TimeUs(0));
        first.scratch_direction = Some(start);
        engine.process_input(&chart, first);
        let mut second = first;
        second.time = TimeUs(50_000);
        second.scratch_direction = Some(other);
        engine.process_input(&chart, second);
        // The release of the first direction is merged away: the HLN is still held.
        let mut merged = first;
        merged.kind = InputKind::Release;
        merged.time = TimeUs(100_000);
        let moved = engine.process_unjudged_hold_edge(&chart, merged);
        assert!(moved.events.is_empty() && !moved.consumed_input);
        assert!(engine.hln_body_state(0, TimeUs(100_000)).unwrap().0);
        // The release of the other direction ends the hold and the HLN, as an early release.
        let mut last = second;
        last.kind = InputKind::Release;
        last.time = TimeUs(150_000);
        let out = engine.process_input(&chart, last);
        assert_eq!(out.events.len(), 1, "{start:?}");
        assert_ne!(out.events[0].judge, Judge::PGreat, "{start:?}");
        assert!(!engine.hln_body_state(0, TimeUs(150_000)).unwrap().0);
    }
}
