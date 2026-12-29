use super::*;
use bmz_core::key_mode::RuleKeyMode;

#[test]
fn freq_recorded_inputs_reproduce_score_and_gauge_for_player_and_opponent() {
    let new_session = || {
        let mut session = session_with_autoplay(chart_with_keysound());
        session.autoplay = None;
        session.base_judge_windows = crate::judge::window::judge_windows_for_keymode_and_rule_mode(
            RuleKeyMode::K7,
            RuleMode::Beatoraja,
        );
        session
    };
    let mut recorded = new_session();
    recorded.audio_clock.set_playback_rate_percent(200);
    sync_judge_windows(&mut recorded, TimeUs(30_000));
    let input = human_press(TimeUs(30_000));
    recorded.replay_recorder.record(input);
    let judgements = process_session_input(&mut recorded, input);
    assert_eq!(judgements[0].judge, Judge::PGreat);
    assert_eq!(recorded.score.ex_score(), 2);

    for opponent in [false, true] {
        for viewing_rate in [25, 100, 200, 300] {
            let mut session = new_session();
            let replay = ReplayPlayer {
                events: recorded.replay_recorder.events.clone(),
                ..Default::default()
            };
            if opponent {
                let mut rival =
                    replay_session(LongNoteMode::Ln, true).opponent.independent.take().unwrap();
                rival.chart = session.chart.clone();
                rival.judge = session.judge;
                rival.base_judge_windows = session.base_judge_windows;
                rival.gauge = session.gauge.clone();
                rival.replay_player = Some(replay);
                rival.replay_judge_rate_percent = 200;
                session = new_session();
                session.opponent.independent = Some(rival);
            } else {
                session.replay_player = Some(replay);
                session.replay_judge_rate_percent = 200;
            }
            session.audio_clock.set_playback_rate_percent(viewing_rate);
            session.audio_clock.pause_at(TimeUs(100_000));
            advance_session_frame(&mut session, &mut TestAudio::default());
            let (score, gauge) = if opponent {
                let rival = session.opponent.independent.as_ref().unwrap();
                (&rival.score, &rival.gauge)
            } else {
                (&session.score, &session.gauge)
            };
            assert_eq!(format!("{score:?}"), format!("{:?}", recorded.score));
            assert_eq!(score.ex_score(), recorded.score.ex_score());
            assert_eq!(gauge.current().value, recorded.gauge.current().value);
        }
    }
}

fn replay_session(mode: LongNoteMode, opponent: bool) -> GameSession {
    let mut chart = chart_with_hcn_long_note();
    chart.long_notes[0].mode = Some(mode);
    chart.metadata.long_note_mode = mode;
    // The replay below exercises the fixture's unscaled 16 ms and 120 ms boundaries.
    chart.metadata.judge_rank_spec = Some(bmz_chart::model::JudgeRankSpec {
        value: 3,
        kind: bmz_chart::model::JudgeRankKind::BmsRank,
    });
    for (id, time) in [(3, 1_500_000), (4, 2_000_000), (5, 2_500_000), (6, 3_000_000)] {
        let mut note = chart.lane_notes[Lane::Key1.index()][0].clone();
        note.id = NoteId(id);
        note.kind = NoteKind::Tap;
        note.time = TimeUs(time);
        chart.lane_notes[Lane::Key1.index()].push(note);
    }
    chart.total_notes = 5;
    chart.end_time = TimeUs(3_000_000);
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    let replay = ReplayPlayer {
        events: [
            (InputKind::Press, 16_001),
            (InputKind::Release, 310_001),
            (InputKind::Press, 610_001),
            (InputKind::Release, 960_001),
            (InputKind::Press, 1_540_001),
            (InputKind::Release, 1_550_000),
            (InputKind::Press, 2_120_001),
            (InputKind::Release, 2_130_000),
            // Note 5 is missed. This late input must not recover it after its deadline.
            (InputKind::Press, 3_016_000),
            (InputKind::Release, 3_030_000),
        ]
        .into_iter()
        .map(|(kind, time)| bmz_core::replay::ReplayEvent {
            applied_after: None,
            lane: Lane::Key1,
            kind,
            time: TimeUs(time),
            device_kind: InputDeviceKind::Keyboard,
            scratch_direction: None,
        })
        .collect(),
        ..Default::default()
    };
    if opponent {
        session.opponent.independent = Some(BattleOpponentSession {
            ghost: None,
            conditional: Default::default(),
            chart: Arc::clone(&session.chart),
            scored_total_notes: session.scored_total_notes,
            judge: JudgeEngine::new(session.base_judge_window),
            base_judge_windows: session.base_judge_windows,
            rule_mode: session.rule_mode,
            score: ScoreState::default(),
            gauge: session.gauge.clone(),
            replay_player: Some(replay),
            replay_judge_rate_percent: 100,
            autoplay: None,
            display_uses_primary_arrangement: false,
            publish_display_judgements: true,
            gauge_increase_started_at: None,
            gauge_max_started_at: None,
            full_combo_started_at: None,
            lane_keyon_started_at: std::array::from_fn(|_| Default::default()),
            lane_key_hold: std::array::from_fn(|_| Default::default()),
            lane_hcn_timer: std::array::from_fn(|_| Default::default()),
            last_hcn_gauge_at: None,
            lane_hcn_gauge_at: std::array::from_fn(|_| None),
        });
    } else {
        session.replay_player = Some(replay);
    }
    session
}

#[test]
fn ready_to_play_preserves_holds_restored_by_replay_seek() {
    let mut s = replay_session(LongNoteMode::Hcn, false);
    s.state = PlayState::Ready;
    let i = Lane::Scratch.index();
    s.lane_key_hold[i].update_with_origin(InputKind::Press, None, true);
    s.lane_keyon_started_at[i] = Some(TimeUs(-1));
    prepare_viewer_seek(&mut s, TimeUs(200_000));
    assert!(s.lane_keyon_started_at[i].is_none());
    let key = Lane::Key1.index();
    let pressed = s.lane_keyon_started_at[key].unwrap();
    s.audio_clock.pause_at(TimeUs(200_000));
    advance_session_frame(&mut s, &mut TestAudio::default());
    assert_eq!(s.state, PlayState::Playing);
    assert_eq!(s.lane_keyon_started_at[key], Some(pressed));
}

#[test]
fn replay_seek_matches_uninterrupted_judgements_gauge_and_held_notes() {
    for mode in [LongNoteMode::Ln, LongNoteMode::Cn, LongNoteMode::Hcn] {
        for target in [TimeUs(200_000), TimeUs(800_000), TimeUs(2_121_000)] {
            let mut uninterrupted = replay_session(mode, false);
            let mut seek = replay_session(mode, false);
            let before = TimeUs(target.0 - 1);
            let mut audio = TestAudio::default();
            for t in [TimeUs(0), before] {
                uninterrupted.audio_clock.pause_at(t);
                advance_session_frame(&mut uninterrupted, &mut audio);
            }
            prepare_viewer_seek(&mut seek, target);
            assert_eq!(format!("{:?}", seek.score), format!("{:?}", uninterrupted.score));
            assert_eq!(seek.result_judgements, uninterrupted.result_judgements);
            let gauges = |session: &GameSession| -> Vec<_> {
                session.gauge.gauges.iter().map(|gauge| gauge.value.to_bits()).collect()
            };
            assert_eq!(seek.gauge.selected, uninterrupted.gauge.selected);
            assert_eq!(gauges(&seek), gauges(&uninterrupted));
            assert_eq!(seek.lane_keyon_started_at, uninterrupted.lane_keyon_started_at);
            assert_eq!(seek.lane_hcn_timer, uninterrupted.lane_hcn_timer);
            let hold = |session: &GameSession| {
                format!("{:?}", session.judge.core.lanes[Lane::Key1.index()].active_long)
            };
            assert_eq!(hold(&seek), hold(&uninterrupted));
            if target == TimeUs(200_000) {
                assert!(seek.judge.core.lanes[Lane::Key1.index()].active_long.is_some());
            }
            assert!(seek.pending_keysounds.is_empty());
            assert!(seek.pending_keysound_volumes.is_empty());
            assert!(seek.pending_mine_hits.is_empty());
            assert!(seek.pending_skin_events.is_empty());
            for session in [&mut uninterrupted, &mut seek] {
                session.audio_clock.pause_at(TimeUs(3_060_000));
                advance_session_frame(session, &mut audio);
            }
            assert_eq!(format!("{:?}", seek.score), format!("{:?}", uninterrupted.score));
            assert_eq!(seek.gauge.current().value, uninterrupted.gauge.current().value);
        }
    }
}

fn playback_trace(
    mode: LongNoteMode,
    rates: &[u16],
    offset: i64,
    opponent: bool,
    end_time: Option<i64>,
) -> Vec<String> {
    let mut session = replay_session(mode, opponent);
    if let Some(end_time) = end_time {
        let replay = if opponent {
            session.opponent.independent.as_mut().unwrap().replay_player.as_mut().unwrap()
        } else {
            session.replay_player.as_mut().unwrap()
        };
        replay.events.drain(1..3);
        replay.events[1].time = TimeUs(end_time);
    }
    session.offsets.visual_offset_us = offset;
    let mut audio = TestAudio::default();
    let mut now = 0;
    let mut trace = Vec::new();
    let mut judgements = Vec::new();
    for checkpoint in (0..=40).map(|step| step * 100_000) {
        loop {
            let rate = rates[(now / 200_000) as usize % rates.len()];
            session.audio_clock.set_playback_rate_percent(rate);
            session.audio_clock.pause_at(TimeUs(now));
            judgements.extend(advance_session_frame(&mut session, &mut audio).judgements);
            if now == checkpoint {
                break;
            }
            now = (now + 6_944 * i64::from(rate) / 100).min(checkpoint);
        }
        if let Some(opponent) = &session.opponent.independent {
            let mut notes: Vec<_> = opponent.judge.core.judged_notes.iter().collect();
            notes.sort_by_key(|(id, _)| **id);
            trace.push(format!(
                "{:?}|{:?}|{}|{}|{}",
                notes,
                opponent.score,
                opponent.gauge.current().value,
                opponent.score.ex_score(),
                opponent.score.bp()
            ));
        } else {
            let mut notes: Vec<_> = session.result_judgements.iter().collect();
            notes.sort_by_key(|(id, _)| **id);
            trace.push(format!(
                "{:?}|{:?}|{}|{}|{}|{:?}|{:?}",
                notes,
                session.score,
                session.gauge.current().value,
                session.score.ex_score(),
                session.score.bp(),
                judgements,
                session.last_miss_judgement_time
            ));
        }
    }
    assert_eq!(
        if opponent {
            session.opponent.independent.as_ref().unwrap().score.past_notes
        } else {
            session.score.past_notes
        },
        session.scored_total_notes,
        "all notes must be settled, including missed notes: mode={mode:?}, opponent={opponent}"
    );
    trace
}

macro_rules! replay_speed_tests {
    ($module:ident, $mode:ident) => {
        mod $module {
            use super::*;

            #[test]
            fn replay_scoring_is_independent_of_speed_frame_cadence_and_visual_offset() {
                check_replay_scoring(LongNoteMode::$mode);
            }

            #[test]
            fn replay_long_note_end_boundaries_keep_the_same_scoring_at_every_speed_for_player() {
                check_end_boundaries(LongNoteMode::$mode, false);
            }

            #[test]
            fn replay_long_note_end_boundaries_keep_the_same_scoring_at_every_speed_for_opponent() {
                check_end_boundaries(LongNoteMode::$mode, true);
            }
        }
    };
}

replay_speed_tests!(ln, Ln);
replay_speed_tests!(cn, Cn);
replay_speed_tests!(hcn, Hcn);
replay_speed_tests!(hln, Hln);

fn check_replay_scoring(mode: LongNoteMode) {
    for opponent in [false, true] {
        let baseline = playback_trace(mode, &[100], 0, opponent, None);
        for offset in [0, -20_000] {
            for rates in [&[25][..], &[50], &[100], &[200], &[300], &[25, 300, 50, 200, 100]] {
                assert_eq!(
                    playback_trace(mode, rates, offset, opponent, None),
                    baseline,
                    "mode={mode:?}, opponent={opponent}, rates={rates:?}, offset={offset}"
                );
            }
        }
    }
}

#[test]
fn replay_reproduces_the_chart_miss_text_trigger() {
    let trace = playback_trace(LongNoteMode::Ln, &[100], 0, false, None);
    // Note 5 is missed at 2.621s; the cadence test above compares this field at every speed.
    assert!(trace.last().unwrap().ends_with("|Some(TimeUs(2621000))"));
    assert!(trace.first().unwrap().ends_with("|None"));
}

#[test]
fn practice_human_input_keeps_speed_scaled_judge_windows() {
    for (rate, expected) in [
        (25, Judge::Good),
        (50, Judge::Great),
        (100, Judge::PGreat),
        (200, Judge::PGreat),
        (300, Judge::PGreat),
    ] {
        let mut session = session_with_autoplay(chart_with_keysound());
        session.session_mode_index = 1;
        session.autoplay = None;
        session.audio_clock.set_playback_rate_percent(rate);
        sync_judge_windows(&mut session, TimeUs(0));
        let events = process_session_input(&mut session, human_press(TimeUs(12_000)));
        assert_eq!(events[0].judge, expected, "rate={rate}");
    }
}

fn check_end_boundaries(mode: LongNoteMode, opponent: bool) {
    for end_time in [983_999, 984_000, 1_000_000, 1_016_000, 1_016_001] {
        let baseline = playback_trace(mode, &[100], 0, opponent, Some(end_time));
        for rates in [&[25][..], &[50], &[200], &[300], &[25, 300, 50, 200, 100]] {
            assert_eq!(
                playback_trace(mode, rates, 0, opponent, Some(end_time)),
                baseline,
                "mode={mode:?}, opponent={opponent}, rates={rates:?}, end_time={end_time}"
            );
        }
    }
}

#[test]
fn hln_full_replay_settles_misses_and_finishes() {
    for no_inputs in [false, true] {
        let mut session = replay_session(LongNoteMode::Hln, false);
        if no_inputs {
            session.replay_player.as_mut().unwrap().events.clear();
        }
        let mut audio = TestAudio::default();
        for now in (0..=10_000_000).step_by(10_000) {
            session.audio_clock.pause_at(TimeUs(now));
            advance_session_frame(&mut session, &mut audio);
        }
        assert_eq!(session.result_judgements[&NoteId(5)].judge, Judge::Poor);
        assert_eq!(session.score.past_notes, 5);
        assert!(session.judge.is_exhausted(&session.chart));
        assert_eq!(session.state, PlayState::Finished);
        if no_inputs {
            assert_eq!(session.score.ex_score(), 0);
            assert_eq!(session.score.bp(), 5);
        }
    }
}

fn autoplay_battle_session(chart: PlayableChart) -> GameSession {
    let mut session = session_with_autoplay(chart);
    let mut opponent = replay_session(LongNoteMode::Hln, true).opponent.independent.unwrap();
    opponent.chart = session.chart.clone();
    opponent.scored_total_notes = session.scored_total_notes;
    opponent.replay_player = None;
    opponent.autoplay = Some(AutoplayController::default());
    session.opponent.independent = Some(opponent);
    session
}

#[test]
fn battle_viewer_seek_starts_the_opponent_clock_at_the_restored_prefix() {
    let mut chart = (*replay_session(LongNoteMode::Hln, false).chart).clone();
    for note in chart.lane_notes.iter_mut().flatten() {
        note.time.0 += 119_500_000;
    }
    for pair in &mut chart.long_notes {
        pair.start_time.0 += 119_500_000;
        pair.end_time.0 += 119_500_000;
    }
    chart.end_time.0 += 119_500_000;
    let mut session = autoplay_battle_session(chart);
    prepare_viewer_seek(&mut session, TimeUs(120_000_000));
    let opponent = session.opponent.independent.as_ref().unwrap();
    assert_eq!(opponent.conditional.processed_time, Some(TimeUs(119_999_999)));
    assert_eq!(
        super::super::frame::next_battle_opponent_time(opponent, TimeUs(120_000_000)),
        Some(TimeUs(120_000_000))
    );
    session.audio_clock.pause_at(TimeUs(130_000_000));
    advance_session_frame(&mut session, &mut TestAudio::default());
    let opponent = session.opponent.independent.as_ref().unwrap();
    assert_eq!(opponent.score.past_notes, 5);
    assert_eq!(opponent.score.ex_score(), 10);
}

#[test]
fn battle_clock_jumps_over_idle_time_without_losing_later_notes() {
    let mut chart = (*replay_session(LongNoteMode::Hln, false).chart).clone();
    let mut note = chart.lane_notes[Lane::Key1.index()].last().unwrap().clone();
    note.id = NoteId(7);
    note.time = TimeUs(120_000_000);
    chart.lane_notes[Lane::Key1.index()].push(note);
    chart.total_notes += 1;
    chart.end_time = TimeUs(120_000_000);
    let mut session = autoplay_battle_session(chart);
    let mut audio = TestAudio::default();
    session.audio_clock.pause_at(TimeUs(4_000_000));
    advance_session_frame(&mut session, &mut audio);
    let opponent = session.opponent.independent.as_ref().unwrap();
    assert_eq!(opponent.score.past_notes, 5);
    // A 116-second idle gap requires one update, not 116,000 empty judge passes.
    assert_eq!(
        super::super::frame::next_battle_opponent_time(opponent, TimeUs(120_000_000)),
        Some(TimeUs(120_000_000))
    );
    session.audio_clock.pause_at(TimeUs(120_000_000));
    advance_session_frame(&mut session, &mut audio);
    assert_eq!(session.opponent.independent.as_ref().unwrap().score.past_notes, 6);
}

#[test]
fn battle_first_update_sets_auto_before_input_settles_an_empty_zone() {
    let chart = super::conditional::imported("#000SF:01\n#00011:00010000");
    let mut session = autoplay_battle_session(chart);
    session.audio_clock.pause_at(TimeUs(1_000_000));
    advance_session_frame(&mut session, &mut TestAudio::default());
    let opponent = session.opponent.independent.as_ref().unwrap();
    assert_eq!(opponent.score.past_notes, 2);
    assert_eq!(opponent.score.ex_score(), 4);
}

#[test]
fn battle_autoplay_long_stall_keeps_holds_and_branch_evaluation() {
    let chart = super::conditional::imported(
        "#HLNOBJ ZZ\n#HCNOBJ YY\n#00011:01ZZ\n#00012:01YY\n#CONDITIONAL 60\n#WHEN SCORE>=6\n#06111:0101\n#DEFAULT\n#06111:01\n#ENDCONDITIONAL",
    );
    let mut baseline = None;
    for step in [16_000, 125_000_000] {
        let mut session = autoplay_battle_session(chart.clone());
        let mut audio = TestAudio::default();
        for now in (0..125_000_000).step_by(step) {
            session.audio_clock.pause_at(TimeUs(now));
            advance_session_frame(&mut session, &mut audio);
        }
        session.audio_clock.pause_at(TimeUs(125_000_000));
        advance_session_frame(&mut session, &mut audio);
        let opponent = session.opponent.independent.as_ref().unwrap();
        assert_eq!(opponent.conditional.decisions[0].branch, 0);
        assert_eq!(opponent.score.past_notes, 5);
        let state = format!("{:?}|{}", opponent.score, opponent.gauge.current().value);
        if let Some(baseline) = &baseline {
            assert_eq!(&state, baseline);
        } else {
            baseline = Some(state);
        }
    }
}

#[test]
fn replay_failure_stops_scoring_at_the_same_tick_at_every_speed() {
    let mut baseline = None;
    for rate in [100, 25, 50, 200, 300] {
        let mut session = replay_session(LongNoteMode::Ln, false);
        session.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hard, 160.0, 5);
        session.gauge.set_initial_value(1.0);
        session.audio_clock.set_playback_rate_percent(rate);
        let mut audio = TestAudio::default();
        for now in (0..4_000_000).step_by(6_944 * usize::from(rate) / 100) {
            session.audio_clock.pause_at(TimeUs(now));
            advance_session_frame(&mut session, &mut audio);
        }
        assert_eq!(session.state, PlayState::Failed);
        assert_eq!(session.score.past_notes, 1);
        let result = format!("{:?}|{}", session.score, session.gauge.current().value);
        if let Some(baseline) = &baseline {
            assert_eq!(&result, baseline, "rate={rate}");
        } else {
            baseline = Some(result);
        }
    }
}

/// Ten minutes of the replay fixture on Key1, optionally with dense taps on Key2-Key7.
fn long_replay_session(mode: LongNoteMode, dense: bool) -> GameSession {
    let original = replay_session(mode, false);
    let mut chart = (*original.chart).clone();
    let template = chart.lane_notes[Lane::Key1.index()].clone();
    let pair = chart.long_notes[0].clone();
    let events = original.replay_player.unwrap().events;
    let mut replay = ReplayPlayer::default();
    chart.lane_notes[Lane::Key1.index()].clear();
    chart.long_notes.clear();
    for cycle in 0..150u32 {
        let offset = i64::from(cycle) * 4_000_000;
        let first_id = cycle * 6;
        for mut note in template.iter().cloned() {
            note.id.0 += first_id;
            note.time.0 += offset;
            chart.lane_notes[Lane::Key1.index()].push(note);
        }
        let mut pair = pair.clone();
        pair.start_note_id.0 += first_id;
        pair.end_note_id.0 += first_id;
        pair.start_time.0 += offset;
        pair.end_time.0 += offset;
        chart.long_notes.push(pair);
        replay.events.extend(events.iter().cloned().map(|mut event| {
            event.time.0 += offset;
            event
        }));
    }
    let mut total_notes = 750;
    if dense {
        let tap = NoteEvent { kind: NoteKind::Tap, ..template[2].clone() };
        let mut id = 10_000;
        for (column, lane) in
            [Lane::Key2, Lane::Key3, Lane::Key4, Lane::Key5, Lane::Key6, Lane::Key7]
                .into_iter()
                .enumerate()
        {
            for index in 0..2_000i64 {
                let time = 100_000 + index * 300_000 + column as i64 * 37_000;
                id += 1;
                chart.lane_notes[lane.index()].push(NoteEvent {
                    id: NoteId(id),
                    lane,
                    time: TimeUs(time),
                    tick: ChartTick(time as u64 / 1_000),
                    ..tap.clone()
                });
                total_notes += 1;
                if index % 17 == 5 {
                    continue;
                }
                let press = time + (index * 7 % 21 - 10) * 1_000 + 1;
                for (kind, at) in [(InputKind::Press, press), (InputKind::Release, press + 30_000)]
                {
                    replay.events.push(bmz_core::replay::ReplayEvent {
                        applied_after: None,
                        lane,
                        kind,
                        time: TimeUs(at),
                        device_kind: InputDeviceKind::Keyboard,
                        scratch_direction: None,
                    });
                }
            }
        }
        replay.events.sort_by_key(|event| event.time);
    }
    chart.total_notes = total_notes;
    chart.end_time = TimeUs(600_000_000);
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    session.replay_player = Some(replay);
    session
}

fn seek_fingerprint(session: &GameSession) -> String {
    let mut judgements: Vec<_> = session.result_judgements.iter().collect();
    judgements.sort_unstable_by_key(|(id, _)| id.0);
    let state = format!(
        "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        session.score,
        judgements,
        session.gauge.selected,
        session.gauge.gauges.iter().map(|g| g.value.to_bits()).collect::<Vec<_>>(),
        session
            .judge
            .core
            .lanes
            .iter()
            .map(|lane| format!("{:?}", lane.active_long))
            .collect::<Vec<_>>(),
        session.lane_keyon_started_at,
        session.lane_hcn_timer,
    );
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(&state, &mut hasher);
    format!("{:016x} past={}", std::hash::Hasher::finish(&hasher), session.score.past_notes)
}

#[test]
#[ignore = "release CPU probe; run alone with --ignored --nocapture"]
fn profile_long_replay_seek() {
    assert!(!std::hint::black_box(cfg!(debug_assertions)), "run with --release");
    for (mode, dense) in
        [(LongNoteMode::Hcn, false), (LongNoteMode::Hcn, true), (LongNoteMode::Ln, true)]
    {
        let template = long_replay_session(mode, dense);
        for target in [TimeUs(116_200_000), TimeUs(596_200_000)] {
            let mut times = Vec::new();
            let mut fingerprint = String::new();
            for attempt in 0..6 {
                let mut session = long_replay_session(mode, dense);
                debug_assert_eq!(session.chart.total_notes, template.chart.total_notes);
                let start = std::time::Instant::now();
                prepare_viewer_seek(&mut session, target);
                let elapsed = start.elapsed().as_secs_f64() * 1_000.0;
                if attempt == 0 {
                    fingerprint = seek_fingerprint(&session);
                } else {
                    times.push(elapsed);
                }
            }
            times.sort_by(f64::total_cmp);
            eprintln!(
                "SEEK mode={mode:?} dense={dense} target={} median_ms={:.1} min_ms={:.1} max_ms={:.1} state={fingerprint}",
                target.0,
                times[times.len() / 2],
                times[0],
                times[times.len() - 1],
            );
        }
    }
}

fn fresh_seek_session(template: &GameSession) -> GameSession {
    let mut session = session_with_autoplay_chart(Arc::clone(&template.chart));
    session.autoplay = None;
    session.replay_player = template.replay_player.clone();
    session.gauge = template.gauge.clone();
    session
}

#[test]
fn hcn_dummy_index_matches_lane_search_with_duplicate_ids_and_replacement() {
    let mut chart = chart_with_hcn_long_note();
    let pair = &chart.long_notes[0];
    let lane = &mut chart.lane_notes[pair.lane.index()];
    let duplicate = lane.iter().find(|note| note.id == pair.start_note_id).unwrap();
    lane.push(NoteEvent { kind: NoteKind::DummyLongStart, ..duplicate.clone() });
    let chart = Arc::new(chart);
    let session = session_with_autoplay_chart(Arc::clone(&chart));
    assert!(session.judge.is_dummy_long(&chart, 0, &chart.long_notes[0]));
    let replacement = chart_with_hcn_long_note();
    assert!(!session.judge.is_dummy_long(&replacement, 0, &replacement.long_notes[0]));
}

#[test]
fn seek_batches_stable_hcn_only_between_scoring_boundaries() {
    let single = replay_session(LongNoteMode::Hcn, false);
    let mut multiple = replay_session(LongNoteMode::Hcn, false);
    let mut chart = multiple.chart.as_ref().clone();
    let mut pair = chart.long_notes[0].clone();
    pair.lane = Lane::Key2;
    pair.start_note_id.0 += 10;
    pair.end_note_id.0 += 10;
    chart.lane_notes[Lane::Key2.index()] = chart.lane_notes[Lane::Key1.index()][..2]
        .iter()
        .cloned()
        .map(|mut note| {
            note.lane = Lane::Key2;
            note.id.0 += 10;
            note
        })
        .collect();
    chart.long_notes.push(pair);
    chart.total_notes += 1;
    multiple.chart = Arc::new(chart);
    let replay = multiple.replay_player.as_mut().unwrap();
    let mut second_lane = replay.events[..2].to_vec();
    for event in &mut second_lane {
        event.lane = Lane::Key2;
        event.time.0 += 7_000;
    }
    replay.events.extend(second_lane);
    replay.events.sort_by_key(|event| event.time);
    for template in [&single, &multiple] {
        for target in [
            215_999, 216_001, 217_000, 217_001, 310_001, 310_002, 312_000, 532_001, 750_001,
            1_000_001,
        ] {
            let target = TimeUs(target);
            let mut expected = fresh_seek_session(template);
            ReplaySeekCache::with_layout(i64::MAX, 1).prepare(&mut expected, target);
            let mut actual = fresh_seek_session(template);
            prepare_viewer_seek(&mut actual, target);
            for elapsed in [0, 1_000, 70_000] {
                assert_eq!(seek_fingerprint(&actual), seek_fingerprint(&expected), "{target:?}");
                assert_eq!(actual.last_hcn_gauge_at, expected.last_hcn_gauge_at);
                assert_eq!(actual.lane_hcn_keysound_muted, expected.lane_hcn_keysound_muted);
                assert_eq!(actual.scoring_closed_at, expected.scoring_closed_at);
                expected.audio_clock.pause_at(TimeUs(target.0 + elapsed));
                actual.audio_clock.pause_at(TimeUs(target.0 + elapsed));
                let mut expected_audio = TestAudio::default();
                let mut actual_audio = TestAudio::default();
                let left = advance_session_frame(&mut expected, &mut expected_audio);
                let right = advance_session_frame(&mut actual, &mut actual_audio);
                assert_eq!(left.judgements, right.judgements);
                assert_eq!(left.skin_events, right.skin_events);
                assert_eq!(left.keysound_volumes, right.keysound_volumes);
                assert_eq!(
                    format!("{:?}", expected_audio.scheduled),
                    format!("{:?}", actual_audio.scheduled)
                );
            }
        }
    }
}

#[test]
fn replay_comparisons_restore_ready_holds_before_a_seek_and_freeze_a_failed_gauge() {
    let mut template = session_with_autoplay(chart_with_mine(TimeUs(100_000), 10.0));
    template.autoplay = None;
    template.replay_player = Some(ReplayPlayer {
        ready_holds: vec![bmz_core::replay::ReplayReadyHold {
            lane: Lane::Key1,
            started_at: TimeUs(-100),
            scratch_direction: None,
            alternate_scratch: false,
        }],
        ..Default::default()
    });
    for seek in [false, true] {
        let mut primary = fresh_seek_session(&template);
        let mut other = fresh_seek_session(&template);
        other.replay_player = Some(ReplayPlayer::default());
        other.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hard, 160.0, 1);
        other.gauge.set_initial_value(1.0);
        primary.comparisons.push(RuleComparison::new(other));
        if seek {
            prepare_viewer_seek(&mut primary, TimeUs(120_000));
        }
        primary.audio_clock.pause_at(TimeUs(150_000));
        advance_session_frame(&mut primary, &mut TestAudio::default());
        let other = &primary.comparisons[0].session;
        assert_eq!(other.state, PlayState::Failed, "seek={seek}");
        assert_eq!(other.scoring_closed_at, Some(TimeUs(100_000)));
        assert!(!primary.comparisons[0].interrupted);
        assert_ne!(primary.state, PlayState::Failed);
    }
}

#[test]
fn replay_comparison_seeks_match_independent_playback_and_invalidate_changed_windows() {
    let template = replay_session(LongNoteMode::Hcn, false);
    let mut cache = ReplaySeekCache::with_layout(500_000, 3);
    // Backwards and forwards across a held HCN, then reuse the same position
    // with a narrower comparison window while the primary is unchanged.
    for (rate, target) in
        [(150, 800_123), (150, 2_750_000), (150, 750_000), (50, 2_750_000), (50, 2_770_000)]
    {
        let mut direct = fresh_seek_session(&template);
        direct.replay_judge_rate_percent = rate;
        let mut other = fresh_seek_session(&template);
        other.replay_player = Some(ReplayPlayer::default());
        other.replay_judge_rate_percent = rate;
        let mut primary = fresh_seek_session(&template);
        primary.comparisons.push(RuleComparison::new(other));
        let mut audio = TestAudio::default();
        direct.audio_clock.pause_at(TimeUs(target - 1));
        advance_session_frame(&mut direct, &mut audio);
        cache.prepare(&mut primary, TimeUs(target));
        let comparison = &primary.comparisons[0];
        assert!(comparison.frame_judgements.is_empty());
        assert_eq!(
            seek_fingerprint(&comparison.session),
            seek_fingerprint(&direct),
            "prefix at {target}, rate {rate}"
        );
        for time in [target, 3_060_000, 4_000_000] {
            for session in [&mut primary, &mut direct] {
                session.audio_clock.set_playback_rate_percent(25);
                session.audio_clock.pause_at(TimeUs(time));
                advance_session_frame(session, &mut audio);
            }
            let other = &primary.comparisons[0].session;
            assert_eq!(seek_fingerprint(other), seek_fingerprint(&direct), "{time}, rate {rate}");
            assert_eq!(other.scoring_closed_at.is_some(), direct.scoring_closed_at.is_some());
        }
    }
}

#[test]
fn replay_seek_rebuilds_checkpoints_when_only_delivery_metadata_changes() {
    use bmz_core::replay::ReplayScorePosition;

    let mut template = replay_session(LongNoteMode::Ln, false);
    let events = &mut template.replay_player.as_mut().unwrap().events;
    events[4].applied_after = Some(TimeUs(1_560_000));
    events[5].applied_after = Some(TimeUs(1_560_000));
    let mut cache = ReplaySeekCache::with_layout(500_000, 4);
    let mut prepare = |template: &GameSession, target, expected| {
        let mut session = fresh_seek_session(template);
        cache.prepare(&mut session, TimeUs(target));
        assert_eq!(cache.checkpoint_count(), expected, "seek to {target}");
    };
    prepare(&template, 500_000, 1);
    prepare(&template, 1_000_000, 2);
    template.replay_player.as_mut().unwrap().late_batch_starts = vec![5];
    prepare(&template, 1_500_000, 1);
    prepare(&template, 2_000_000, 2);
    template.replay_player.as_mut().unwrap().input_grace =
        vec![ReplayScorePosition { input_count: 5, time: TimeUs(1_559_000) }];
    prepare(&template, 2_500_000, 1);
}

#[test]
fn replay_seek_invalidates_checkpoints_when_rank_compatibility_changes() {
    use bmz_chart::model::{ChartSourceFormat, JudgeRankKind, JudgeRankSpec};

    let mut template = replay_session(LongNoteMode::Ln, false);
    let metadata = &mut Arc::make_mut(&mut template.chart).metadata;
    metadata.source_format = ChartSourceFormat::Bmson;
    metadata.legacy_judge_rank_spec =
        Some(JudgeRankSpec { value: 0, kind: JudgeRankKind::BmsRank });
    // Move the first tap 30ms past its note, between the two GREAT windows.
    template.replay_player.as_mut().unwrap().events[4].time = TimeUs(1_530_000);
    let target = TimeUs(2_300_000);
    for (bmson, headers) in [(true, false), (false, true)] {
        let mut cache = ReplaySeekCache::with_layout(1_000_000, 2);
        let mut first = fresh_seek_session(&template);
        cache.prepare(&mut first, target);
        let mut cold = fresh_seek_session(&template);
        let replay = cold.replay_player.as_mut().unwrap();
        replay.legacy_bmson_rank = bmson;
        replay.legacy_rank_headers = headers;
        let mut warm = fresh_seek_session(&cold);
        prepare_viewer_seek(&mut cold, target);
        assert_ne!(first.score.ex_score(), cold.score.ex_score(), "{bmson} {headers}");
        cache.prepare(&mut warm, target);
        assert_eq!(seek_fingerprint(&warm), seek_fingerprint(&cold), "{bmson} {headers}");
    }
}

#[test]
fn replay_seek_checkpoint_matches_cold_seeks_and_rejects_changed_gauge() {
    let template = long_replay_session(LongNoteMode::Hcn, true);
    let mut cache = ReplaySeekCache::default();
    for (target, hard) in [
        (32_199_321, false),
        (37_340_000, false),
        (31_230_000, false),
        (62_045_000, false),
        (34_000_000, false),
        (32_199_321, true),
        (34_000_000, true),
    ] {
        let mut cold = fresh_seek_session(&template);
        if hard {
            cold.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hard, 160.0, 12_750);
            cold.gauge.set_initial_value(1.0);
        }
        let mut cached = fresh_seek_session(&cold);
        let target = TimeUs(target);
        prepare_viewer_seek(&mut cold, target);
        cache.prepare(&mut cached, target);
        if hard {
            assert_eq!(cold.state, PlayState::Failed);
        }
        assert_eq!(seek_fingerprint(&cold), seek_fingerprint(&cached), "{target:?}");
        assert_eq!(cold.state, cached.state);
        assert_eq!(cold.scoring_closed_at, cached.scoring_closed_at);
        assert_eq!(cold.conditional.processed_time, cached.conditional.processed_time);
        assert_eq!(cold.lane_keyoff_started_at, cached.lane_keyoff_started_at);
        assert_eq!(cold.lane_hcn_keysound_muted, cached.lane_hcn_keysound_muted);
        assert_eq!(cold.recent_display_judgements, cached.recent_display_judgements);
        assert_eq!(cold.next_skin_event_sequence, cached.next_skin_event_sequence);
        assert!(cached.pending_skin_events.is_empty() && cached.pending_keysounds.is_empty());
        for elapsed in [0, 100_000, 330_000] {
            let time = TimeUs(target.0 + elapsed);
            cold.audio_clock.pause_at(time);
            cached.audio_clock.pause_at(time);
            let expected = advance_session_frame(&mut cold, &mut TestAudio::default());
            let restored = advance_session_frame(&mut cached, &mut TestAudio::default());
            assert_eq!(expected.state, restored.state);
            assert_eq!(expected.judgements, restored.judgements);
            assert_eq!(expected.skin_events, restored.skin_events);
            assert_eq!(expected.keysound_volumes, restored.keysound_volumes);
            assert_eq!(seek_fingerprint(&cold), seek_fingerprint(&cached));
        }
    }
}

#[test]
#[ignore = "release CPU probe; run alone with --ignored --nocapture"]
fn profile_replay_seek_checkpoint() {
    assert!(!std::hint::black_box(cfg!(debug_assertions)), "run with --release");
    for (mode, dense) in
        [(LongNoteMode::Hcn, false), (LongNoteMode::Hcn, true), (LongNoteMode::Ln, true)]
    {
        let template = long_replay_session(mode, dense);
        let target = TimeUs(596_200_000);
        let mut warmed = ReplaySeekCache::default();
        warmed.prepare(&mut fresh_seek_session(&template), TimeUs(594_000_000));
        let mut times: [Vec<f64>; 3] = std::array::from_fn(|_| Vec::new());
        let mut fingerprint = None;
        for attempt in 0..6 {
            for offset in 0..3 {
                let method = (attempt + offset) % 3;
                let mut session = fresh_seek_session(&template);
                let mut cold = ReplaySeekCache::default();
                let start = std::time::Instant::now();
                match method {
                    0 => prepare_viewer_seek(&mut session, target),
                    1 => cold.prepare(&mut session, target),
                    _ => warmed.prepare(&mut session, target),
                }
                let elapsed = start.elapsed().as_secs_f64() * 1_000.0;
                if attempt > 0 {
                    times[method].push(elapsed);
                }
                let state = seek_fingerprint(&session);
                assert_eq!(&state, fingerprint.get_or_insert_with(|| state.clone()));
            }
        }
        let [before, cold, warm] = times.map(|mut samples| {
            samples.sort_by(f64::total_cmp);
            samples[samples.len() / 2]
        });
        eprintln!(
            "CHECKPOINT mode={mode:?} dense={dense} before={before:.1} cold={cold:.1} warm={warm:.1}"
        );
    }
}

#[test]
#[ignore = "release CPU benchmark; run alone with --ignored --nocapture"]
fn profile_replay_seek_checkpoint_layouts() {
    use crate::judge::engine::ChartIndex;
    let template = long_replay_session(LongNoteMode::Hcn, true);
    let layouts =
        [(30_000_000, 1), (10_000_000, 3), (5_000_000, 3), (5_000_000, 3), (5_000_000, 3)];
    let indexed = Arc::new(ChartIndex::new(Arc::clone(&template.chart)));
    let linear = Arc::new(ChartIndex::new(Arc::clone(&template.chart)).without_dummy_long_index());
    let fresh = |index: &Arc<ChartIndex>| {
        let mut session = fresh_seek_session(&template);
        session.judge = session.judge.with_shared_chart_index(Arc::clone(index));
        session
    };
    for (name, seed, targets) in [
        ("warm", 596_000_000, &[596_200_000][..]),
        (
            "back-and-forth",
            568_000_000,
            &[568_200_000, 576_200_000, 568_400_000, 578_300_000, 571_800_000, 576_600_000][..],
        ),
        ("cold", 0, &[596_200_000][..]),
    ] {
        let mut results: [Vec<_>; 5] = Default::default();
        let expected = targets
            .iter()
            .map(|&target| {
                let mut session = fresh(&linear);
                ReplaySeekCache::with_layout(i64::MAX, 1).prepare(&mut session, TimeUs(target));
                seek_fingerprint(&session)
            })
            .collect::<Vec<_>>();
        for round in 0..5 {
            for offset in 0..layouts.len() {
                let variant = (round + offset) % layouts.len();
                let (interval, capacity) = layouts[variant];
                let index = if variant >= 3 { &indexed } else { &linear };
                let mut cache = ReplaySeekCache::with_layout(interval, capacity);
                cache.disable_hcn_batch = variant != 4;
                if seed != 0 {
                    cache.prepare(&mut fresh(index), TimeUs(seed));
                }
                let mut elapsed = std::time::Duration::ZERO;
                for (&target, expected) in targets.iter().zip(&expected) {
                    let mut session = fresh(index);
                    let start = std::time::Instant::now();
                    cache.prepare(&mut session, TimeUs(target));
                    elapsed += start.elapsed();
                    assert_eq!(&seek_fingerprint(&session), expected);
                }
                results[variant].push(elapsed.as_secs_f64() * 1_000.0);
            }
        }
        let medians = results.map(|mut times| {
            times.sort_by(f64::total_cmp);
            times[2]
        });
        eprintln!(
            "SEEK_LAYOUT {name}: 30s/1={:.3} 10s/3={:.3} 5s/3={:.3} 5s/3+index={:.3} 5s/3+index+batching={:.3} ms",
            medians[0], medians[1], medians[2], medians[3], medians[4]
        );
    }
}

/// A chart and replay mixing taps, Mines under held keys, long notes, early
/// releases and misses on every 7K lane, from a fixed seed. HARD plays accurately
/// and holds most Mines, so its gauge fails on a Mine.
fn random_replay_session(mode: LongNoteMode, seed: u64, hard: bool) -> GameSession {
    let (hit, error, mine_hold) = if hard { (100, 12_000, 80) } else { (85, 60_000, 40) };
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut next = |range: std::ops::Range<i64>| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        range.start + (state % (range.end - range.start) as u64) as i64
    };
    let mut chart = chart_with_hcn_long_note();
    chart.metadata.long_note_mode = mode;
    chart.long_notes.clear();
    let template = chart.lane_notes[Lane::Key1.index()][0].clone();
    chart.lane_notes = std::array::from_fn(|_| Vec::new());
    let mut events = Vec::new();
    let mut id = 0;
    let mut total_notes = 0;
    let lanes = [
        Lane::Scratch,
        Lane::Key1,
        Lane::Key2,
        Lane::Key3,
        Lane::Key4,
        Lane::Key5,
        Lane::Key6,
        Lane::Key7,
    ];
    for lane in lanes {
        let mut time = next(300_000..800_000);
        // Inputs on a lane alternate, and each press comes after the previous release.
        let mut free_at = 0;
        let mut input = |kind, at: i64, free_at: &mut i64| {
            let at = at.max(*free_at + 1_000);
            *free_at = at;
            events.push(bmz_core::replay::ReplayEvent {
                applied_after: None,
                lane,
                kind,
                time: TimeUs(at),
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            });
            at
        };
        while time < 14_000_000 {
            let mut note = |kind, time: i64| {
                id += 1;
                chart.lane_notes[lane.index()].push(NoteEvent {
                    id: NoteId(id),
                    lane,
                    kind,
                    time: TimeUs(time),
                    tick: ChartTick(time as u64 / 1_000),
                    // HARD fails on a few Mines, so failure lands on a Mine tick.
                    damage: (kind == NoteKind::Mine).then_some(if hard { 30.0 } else { 6.0 }),
                    ..template.clone()
                });
                NoteId(id)
            };
            match next(0..100) {
                0..60 => {
                    note(NoteKind::Tap, time);
                    total_notes += 1;
                    if next(0..100) < hit {
                        let press =
                            input(InputKind::Press, time + next(-error..error), &mut free_at);
                        input(InputKind::Release, press + next(20_000..260_000), &mut free_at);
                    }
                    time += next(150_000..600_000);
                }
                60..75 => {
                    note(NoteKind::Mine, time);
                    if next(0..100) < mine_hold {
                        let press =
                            input(InputKind::Press, time - next(5_000..80_000), &mut free_at);
                        input(InputKind::Release, press + next(20_000..200_000), &mut free_at);
                    }
                    time += next(100_000..400_000);
                }
                _ => {
                    let end = time + next(200_000..1_500_000);
                    let start_note_id = note(NoteKind::LongStart, time);
                    let end_note_id = note(NoteKind::LongEnd, end);
                    chart.long_notes.push(bmz_chart::model::LongNotePair {
                        lane,
                        style: bmz_chart::model::LongNoteStyle::ChannelPair,
                        mode: Some(mode),
                        start_note_id,
                        end_note_id,
                        start_tick: ChartTick(time as u64 / 1_000),
                        start_sub_tick: template.sub_tick,
                        end_tick: ChartTick(end as u64 / 1_000),
                        end_sub_tick: template.sub_tick,
                        start_time: TimeUs(time),
                        end_time: TimeUs(end),
                        sound: None,
                    });
                    total_notes += if mode == LongNoteMode::Ln { 1 } else { 2 };
                    if next(0..100) < hit {
                        input(InputKind::Press, time + next(-error..error), &mut free_at);
                        let early = if hard { error } else { 400_000 };
                        input(InputKind::Release, end + next(-early..error), &mut free_at);
                    }
                    time = end + next(150_000..500_000);
                }
            }
        }
    }
    events.sort_by_key(|event| event.time);
    chart.total_notes = total_notes;
    chart.end_time = TimeUs(15_000_000);
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    if hard {
        session.gauge = GaugeState::new(bmz_core::clear::GaugeType::Hard, 160.0, total_notes);
    }
    session.replay_player = Some(ReplayPlayer { events, ..Default::default() });
    session
}

fn assert_replay_seek_matches_scoring_every_tick(mode: LongNoteMode, seed: u64) {
    let state = |session: &GameSession| {
        let mut judged: Vec<_> = session.judge.core.judged_notes.iter().collect();
        judged.sort_unstable_by_key(|(id, _)| id.0);
        let cursors: Vec<_> = session
            .judge
            .core
            .lanes
            .iter()
            .map(|lane| (lane.next_note_index, lane.next_mine_index))
            .collect();
        format!(
            "{}|{:?}|{judged:?}|{cursors:?}|{:?}|{:?}",
            seek_fingerprint(session),
            // Seek restores Ready afterwards. Failure must still match.
            session.state == PlayState::Failed,
            session.replay_player.as_ref().map(|replay| (replay.next_index, replay.scored_until())),
            session.gauge_increase_started_at,
        )
    };
    let hard = seed >= 3;
    for target in [TimeUs(4_321_000), TimeUs(9_876_543), TimeUs(14_500_000)] {
        let mut uninterrupted = random_replay_session(mode, seed, hard);
        let mut seek = random_replay_session(mode, seed, hard);
        let mut audio = TestAudio::default();
        for t in [TimeUs(0), TimeUs(target.0 - 1)] {
            uninterrupted.audio_clock.pause_at(t);
            advance_session_frame(&mut uninterrupted, &mut audio);
        }
        prepare_viewer_seek(&mut seek, target);
        assert_eq!(
            state(&seek),
            state(&uninterrupted),
            "mode={mode:?} seed={seed} target={target:?}"
        );
    }
}

mod replay_seek_skipping_idle_ticks_matches_scoring_every_tick {
    use super::{LongNoteMode, assert_replay_seek_matches_scoring_every_tick};

    macro_rules! cases {
        ($($test:ident: $mode:ident, $seed:literal);+ $(;)?) => {
            $(
                #[test]
                fn $test() {
                    assert_replay_seek_matches_scoring_every_tick(LongNoteMode::$mode, $seed);
                }
            )+
        };
    }

    cases! {
        ln_seed_1: Ln, 1;
        ln_seed_2: Ln, 2;
        ln_seed_3: Ln, 3;
        ln_seed_4: Ln, 4;
        cn_seed_1: Cn, 1;
        cn_seed_2: Cn, 2;
        cn_seed_3: Cn, 3;
        cn_seed_4: Cn, 4;
        hcn_seed_1: Hcn, 1;
        hcn_seed_2: Hcn, 2;
        hcn_seed_3: Hcn, 3;
        hcn_seed_4: Hcn, 4;
    }
}
