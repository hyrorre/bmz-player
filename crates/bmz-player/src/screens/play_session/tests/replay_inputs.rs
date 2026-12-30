use super::*;
use bmz_core::input::ScratchDirection;
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::replay::{ReplayEvent, ReplayReadyHold};
use bmz_gameplay::replay::ReplayPress;
use bmz_gameplay::session::{SkinRuntimeEventKind, advance_session_frame};

#[test]
fn stopping_replay_keeps_the_last_press_in_either_direction_of_an_lr2_comparison() {
    use bmz_gameplay::session::PlayEndRequest;
    for (primary, comparison, when, at) in [
        (RuleMode::Beatoraja, RuleMode::Lr2, 1_000_000, 1_000_000),
        (RuleMode::Lr2, RuleMode::Beatoraja, 1_000_500, 1_000_999),
    ] {
        let mut chart = chart();
        chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
        chart.lane_notes[Lane::Key1.index()] =
            vec![note(1, Lane::Key1, 1_000_000), note(2, Lane::Key1, 2_000_000)];
        chart.total_notes = 2;
        chart.end_time = TimeUs(2_000_000);
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.play.rule_mode = primary;
        profile.play.additional_rules = vec![comparison];
        let replay = ReplayPlayer {
            recorded_rule_mode: Some(primary),
            ..ReplayPlayer::new(vec![press(Lane::Key1, when)])
        };
        let options = PlaySessionOptions {
            sample_rate: 1_000_000,
            compare_rules: true,
            replay_player: Some(replay),
            ..Default::default()
        };
        let mut s = build_game_session(Arc::new(chart), &profile, options);
        let mut audio = bmz_audio::engine::AudioEngine::new(1_000_000);
        s.audio_clock.pause_at(TimeUs(at));
        advance_session_frame(&mut s, &mut audio);
        assert_eq!(s.score.past_notes, 1);
        s.play_end.request(PlayEndRequest::ManualStop);
        s.audio_clock.pause_at(TimeUs(at + 1000));
        advance_session_frame(&mut s, &mut audio);
        let other = &s.comparisons[0];
        assert_eq!(other.session.rule_mode, comparison);
        assert!(other.interrupted);
        assert_eq!(other.session.score.past_notes, 1, "{primary:?}");
    }
}

pub(super) fn press(lane: Lane, time: i64) -> ReplayEvent {
    ReplayEvent {
        lane,
        time: TimeUs(time),
        kind: InputKind::Press,
        device_kind: Default::default(),
        applied_after: None,
        scratch_direction: None,
    }
}

#[test]
fn replay_comparison_uses_its_own_windows_and_matches_separate_playback() {
    use crate::screens::play_start::{PlayStartOptions, play_session_options_from_start};
    use bmz_gameplay::judge::window::JudgeWindowRates;

    let mut chart = chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    chart.metadata.start_note_margin = TimeUs(500_000);
    chart.lane_notes[Lane::Key1.index()].push(note(1, Lane::Key1, 1_000_000));
    chart.end_time = TimeUs(1_000_000);
    let chart = Arc::new(chart);
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.rule_mode = RuleMode::Lr2Oraja;
    profile.play.additional_rules = vec![RuleMode::Beatoraja, RuleMode::Dx];
    profile.play.show_replay_inputs = true;
    let mut windows =
        build_game_session(chart.clone(), &profile, Default::default()).base_judge_windows;
    windows.note.pgreat_us = 35_000;
    let mut evidence = bmz_chart::kaleid::KaleidPlayEvidence::default();
    evidence.options.insert("judge_windows".into(), serde_json::json!(windows));
    let replay = ReplayPlayer {
        recorded_rule_mode: Some(RuleMode::Beatoraja),
        judge_window_rates: Some(JudgeWindowRates { keys: [200; 3], ..Default::default() }),
        input_excludes_start_margin: true,
        kaleid: Some(evidence),
        ..ReplayPlayer::new(vec![press(Lane::Key1, 530_000)])
    };
    let options = play_session_options_from_start(
        &Default::default(),
        PlayStartOptions {
            replay_player: Some(replay.clone()),
            playback_rate_percent: 120,
            ..Default::default()
        },
    );
    let mut combined = build_game_session(chart.clone(), &profile, options.clone());
    let mut alone = build_game_session(
        chart.clone(),
        &profile,
        PlaySessionOptions { compare_rules: false, ..options.clone() },
    );
    let mut dx = build_game_session(
        chart,
        &profile,
        PlaySessionOptions {
            compare_rules: false,
            replay_player: Some(ReplayPlayer {
                recorded_rule_mode: Some(RuleMode::Dx),
                kaleid: None,
                judge_window_rates: None,
                ..replay
            }),
            ..options
        },
    );
    assert_eq!(combined.rule_mode, RuleMode::Beatoraja);
    assert_eq!(combined.comparisons.len(), 1);
    let other = &combined.comparisons[0].session;
    assert_eq!(other.rule_mode, RuleMode::Dx);
    assert_eq!(other.base_judge_windows, dx.base_judge_windows);
    assert!(Arc::ptr_eq(&combined.chart, &other.chart));
    assert!(other.replay_player.as_ref().unwrap().events.is_empty());
    assert_eq!(combined.replay_player.as_ref().unwrap().next_index, 0);
    for (time, speed) in [(1_029_000, 25), (1_030_000, 25), (1_900_000, 200)] {
        let advance = |session: &mut GameSession| {
            session.audio_clock.set_playback_rate_percent(speed);
            session.audio_clock.pause_at(TimeUs(time));
            advance_session_frame(session, &mut bmz_audio::queue::ScheduledSoundQueue::new())
        };
        let frame = advance(&mut combined);
        let original = advance(&mut alone);
        advance(&mut dx);
        let other = &combined.comparisons[0].session;
        assert_eq!(frame.skin_events, original.skin_events);
        assert_eq!(combined.result_judgements, alone.result_judgements);
        assert_eq!(combined.gauge, alone.gauge);
        assert_eq!(other.result_judgements, dx.result_judgements);
        assert_eq!(other.gauge, dx.gauge);
        assert_eq!(other.score.ex_score(), dx.score.ex_score());
        assert_eq!(other.scoring_closed_at, dx.scoring_closed_at);
        assert_eq!(other.score.past_notes, u32::from(time >= 1_030_000));
    }
    assert_ne!(combined.score.ex_score(), dx.score.ex_score());
    assert!(combined.comparisons[0].session.scoring_closed_at.is_some());
    assert!(combined.replay_recorder.events.is_empty());
    assert!(combined.comparisons[0].session.replay_recorder.events.is_empty());
}

#[test]
fn lr2_comparisons_replay_the_performed_chart_across_millisecond_boundaries() {
    // The first LR2 miss and second head compete for a press inside the
    // 1201 ms poll. Polling at 1201.0 before receiving the press changes it.
    let mut chart = chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    chart.metadata.start_note_margin = TimeUs(500_000);
    chart.lane_notes[Lane::Key1.index()] =
        vec![note(1, Lane::Key1, 1_000_000), note(2, Lane::Key1, 1_201_100)];
    chart.total_notes = 2;
    chart.end_time = TimeUs(1_201_100);
    let chart = Arc::new(chart);
    let setup = |primary, additional_rules: Vec<RuleMode>| {
        let mut profile = ProfileConfig::new_default("test", "Test", 1);
        profile.play.additional_rules = additional_rules;
        let replay = ReplayPlayer {
            recorded_rule_mode: Some(primary),
            input_excludes_start_margin: true,
            ..ReplayPlayer::new(vec![
                press(Lane::Key1, 701_500),
                ReplayEvent {
                    kind: InputKind::Release,
                    applied_after: Some(TimeUs(702_100)),
                    ..press(Lane::Key1, 701_700)
                },
            ])
        };
        build_game_session(
            chart.clone(),
            &profile,
            PlaySessionOptions {
                compare_rules: true,
                replay_player: Some(replay),
                ..Default::default()
            },
        )
    };
    let run = |mut play: GameSession, updates: &[i64]| {
        for &time in updates {
            play.audio_clock.pause_at(TimeUs(time));
            advance_session_frame(&mut play, &mut bmz_audio::queue::ScheduledSoundQueue::new());
        }
        play
    };
    let singles = RuleMode::ALL.map(|rule| run(setup(rule, vec![]), &[2_500_000]));
    let single_for = |rule| singles.iter().find(|s| s.rule_mode == rule).unwrap();
    assert_ne!(
        single_for(RuleMode::Beatoraja).score.ex_score(),
        single_for(RuleMode::Lr2).score.ex_score()
    );
    for primary in RuleMode::ALL {
        for updates in [
            &[2_500_000][..],
            &[1_201_000, 1_201_499, 1_201_500, 1_201_999, 1_202_000, 1_203_000, 2_500_000],
        ] {
            let play = run(setup(primary, RuleMode::ALL.to_vec()), updates);
            assert_eq!(play.comparisons.len(), RuleMode::ALL.len() - 1);
            for comparison in &play.comparisons {
                let other = &comparison.session;
                let single = single_for(other.rule_mode);
                assert!(Arc::ptr_eq(&play.chart, &other.chart));
                assert_eq!(
                    other.result_judgements, single.result_judgements,
                    "{primary:?} -> {:?}",
                    other.rule_mode
                );
                assert_eq!(other.score.ghost, single.score.ghost);
                assert_eq!(other.gauge, single.gauge);
                assert!(other.scoring_closed_at.is_some());
                assert!(other.replay_recorder.events.is_empty());
            }
        }
    }
}

#[test]
fn replay_comparisons_keep_recorded_judge_assist_even_without_wider_key_windows() {
    use crate::screens::play_finish::play_result_from_session;
    use bmz_gameplay::session::{AssistLevel, PlayState};

    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.additional_rules = vec![RuleMode::Lr2Oraja, RuleMode::Dx];
    // Imported customJudge can expand only the scratch windows. Eligibility
    // survives projection to keys, including for DX which ignores expansion.
    let mut play = build_game_session(
        Arc::new(chart()),
        &profile,
        PlaySessionOptions {
            compare_rules: true,
            replay_player: Some(ReplayPlayer {
                recorded_rule_mode: Some(RuleMode::Beatoraja),
                recorded_judge_assist: true,
                judge_window_rates: Some(Default::default()),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    assert_eq!(play.comparisons.len(), 2);
    for comparison in &mut play.comparisons {
        let other = &mut comparison.session;
        assert_eq!(other.assist.level, AssistLevel::Assist);
        other.state = PlayState::Finished;
        other.gauge.set_initial_value(100.0);
        assert_eq!(
            play_result_from_session(other).clear_type,
            bmz_core::clear::ClearType::AssistEasy
        );
    }
}

#[test]
fn replay_comparisons_respect_the_recorded_primary_source_mode_and_exclusions() {
    use bmz_core::key_mode::{InputKeyMode, KeyTransformation, PlayKeyModes, SourceKeyMode};

    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.normalize_play_mode_configs();
    profile.play.additional_rules = vec![RuleMode::Beatoraja, RuleMode::Dx];
    profile.activate_play_mode(InputKeyMode::K9);
    profile.play.additional_rules = vec![RuleMode::Lr2Oraja];
    let mut converted = chart();
    converted.metadata.key_modes = PlayKeyModes::try_new(
        SourceKeyMode::K7,
        KeyTransformation::SevenToNine { keep_seven_key_rules: false },
    )
    .unwrap();
    let chart = Arc::new(converted);
    let run = |rule, viewer| {
        build_game_session(
            chart.clone(),
            &profile,
            PlaySessionOptions {
                compare_rules: true,
                viewer_replay_seek: viewer,
                replay_player: Some(ReplayPlayer {
                    recorded_rule_mode: Some(rule),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
    };
    let session = run(RuleMode::Dx, false);
    assert_eq!(session.rule_mode, RuleMode::Dx);
    assert_eq!(session.comparisons.len(), 1);
    assert_eq!(session.comparisons[0].session.rule_mode, RuleMode::Beatoraja);
    assert!(run(RuleMode::Beatoraja, true).comparisons.is_empty());
    let lr2 = run(RuleMode::Lr2, false);
    assert_eq!(lr2.rule_mode, RuleMode::Lr2);
    assert_eq!(lr2.comparisons.len(), 2);
    assert_eq!(lr2.comparisons[0].session.rule_mode, RuleMode::Beatoraja);
    assert_eq!(lr2.comparisons[1].session.rule_mode, RuleMode::Dx);
    assert!(run(RuleMode::Lr2, true).comparisons.is_empty());
}

#[test]
fn replay_input_preview_does_not_consume_the_replay_or_mark_holds_and_releases() {
    let mut chart = chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K14);
    chart.total_notes = 4;
    chart.end_time = TimeUs(1_050_000);
    for (id, lane, time) in [
        (1, Lane::Key1, 1_000_000),
        (2, Lane::Key2, 1_050_000),
        (3, Lane::Key8, 950_000),
        (4, Lane::Scratch2, 1_000_000),
    ] {
        chart.lane_notes[lane.index()].push(note(id, lane, time));
    }
    let chart = Arc::new(chart);
    let mut replay = ReplayPlayer::new(vec![
        press(Lane::Key1, 1_000_000),
        press(Lane::Key2, 1_000_000),
        press(Lane::Key8, 1_000_000),
        press(Lane::Key5, 1_000_000),
        ReplayEvent {
            scratch_direction: Some(ScratchDirection::Down),
            ..press(Lane::Scratch2, 1_000_000)
        },
        ReplayEvent { kind: InputKind::Release, ..press(Lane::Key1, 1_000_000) },
        press(Lane::Key1, 1_000_000),
    ]);
    replay.ready_holds.push(ReplayReadyHold {
        lane: Lane::Key6,
        started_at: TimeUs(-100),
        alternate_scratch: false,
        scratch_direction: None,
    });
    let options = PlaySessionOptions { replay_player: Some(replay), ..Default::default() };
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    let mut plain = build_game_session(chart.clone(), &profile, options.clone());
    assert!(!plain.show_replay_inputs);
    profile.play.show_replay_inputs = true;
    let mut session = build_game_session(chart, &profile, options);
    let player = session.replay_player.as_ref().unwrap();
    assert_eq!((player.next_index, player.next_scoring_time), (0, None));
    assert_eq!(session.state, PlayState::Ready);
    assert_eq!(session.score.past_notes, 0);
    assert!(session.replay_recorder.events.is_empty());
    assert!(session.pending_skin_events.is_empty());
    assert!(session.pending_keysounds.is_empty());
    let marks = player.display_presses.clone().unwrap();
    assert!(session.show_replay_inputs);
    assert_eq!(plain.replay_player.as_ref().unwrap().display_presses.as_ref(), Some(&marks));
    assert_eq!(marks.len(), 6);
    assert!(matches!(marks[0].judgement, Some((Judge::PGreat, _))));
    assert!(matches!(marks[1].judgement, Some((Judge::Great | Judge::Good, TimingSide::Fast))));
    assert!(matches!(marks[2].judgement, Some((Judge::Great | Judge::Good, TimingSide::Slow))));
    assert!(marks[3].judgement.is_none());
    assert!(matches!(marks[4].judgement, Some((Judge::PGreat, _))));
    assert!(matches!(marks[5].judgement, Some((Judge::EmptyPoor, _))));
    let advance = |session: &mut GameSession| {
        session.audio_clock.pause_at(TimeUs(1_050_000));
        advance_session_frame(session, &mut bmz_audio_contract::queue::ScheduledSoundQueue::new())
    };
    let actual = advance(&mut session);
    let original = advance(&mut plain);
    assert_eq!(actual.skin_events, original.skin_events);
    assert_eq!(session.score.ex_score(), plain.score.ex_score());
    assert_eq!(session.gauge.current().value, plain.gauge.current().value);
    let applied: Vec<_> = actual
        .skin_events
        .iter()
        .filter_map(|event| {
            let SkinRuntimeEventKind::Input(input) = &event.kind else { return None };
            (input.kind == InputKind::Press).then_some(ReplayPress {
                lane: input.lane,
                time: input.time,
                judgement: event.press_judgement,
            })
        })
        .collect();
    assert_eq!(&*marks, applied);
}

#[test]
fn replay_input_preview_keeps_the_ln_head_separate_from_tail_judgements() {
    let path = write_temp_bms("#TITLE LN\n#BPM 120\n#LNOBJ ZZ\n#WAV01 a.wav\n#00111:01ZZ\n");
    let mut chart = import_bms_chart(&path, None, true).unwrap().chart;
    std::fs::remove_file(path).unwrap();
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.show_replay_inputs = true;
    let pair = &chart.long_notes[0];
    let options = PlaySessionOptions {
        replay_player: Some(ReplayPlayer::new(vec![
            press(pair.lane, pair.start_time.0),
            ReplayEvent { kind: InputKind::Release, ..press(pair.lane, pair.end_time.0) },
            press(Lane::Key5, pair.end_time.0),
        ])),
        ..Default::default()
    };
    for mode in [LongNoteMode::Ln, LongNoteMode::Cn, LongNoteMode::Hcn] {
        chart.metadata.long_note_mode = mode;
        let session = build_game_session(Arc::new(chart.clone()), &profile, options.clone());
        let marks = session.replay_player.unwrap().display_presses.unwrap();
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0].lane, Lane::Key1);
        if mode == LongNoteMode::Ln {
            assert!(marks[0].judgement.is_none());
        } else {
            assert!(matches!(marks[0].judgement, Some((Judge::PGreat, _))));
        }
        assert_eq!(marks[1].lane, Lane::Key5);
        assert_eq!(marks[1].judgement, None);
    }
}

#[test]
fn replay_input_preview_honors_start_margin_and_cutoff_and_is_shared_on_seek_only() {
    let mut chart = chart_with_two_notes_same_lane();
    chart.total_notes = 2;
    chart.end_time = TimeUs(1_020_000);
    chart.metadata.start_note_margin = TimeUs(500_000);
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    let options = PlaySessionOptions {
        viewer_replay_seek: true,
        replay_player: Some(ReplayPlayer {
            input_excludes_start_margin: true,
            kaleid: Some(bmz_chart::kaleid::KaleidPlayEvidence {
                manually_stopped: true,
                ended_at: TimeUs(1_010_000),
                scored_through: Some(TimeUs(1_000_500)),
                ..Default::default()
            }),
            ..ReplayPlayer::new(vec![press(Lane::Key1, 500_400), press(Lane::Key2, 500_501)])
        }),
        ..Default::default()
    };
    let prepared = build_prepared_play_session_from_preloaded(
        preloaded_play_session(chart.clone()),
        &profile,
        options,
        Box::new(NullInputBackend),
    );
    let original = prepared.session.replay_player.unwrap().display_presses.unwrap();
    assert_eq!(original.len(), 1);
    assert_eq!(original[0].time, TimeUs(1_000_400));
    assert!(matches!(original[0].judgement, Some((Judge::PGreat, _))));
    profile.play.show_replay_inputs = true;
    let mut seek =
        build_game_session(Arc::new(chart.clone()), &profile, *prepared.seek_options.unwrap());
    bmz_gameplay::session::prepare_viewer_seek(&mut seek, TimeUs(900_000));
    assert!(seek.show_replay_inputs);
    let resumed = seek.replay_player.unwrap().display_presses.unwrap();
    assert!(Arc::ptr_eq(&original, &resumed));
    let retry = build_game_session(
        Arc::new(chart),
        &profile,
        PlaySessionOptions {
            replay_player: Some(ReplayPlayer::new(vec![press(Lane::Key3, 100_000)])),
            ..Default::default()
        },
    );
    let fresh = retry.replay_player.unwrap().display_presses.unwrap();
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0].lane, Lane::Key3);
}

#[test]
fn replay_input_preview_ignores_inactive_lanes_and_stops_at_the_chart_end() {
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.show_replay_inputs = true;
    let mut options = PlaySessionOptions {
        replay_player: Some(ReplayPlayer::new(vec![
            press(Lane::Key8, 100_000),
            press(Lane::Key1, 1_000_000),
            press(Lane::Key2, i64::MAX),
        ])),
        ..Default::default()
    };
    let preloaded = preloaded_play_session(chart_with_two_notes_same_lane());
    let batches = std::cell::Cell::new(0);
    preloaded
        .prepare_replay_presses(&profile, &mut options, || {
            batches.set(batches.get() + 1);
            batches.get() > 100
        })
        .unwrap();
    let presses = options.replay_player.unwrap().display_presses.unwrap();
    assert_eq!(presses.len(), 1);
    assert_eq!(presses[0].lane, Lane::Key1);
}

#[test]
fn cancelled_replay_input_preview_does_not_publish_a_partial_trace() {
    let mut profile = ProfileConfig::new_default("test", "Test", 1);
    profile.play.show_replay_inputs = true;
    let preloaded = preloaded_play_session(chart_with_two_notes_same_lane());
    let mut options = PlaySessionOptions {
        replay_player: Some(ReplayPlayer::new(vec![
            press(Lane::Key3, 10_000),
            press(Lane::Key1, 1_000_000),
        ])),
        ..Default::default()
    };
    let started = std::cell::Cell::new(false);
    assert!(
        preloaded.prepare_replay_presses(&profile, &mut options, || started.replace(true)).is_err()
    );
    let player = options.replay_player.as_ref().unwrap();
    assert!(player.display_presses.is_none());
    assert_eq!(player.next_index, 0);
    preloaded.prepare_replay_presses(&profile, &mut options, || false).unwrap();
    assert_eq!(options.replay_player.unwrap().display_presses.unwrap().len(), 2);
}
