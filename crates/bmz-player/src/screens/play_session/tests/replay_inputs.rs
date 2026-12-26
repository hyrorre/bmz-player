use super::*;
use bmz_core::input::ScratchDirection;
use bmz_core::judge::{Judge, TimingSide};
use bmz_core::replay::{ReplayEvent, ReplayReadyHold};
use bmz_gameplay::replay::ReplayPress;
use bmz_gameplay::session::{SkinRuntimeEventKind, advance_session_frame};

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
    assert!(plain.replay_player.as_ref().unwrap().display_presses.is_none());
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
    profile.play.show_replay_inputs = true;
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
    let mut seek =
        build_game_session(Arc::new(chart.clone()), &profile, *prepared.seek_options.unwrap());
    bmz_gameplay::session::prepare_viewer_seek(&mut seek, TimeUs(900_000));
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
