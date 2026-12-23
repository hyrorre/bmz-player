use super::*;

fn chart(mode: LongNoteMode) -> PlayableChart {
    let mut chart = ln_chart_with_start_sound_and_end_sound(Some(SoundId(8)));
    chart.long_notes[0].mode = Some(mode);
    chart.lane_notes[Lane::Key1.index()][1].layered_sounds.push(SoundId(9));
    chart
}

fn tail_sounds(audio: &TestAudio) -> Vec<SoundId> {
    audio.scheduled.iter().map(|sound| sound.sound_id).filter(|id| *id != SoundId(7)).collect()
}

#[test]
fn charge_end_plays_all_layers_once_on_release_including_early_bad() {
    for mode in [LongNoteMode::Cn, LongNoteMode::Hcn] {
        for time in [100_000, 940_000, 1_000_000] {
            let mut session = session_with_autoplay(chart(mode));
            session.autoplay = None;
            let mut audio = TestAudio::default();
            process_session_input(&mut session, human_press(TimeUs(0)));
            schedule_keysounds(&mut session, &mut audio);
            audio.scheduled.clear();
            let events = process_session_input(&mut session, human_release(TimeUs(time)));
            assert_eq!(events.iter().filter(|event| event.affects_score).count(), 1);
            schedule_keysounds(&mut session, &mut audio);
            assert_eq!(tail_sounds(&audio), [SoundId(8), SoundId(9)]);
            audio.scheduled.clear();
            process_session_input(&mut session, human_release(TimeUs(time + 1)));
            process_misses(&mut session, TimeUs(1_500_000));
            schedule_keysounds(&mut session, &mut audio);
            assert!(tail_sounds(&audio).is_empty());
        }
    }
}

#[test]
fn charge_end_miss_is_silent_with_or_without_a_captured_head() {
    for mode in [LongNoteMode::Cn, LongNoteMode::Hcn] {
        for press in [false, true] {
            let mut session = session_with_autoplay(chart(mode));
            session.autoplay = None;
            if press {
                process_session_input(&mut session, human_press(TimeUs(0)));
            }
            process_misses(&mut session, TimeUs(1_500_000));
            let mut audio = TestAudio::default();
            schedule_keysounds(&mut session, &mut audio);
            assert!(tail_sounds(&audio).is_empty());
        }
    }
}

fn scratch_hold(lane: Lane, mode: LongNoteMode) -> PlayableChart {
    let mut chart = chart_with_hcn_long_note();
    if lane == Lane::Scratch2 {
        chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14);
    }
    let notes = std::mem::take(&mut chart.lane_notes[Lane::Key1.index()]);
    chart.lane_notes[lane.index()] = notes
        .into_iter()
        .map(|mut note| {
            note.lane = lane;
            note
        })
        .collect();
    chart.long_notes[0].lane = lane;
    chart.long_notes[0].mode = Some(mode);
    chart.end_time = TimeUs(2_000_000);
    chart
}

#[test]
fn skin_press_judgements_include_a_bss_reverse_even_outside_the_bad_window() {
    for lane in [Lane::Scratch, Lane::Scratch2] {
        for mode in [LongNoteMode::Cn, LongNoteMode::Hcn] {
            for (time, expected) in [(100_000, Judge::Poor), (1_000_000, Judge::PGreat)] {
                let mut session = session_with_autoplay(scratch_hold(lane, mode));
                session.autoplay = None;
                let head = InputEvent {
                    lane,
                    scratch_direction: Some(ScratchDirection::Up),
                    ..human_press(TimeUs(0))
                };
                process_session_input(&mut session, head);
                let reverse = InputEvent {
                    time: TimeUs(time),
                    scratch_direction: Some(ScratchDirection::Down),
                    ..head
                };
                let index = session.pending_skin_events.len();
                let events = process_session_input(&mut session, reverse);
                let tail = events.iter().find(|event| event.note_id == Some(NoteId(2))).unwrap();
                assert_eq!(tail.judge, expected);
                assert_eq!(session.score.ex_score(), if expected == Judge::Poor { 2 } else { 4 });
                let event = &session.pending_skin_events[index];
                assert_eq!(event.kind, SkinRuntimeEventKind::Input(reverse));
                assert_eq!(event.press_judgement, Some((expected, tail.side)), "{lane:?} {mode:?}");
            }
        }
    }
}

#[test]
fn skin_press_judgements_exclude_display_only_bss_grades() {
    let lane = Lane::Scratch2;
    let mut session = session_with_autoplay(scratch_hold(lane, LongNoteMode::Cn));
    session.autoplay = None;
    session.display_only_lane_mask[lane.index()] = true;
    for (time, direction) in [(0, ScratchDirection::Up), (100_000, ScratchDirection::Down)] {
        let input =
            InputEvent { lane, scratch_direction: Some(direction), ..human_press(TimeUs(time)) };
        let events = process_session_input(&mut session, input);
        assert_eq!(events.len(), 1);
        assert!(!events[0].affects_score);
    }
    assert_eq!(session.score.ex_score(), 0);
    assert!(session.pending_skin_events.iter().all(|event| event.press_judgement.is_none()));
}

#[test]
fn skin_press_judgements_exclude_an_automatic_hln_end_at_the_same_time() {
    let mut session = session_with_autoplay(chart(LongNoteMode::Hln));
    session.autoplay = None;
    process_session_input(&mut session, human_press(TimeUs(0)));
    let index = session.pending_skin_events.len();
    let events = process_session_input(&mut session, human_press(TimeUs(1_000_000)));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].judge, Judge::PGreat);
    assert_eq!(session.score.ex_score(), 2);
    assert_eq!(session.pending_skin_events[index].press_judgement, None);
}

#[test]
fn charge_end_judgements_do_not_feed_visual_offset_auto_adjust() {
    let press = human_press(TimeUs(2_000));
    let release = human_release(TimeUs(1_008_000));
    let scratch_press =
        InputEvent { lane: Lane::Scratch, scratch_direction: Some(ScratchDirection::Up), ..press };
    let scratch_reverse = InputEvent {
        time: release.time,
        scratch_direction: Some(ScratchDirection::Down),
        ..scratch_press
    };

    for mode in [LongNoteMode::Cn, LongNoteMode::Hcn] {
        for (chart, head, tail) in [
            (chart(mode), press, release),
            (scratch_hold(Lane::Scratch, mode), scratch_press, scratch_reverse),
        ] {
            let mut session = session_with_autoplay(chart);
            session.autoplay = None;
            session.input_offset_auto_adjust = Some(InputOffsetAutoAdjustState::default());

            session.conditional.pending_inputs.push(head);
            session.audio_clock.pause_at(head.time);
            process_human_inputs(&mut session);
            let head_sample = Some(InputOffsetAutoAdjustState { sum_delta_us: 2_000, count: 1 });
            assert_eq!(session.input_offset_auto_adjust, head_sample, "{mode:?} {head:?}");

            session.conditional.pending_inputs.push(tail);
            session.audio_clock.pause_at(tail.time);
            let events = process_human_inputs(&mut session);
            assert!(
                events.iter().any(|event| {
                    event.note_id == Some(NoteId(2)) && event.judge == Judge::PGreat
                })
            );
            assert_eq!(session.score.ex_score(), 4);
            assert_eq!(session.input_offset_auto_adjust, head_sample, "{mode:?} {tail:?}");
        }
    }
}

#[test]
fn ln_and_hln_auto_adjust_samples_the_press_once_for_each_rule() {
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        for mode in [LongNoteMode::Ln, LongNoteMode::Hln] {
            for head_error in [-2_000, 2_000] {
                for early_release_by in [0, 1_000, 10_000] {
                    let mut chart = chart(mode);
                    let start = TimeUs(10_000);
                    let end = chart.long_notes[0].end_time;
                    chart.long_notes[0].start_time = start;
                    chart.lane_notes[Lane::Key1.index()][0].time = start;
                    let mut session = session_with_autoplay(chart);
                    session.autoplay = None;
                    session.rule_mode = rule;
                    session.judge =
                        JudgeEngine::new_with_rule_mode(session.base_judge_window, rule)
                            .with_chart_index(session.chart.clone());
                    session.input_offset_auto_adjust = Some(InputOffsetAutoAdjustState::default());

                    let press = human_press(TimeUs(start.0 + head_error));
                    process_session_input(&mut session, press);
                    let expected =
                        Some(InputOffsetAutoAdjustState { sum_delta_us: head_error, count: 1 });
                    assert_eq!(session.score.past_notes, 0);
                    assert_eq!(session.input_offset_auto_adjust, expected, "{rule:?} {mode:?}");

                    if early_release_by > 0 {
                        let release = human_release(TimeUs(end.0 - early_release_by));
                        process_session_input(&mut session, release);
                        assert_eq!(session.input_offset_auto_adjust, expected, "{rule:?} {mode:?}");
                    }

                    let after_end = TimeUs(end.0 + 1_000);
                    let unrelated_press = InputEvent { lane: Lane::Key2, ..human_press(after_end) };
                    let events = process_session_input(&mut session, unrelated_press);
                    if mode == LongNoteMode::Hln && early_release_by == 0 {
                        assert!(events.iter().any(|event| event.affects_score));
                    }
                    process_misses(&mut session, after_end);
                    assert_eq!(session.score.past_notes, 1, "{rule:?} {mode:?}");
                    assert_eq!(session.input_offset_auto_adjust, expected, "{rule:?} {mode:?}");
                }
            }
        }
    }
}

#[test]
fn autoplay_scratch_hold_releases_once_at_the_tail() {
    for lane in [Lane::Scratch, Lane::Scratch2] {
        for mode in [LongNoteMode::Ln, LongNoteMode::Cn, LongNoteMode::Hcn, LongNoteMode::Hln] {
            let mut session = session_with_autoplay(scratch_hold(lane, mode));
            let mut audio = TestAudio::default();
            let mut edges = Vec::new();
            for t in [0, AUTO_KEYBEAM_DURATION_US, 999_999, 1_000_000, 1_100_000] {
                session.audio_clock.pause_at(TimeUs(t));
                let frame = advance_session_frame(&mut session, &mut audio);
                edges.extend(frame.skin_events.iter().filter_map(|event| match &event.kind {
                    SkinRuntimeEventKind::Input(input) => {
                        Some((input.kind, input.time, input.scratch_direction))
                    }
                    _ => None,
                }));
                if t < 1_000_000 {
                    assert_eq!(
                        session.lane_keyon_started_at[lane.index()],
                        Some(TimeUs(0)),
                        "{lane:?} {mode:?} {t}"
                    );
                }
            }
            assert_eq!(
                edges,
                [
                    (InputKind::Press, TimeUs(0), Some(ScratchDirection::Down)),
                    (InputKind::Release, TimeUs(1_000_000), Some(ScratchDirection::Down)),
                ],
                "{lane:?} {mode:?}"
            );
            assert_eq!(session.lane_keyoff_started_at[lane.index()], Some(TimeUs(1_000_000)));
            assert!(session.lane_auto_release_at[lane.index()].is_none());
            assert!(!session.lane_key_hold[lane.index()].is_held());
            assert_eq!(session.score.ex_score(), session.scored_total_notes * 2);
        }
    }
}

#[test]
fn autoplay_scratch_hold_keeps_an_overlapping_hln_pressed_until_its_own_tail() {
    let lane = Lane::Scratch;
    let mut chart = scratch_hold(lane, LongNoteMode::Hln);
    let notes = &mut chart.lane_notes[lane.index()];
    let mut pair = chart.long_notes[0].clone();
    pair.start_time = TimeUs(500_000);
    pair.end_time = TimeUs(1_500_000);
    pair.start_note_id = NoteId(3);
    pair.end_note_id = NoteId(4);
    notes.push(NoteEvent { id: pair.end_note_id, time: pair.end_time, ..notes[1].clone() });
    notes
        .insert(1, NoteEvent { id: pair.start_note_id, time: pair.start_time, ..notes[0].clone() });
    chart.long_notes.push(pair);
    chart.total_notes = 2;

    // Branch changes preserve the processed prefix. Seeking past a head
    // restores its hold without inventing a press or taking the next hold's tail.
    let mut auto = AutoplayController::default();
    let split = TimeUs(250_000);
    let end = TimeUs(1_500_000);
    let first = auto.poll_until(&chart, split)[0].scratch_direction;
    auto.rebind_chart(&chart, &chart);
    let edges = auto.poll_until(&chart, end);
    assert_eq!(edges[1].scratch_direction, first);
    assert_eq!(edges[2].scratch_direction, edges[0].scratch_direction);
    auto.skip_before(&chart, split);
    let edges = auto.poll_until(&chart, end);
    assert_eq!(edges[1].scratch_direction, None);
    assert_eq!(edges[2].scratch_direction, edges[0].scratch_direction);

    let mut session = session_with_autoplay(chart);
    let mut audio = TestAudio::default();
    session.audio_clock.pause_at(TimeUs(1_000_000));
    advance_session_frame(&mut session, &mut audio);
    assert_eq!(session.score.ex_score(), 2);
    assert!(session.lane_key_hold[lane.index()].is_held());
    session.audio_clock.pause_at(TimeUs(1_500_000));
    advance_session_frame(&mut session, &mut audio);
    assert_eq!(session.score.ex_score(), 4);
    assert_eq!(session.lane_keyoff_started_at[lane.index()], Some(TimeUs(1_500_000)));
}

#[test]
fn autoplay_scratch_hold_between_quick_taps_has_no_stale_direction_or_reverse_suppression() {
    let lane = Lane::Scratch;
    for mode in [LongNoteMode::Cn, LongNoteMode::Hcn] {
        let mut chart = scratch_hold(lane, mode);
        let notes = &mut chart.lane_notes[lane.index()];
        let tap = NoteEvent { id: NoteId(3), kind: NoteKind::Tap, ..notes[0].clone() };
        notes[0].time = TimeUs(40_000);
        notes.insert(0, tap.clone());
        notes.push(NoteEvent {
            id: NoteId(4),
            time: TimeUs(1_020_000),
            tick: ChartTick(196),
            ..tap
        });
        chart.long_notes[0].start_time = TimeUs(40_000);
        chart.total_notes = 4;
        let mut session = session_with_autoplay(chart);
        session.autoplay = Some(AutoplayController::for_lanes(&[lane]));
        let mut audio = TestAudio::default();
        session.audio_clock.pause_at(TimeUs(1_000_000));
        let frame = advance_session_frame(&mut session, &mut audio);
        let releases: Vec<_> = frame
            .skin_events
            .iter()
            .filter_map(|event| match &event.kind {
                SkinRuntimeEventKind::Input(input) if input.kind == InputKind::Release => {
                    Some((input.time, input.scratch_direction))
                }
                _ => None,
            })
            .collect();
        assert_eq!(releases, [(TimeUs(1_000_000), Some(ScratchDirection::Up))]);
        assert_eq!(session.lane_keyoff_started_at[lane.index()], Some(TimeUs(1_000_000)));
        session.audio_clock.pause_at(TimeUs(1_020_000));
        advance_session_frame(&mut session, &mut audio);
        assert_eq!(session.score.ex_score(), 8);
        assert_eq!(session.lane_key_hold[lane.index()].direction, Some(ScratchDirection::Down));
    }
}

#[test]
fn charge_end_autoplay_and_auto_keysound_play_each_layer_once() {
    for mode in [LongNoteMode::Cn, LongNoteMode::Hcn] {
        for auto_keysound in [false, true] {
            let mut chart = chart(mode);
            chart.lane_notes[Lane::Key1.index()][1].time = TimeUs(50_000);
            chart.long_notes[0].end_time = TimeUs(50_000);
            let mut session = session_with_autoplay(chart);
            session.audio_mix.auto_keysound = auto_keysound;
            let mut audio = TestAudio::default();
            advance_session_frame(&mut session, &mut audio);
            process_autoplay_inputs(&mut session, TimeUs(50_000));
            schedule_keysounds(&mut session, &mut audio);
            assert_eq!(tail_sounds(&audio), [SoundId(8), SoundId(9)]);
        }
    }
}
