use super::*;

#[test]
fn audio_mix_toggle_preserves_chart_normalization_gain() {
    let mut mix = PlayAudioMix {
        master_volume: 1.0,
        chart_normalization_gain: 0.25,
        normalize_chart_volume: true,
        key_volume: 1.0,
        bgm_volume: 1.0,
        auto_keysound: false,
        auto_keysound_fallback: false,
        auto_keysound_mine: true,
    };

    assert_eq!(mix.effective_normalization_gain(), 0.25);
    mix.normalize_chart_volume = false;
    assert_eq!(mix.effective_normalization_gain(), 1.0);
    assert_eq!(mix.chart_normalization_gain, 0.25);
    mix.normalize_chart_volume = true;
    assert_eq!(mix.effective_normalization_gain(), 0.25);
}

#[test]
fn chart_volume_sliders_scale_independently_for_attenuation_and_boost() {
    use bmz_audio::loudness::{LoudnessAnalysis, play_normalization_gain_for_analysis};

    let base = session_with_autoplay(chart_with_keysound()).audio_mix;
    for analysis in [
        LoudnessAnalysis { loudness_lufs: -2.0, short_term_lufs: -1.0, peak_abs: 2.0 },
        LoudnessAnalysis { loudness_lufs: -7.0, short_term_lufs: -1.0, peak_abs: 3.0 },
        LoudnessAnalysis { loudness_lufs: -18.0, short_term_lufs: -15.0, peak_abs: 6.0 },
        LoudnessAnalysis { loudness_lufs: -21.0, short_term_lufs: -16.0, peak_abs: 0.9 },
    ] {
        let gain = play_normalization_gain_for_analysis(analysis);
        for level in 0..=100 {
            let volume = level as f32 / 100.0;
            let mix =
                PlayAudioMix { master_volume: 1.0, key_volume: volume, bgm_volume: 0.5, ..base }
                    .with_chart_normalization_gain(gain);
            assert_eq!(mix.key_gain(), gain * volume);
            assert_eq!(mix.bgm_gain(), gain * 0.5);
            let mix = PlayAudioMix { key_volume: 0.5, bgm_volume: volume, ..mix };
            assert_eq!(mix.key_gain(), gain * 0.5);
            assert_eq!(mix.bgm_gain(), gain * volume);
            let mix = PlayAudioMix { master_volume: volume, bgm_volume: 1.0, ..mix };
            assert_eq!(mix.key_gain(), gain * 0.5 * volume);
            assert_eq!(mix.bgm_gain(), gain * volume);
        }
    }
}

const DISPLAY_TAP: NoteId = NoteId(3);

fn with_display_tap(mut chart: PlayableChart) -> PlayableChart {
    // Both players use SoundId(7), but each note owns its own voice.
    let mut tap = chart_with_keysound().lane_notes[Lane::Key1.index()].pop().unwrap();
    tap.id = DISPLAY_TAP;
    tap.lane = Lane::Key8;
    tap.time = TimeUs(500_000);
    tap.tick = ChartTick(96);
    chart.lane_notes[Lane::Key8.index()].push(tap);
    with_opponent_layout(chart)
}

#[test]
fn display_only_opponent_judgement_does_not_change_primary_score_or_gauge() {
    let mut session = session_with_autoplay(with_display_tap(chart_with_keysound()));
    session.autoplay = None;
    session.display_only_lane_mask[Lane::Key8.index()] = true;
    session.opponent.score = Some(ScoreState::default());
    session.opponent.gauge = Some(session.gauge.clone());
    let primary_gauge = session.gauge.current().value;

    let events = apply_judge_outcome(
        &mut session,
        JudgeOutcome {
            events: vec![JudgementEvent {
                note_id: Some(DISPLAY_TAP),
                lane: Lane::Key8,
                judge: Judge::PGreat,
                side: TimingSide::Fast,
                delta: TimeUs(0),
                time: TimeUs(1_000_000),
                affects_score: true,
                advances_score: true,
            }],
            keysound_volumes: vec![(DISPLAY_TAP, 0.0)],
            ..JudgeOutcome::default()
        },
    );

    assert_eq!(session.score.ex_score(), 0);
    assert_eq!(session.score.past_notes, 0);
    assert_eq!(session.gauge.current().value, primary_gauge);
    assert_eq!(session.opponent.score.as_ref().unwrap().ex_score(), 2);
    assert_eq!(session.opponent.score.as_ref().unwrap().past_notes, 1);
    assert!(session.pending_keysound_volumes.is_empty());
    assert!(!events[0].affects_score);

    update_recent_judgements(&mut session, &events, TimeUs(1_000_000));
    assert_eq!(session.recent_judgements, events);
}

#[test]
fn independent_battle_opponent_replay_advances_without_taking_primary_lanes() {
    let opponent_chart = Arc::new(chart_with_keysound());
    let window = JudgeWindow::symmetric(16_000, 40_000, 80_000, 120_000, 500_000, 200_000);
    let mut session = session_with_autoplay(with_display_tap(chart_with_keysound()));
    session.autoplay = None;
    session.opponent.independent = Some(BattleOpponentSession {
        ghost: None,
        conditional: Default::default(),
        chart: Arc::clone(&opponent_chart),
        scored_total_notes: 1,
        judge: JudgeEngine::new(window),
        base_judge_windows: JudgeWindows::uniform(window),
        rule_mode: RuleMode::Beatoraja,
        score: ScoreState::default(),
        gauge: GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, 1),
        replay_judge_rate_percent: 100,
        replay_player: Some(ReplayPlayer {
            kaleid: None,
            branch_decisions: None,
            events: vec![bmz_core::replay::ReplayEvent {
                applied_after: None,
                lane: Lane::Key1,
                kind: InputKind::Press,
                time: TimeUs(0),
                device_kind: InputDeviceKind::Keyboard,
                scratch_direction: None,
            }],
            ..Default::default()
        }),
        autoplay: None,
        display_uses_primary_arrangement: false,
        publish_display_judgements: false,
        gauge_increase_started_at: None,
        gauge_max_started_at: None,
        full_combo_started_at: None,
        lane_keyon_started_at: std::array::from_fn(|_| Default::default()),
        lane_key_hold: std::array::from_fn(|_| Default::default()),
        lane_hcn_timer: std::array::from_fn(|_| Default::default()),
        last_hcn_gauge_at: None,
        lane_hcn_gauge_at: std::array::from_fn(|_| None),
    });
    session.display_only_lane_mask[Lane::Key8.index()] = true;
    let synthetic = apply_judge_outcome(
        &mut session,
        JudgeOutcome {
            events: vec![JudgementEvent {
                note_id: Some(DISPLAY_TAP),
                lane: Lane::Key8,
                judge: Judge::Poor,
                side: TimingSide::Slow,
                delta: TimeUs(500_000),
                time: TimeUs(0),
                affects_score: true,
                advances_score: true,
            }],
            keysound_volumes: vec![(DISPLAY_TAP, 0.0)],
            ..JudgeOutcome::default()
        },
    );
    assert!(synthetic.is_empty());
    assert!(session.pending_keysound_volumes.is_empty());
    let mut audio = TestAudio::default();

    advance_session_frame(&mut session, &mut audio);

    assert_eq!(session.score.ex_score(), 0);
    let opponent = session.opponent.independent.as_ref().unwrap();
    assert_eq!(opponent.score.ex_score(), 2);
    assert_eq!(opponent.score.past_notes, 1);
    assert_eq!(opponent.gauge_increase_started_at, None);
    assert_eq!(opponent.gauge_max_started_at, Some(TimeUs(0)));
    assert_eq!(opponent.full_combo_started_at, Some(TimeUs(0)));
    assert!(session.recent_display_judgements.is_empty());
    assert!(session.pending_skin_events.is_empty());
    assert!(!session
        .recent_display_judgements
        .iter()
        .any(|event| event.judgement.lane == Lane::Key8 && event.judgement.judge == Judge::Poor));
}

fn independent_auto_opponent(opponent_chart: PlayableChart) -> BattleOpponentSession {
    let window = JudgeWindow::symmetric(16_000, 40_000, 80_000, 120_000, 500_000, 200_000);
    BattleOpponentSession {
        ghost: None,
        conditional: Default::default(),
        chart: Arc::new(opponent_chart),
        scored_total_notes: 1,
        judge: JudgeEngine::new(window),
        base_judge_windows: JudgeWindows::uniform(window),
        rule_mode: RuleMode::Beatoraja,
        score: ScoreState::default(),
        gauge: GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, 100),
        replay_player: None,
        replay_judge_rate_percent: 100,
        autoplay: Some(AutoplayController::default()),
        display_uses_primary_arrangement: true,
        publish_display_judgements: true,
        gauge_increase_started_at: None,
        gauge_max_started_at: None,
        full_combo_started_at: None,
        lane_keyon_started_at: std::array::from_fn(|_| Default::default()),
        lane_key_hold: std::array::from_fn(|_| Default::default()),
        lane_hcn_timer: std::array::from_fn(|_| Default::default()),
        last_hcn_gauge_at: None,
        lane_hcn_gauge_at: std::array::from_fn(|_| None),
    }
}

#[test]
fn battle_miss_keeps_the_players_early_release_mute_in_the_same_outcome() {
    for mode in [LongNoteMode::Ln, LongNoteMode::Cn] {
        for independent in [false, true] {
            let mut chart = with_display_tap(ln_chart_with_start_sound_and_end_sound(None));
            chart.metadata.long_note_mode = mode;
            chart.long_notes[0].mode = Some(mode);
            let mut session = session_with_autoplay(chart);
            session.autoplay = None;
            session.display_only_lane_mask[Lane::Key8.index()] = true;
            if independent {
                session.opponent.independent =
                    Some(independent_auto_opponent(chart_with_keysound()));
            } else {
                session.opponent.score = Some(ScoreState::default());
                session.opponent.gauge = Some(session.gauge.clone());
            }
            // The 1P early release expires in the same poll as the 2P miss.
            session.base_judge_windows.long_note_release_margin_us = 50_000;
            session.judge.set_window_set(session.base_judge_windows);
            for input in [human_press(TimeUs(0)), human_release(TimeUs(600_000))] {
                let outcome = session.judge.process_input(&session.chart, input);
                apply_judge_outcome(&mut session, outcome);
            }
            assert!(session.pending_keysound_volumes.is_empty());
            let outcome = session.judge.process_misses(&session.chart, TimeUs(700_000));
            assert!(
                outcome
                    .events
                    .iter()
                    .any(|event| event.lane == Lane::Key8 && event.judge == Judge::Poor)
            );
            assert!(outcome.events.iter().any(|event| event.lane == Lane::Key1));
            assert_eq!(outcome.keysound_volumes, [(NoteId(1), 0.0)]);
            apply_judge_outcome(&mut session, outcome);
            assert_eq!(
                session.pending_keysound_volumes,
                [(NoteId(1), 0.0)],
                "{mode:?} independent={independent}"
            );
            // A volume command can arrive separately from its judgement (ordered effects).
            apply_judge_outcome(
                &mut session,
                JudgeOutcome { keysound_volumes: vec![(DISPLAY_TAP, 0.0)], ..Default::default() },
            );
            assert_eq!(session.pending_keysound_volumes, [(NoteId(1), 0.0)]);
        }
    }
}

#[test]
fn independent_battle_opponent_without_replay_uses_autoplay() {
    let mut opponent_chart = chart_with_keysound();
    opponent_chart.lane_notes[Lane::Key1.index()]
        .extend(chart_with_mine(TimeUs(100_000), 8.0).lane_notes[Lane::Key1.index()].clone());
    let mut session = session_with_autoplay(with_opponent_layout(chart_with_keysound()));
    session.autoplay = None;
    session.display_only_lane_mask[Lane::Key8.index()] = true;
    session.opponent.independent = Some(independent_auto_opponent(opponent_chart));
    let mut audio = TestAudio::default();

    advance_session_frame(&mut session, &mut audio);

    let before_mine = session.opponent.independent.as_ref().unwrap().gauge.current().value;
    session.audio_clock =
        AudioClock::with_position(48_000, 0, 100_000, Arc::new(AtomicU64::new(0)), true);
    advance_session_frame(&mut session, &mut audio);
    assert_eq!(session.opponent.independent.as_ref().unwrap().gauge.current().value, before_mine);

    let opponent = session.opponent.independent.as_ref().unwrap();
    assert_eq!(opponent.score.ex_score(), 2);
    assert_eq!(opponent.score.past_notes, 1);
    assert_eq!(opponent.gauge_increase_started_at, Some(TimeUs(0)));
    assert_eq!(opponent.gauge_max_started_at, None);
    assert_eq!(opponent.full_combo_started_at, Some(TimeUs(0)));
    assert!(
        session
            .recent_display_judgements
            .iter()
            .any(|event| event.judgement.lane == Lane::Key8
                && event.judgement.judge == Judge::PGreat)
    );
}

#[test]
fn independent_battle_opponent_applies_hcn_hold_and_release_ticks() {
    for release in [false, true] {
        let chart = Arc::new(chart_with_hcn_long_note());
        let mut session = session_with_autoplay((*chart).clone());
        session.gauge = GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, 100);
        session.opponent.independent = Some(BattleOpponentSession {
            ghost: None,
            conditional: Default::default(),
            chart: Arc::clone(&chart),
            scored_total_notes: 2,
            judge: JudgeEngine::new(session.base_judge_window),
            base_judge_windows: session.base_judge_windows,
            rule_mode: RuleMode::Beatoraja,
            score: ScoreState::default(),
            gauge: session.gauge.clone(),
            autoplay: (!release).then(AutoplayController::default),
            replay_judge_rate_percent: 100,
            replay_player: release.then(|| ReplayPlayer {
                kaleid: None,
                branch_decisions: None,
                events: [(InputKind::Press, 0), (InputKind::Release, 100_000)]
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
            }),
            display_uses_primary_arrangement: false,
            publish_display_judgements: false,
            gauge_increase_started_at: None,
            gauge_max_started_at: None,
            full_combo_started_at: None,
            lane_keyon_started_at: std::array::from_fn(|_| Default::default()),
            lane_key_hold: std::array::from_fn(|_| Default::default()),
            lane_hcn_timer: std::array::from_fn(|_| Default::default()),
            last_hcn_gauge_at: None,
            lane_hcn_gauge_at: std::array::from_fn(|_| None),
        });
        let mut audio = TestAudio::default();
        let mut baseline = 0.0;
        for now in [0, 100_000, 200_000, 400_001, 600_001] {
            session.audio_clock =
                AudioClock::with_position(48_000, 0, now, Arc::new(AtomicU64::new(0)), true);
            advance_session_frame(&mut session, &mut audio);
            let opponent = session.opponent.independent.as_ref().unwrap();
            if now == 100_000 {
                baseline = opponent.gauge.current().value;
            }
            if !release {
                assert_eq!(opponent.gauge.current().value, session.gauge.current().value);
            }
        }
        let opponent = session.opponent.independent.as_ref().unwrap();
        if release {
            assert!(opponent.gauge.current().value < baseline);
        } else {
            assert!(opponent.gauge.current().value > baseline);
        }
    }
}

#[test]
fn judgement_display_latches_combo_at_each_dp_event() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.autoplay = None;
    session.score.combo = 4;
    session.score.max_combo = 4;

    for (lane, judge, time) in [
        (Lane::Key1, Judge::PGreat, 1_000_000),
        (Lane::Key8, Judge::PGreat, 1_100_000),
        (Lane::Key8, Judge::Bad, 1_200_000),
    ] {
        apply_judge_outcome(
            &mut session,
            JudgeOutcome {
                events: vec![JudgementEvent {
                    note_id: None,
                    lane,
                    judge,
                    side: TimingSide::Fast,
                    delta: TimeUs(0),
                    time: TimeUs(time),
                    affects_score: true,
                    advances_score: true,
                }],
                ..JudgeOutcome::default()
            },
        );
    }

    assert_eq!(
        session
            .recent_display_judgements
            .iter()
            .map(|event| (event.judgement.lane, event.combo))
            .collect::<Vec<_>>(),
        [(Lane::Key1, 5), (Lane::Key8, 6), (Lane::Key8, 0)]
    );
}

#[test]
fn battle_judgement_display_latches_each_players_combo() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.autoplay = None;
    session.score.combo = 4;
    session.opponent.score = Some(ScoreState { combo: 5, max_combo: 5, ..ScoreState::default() });
    session.display_only_lane_mask[Lane::Key8.index()] = true;

    apply_judge_outcome(
        &mut session,
        JudgeOutcome {
            events: vec![
                JudgementEvent {
                    note_id: None,
                    lane: Lane::Key1,
                    judge: Judge::PGreat,
                    side: TimingSide::Fast,
                    delta: TimeUs(0),
                    time: TimeUs(1_000_000),
                    affects_score: true,
                    advances_score: true,
                },
                JudgementEvent {
                    note_id: None,
                    lane: Lane::Key8,
                    judge: Judge::PGreat,
                    side: TimingSide::Fast,
                    delta: TimeUs(0),
                    time: TimeUs(1_000_000),
                    affects_score: true,
                    advances_score: true,
                },
            ],
            ..JudgeOutcome::default()
        },
    );

    assert_eq!(
        session
            .recent_display_judgements
            .iter()
            .map(|event| (event.judgement.lane, event.combo))
            .collect::<Vec<_>>(),
        [(Lane::Key1, 5), (Lane::Key8, 6)]
    );
}

#[test]
fn display_only_opponent_hcn_updates_only_opponent_gauge() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.gauge = GaugeState::new(bmz_core::clear::GaugeType::Normal, 160.0, 200);
    session.gauge.set_initial_value(50.0);
    session.opponent.gauge = Some(session.gauge.clone());
    session.display_only_lane_mask[Lane::Key8.index()] = true;
    session.lane_hcn_timer[Lane::Key8.index()] = Some(HcnLaneTimer {
        source: HoldTimerSource::Hcn(NoteId(1)),
        inclease: true,
        since: TimeUs(0),
        passing_count_us: 0,
    });
    session.last_hcn_gauge_at = Some(TimeUs(0));

    apply_hcn_gauge(&mut session, TimeUs(500_000));

    assert_eq!(session.gauge.current().value, 50.0);
    assert!(session.opponent.gauge.as_ref().unwrap().current().value > 50.0);
    // The interval contains two recoveries, at 200001 and 400001 microseconds.
    assert_eq!(session.opponent.gauge_increase_started_at, Some(TimeUs(400_001)));
}

#[test]
fn advance_session_frame_schedules_autoplay_keysounds() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.audio_mix.master_volume = 0.5;
    session.audio_mix.key_volume = 0.25;
    session.audio_mix.chart_normalization_gain = 0.5;
    session.audio_mix.normalize_chart_volume = true;
    // auto_keysound 設定OFFでもフルオートは schedule-ahead 経路を使う。
    assert!(!session.audio_mix.auto_keysound);
    let mut audio = TestAudio::default();

    let frame = advance_session_frame(&mut session, &mut audio);

    assert_eq!(frame.judgements.len(), 1);
    // 判定キー音と schedule-ahead の二重再生にならないこと。
    assert_eq!(audio.scheduled.len(), 1);
    assert_eq!(audio.scheduled[0].sound_id, SoundId(7));
    assert_eq!(audio.scheduled[0].start_frame, 0);
    assert_eq!(audio.scheduled[0].volume, 0.0625);
    assert_eq!(audio.scheduled[0].restart_policy, RestartPolicy::StopSameSound);
    assert!(
        !audio.scheduled[0].catch_up,
        "auto schedule-ahead keysounds must not catch_up into the sample attack"
    );
    assert_eq!(session.recent_judgements.len(), 1);
    assert!(session.auto_keysound_scheduler.next_note_index[Lane::Key1.index()] > 0);
}

#[test]
fn advance_session_frame_keeps_ready_until_chart_zero() {
    let mut session = session_with_autoplay(chart_with_keysound());
    let current_frame = Arc::new(AtomicU64::new(0));
    session.audio_clock =
        AudioClock::with_position(48_000, 0, -1_000_000, current_frame.clone(), true);
    let mut audio = TestAudio::default();

    let ready_frame = advance_session_frame(&mut session, &mut audio);

    assert_eq!(ready_frame.state, PlayState::Ready);
    assert!(ready_frame.judgements.is_empty());
    assert!(audio.scheduled.is_empty());
    assert_eq!(session.score.past_notes, 0);

    current_frame.store(48_000, std::sync::atomic::Ordering::Relaxed);
    let playing_frame = advance_session_frame(&mut session, &mut audio);

    assert_eq!(playing_frame.state, PlayState::Playing);
    assert_eq!(playing_frame.judgements.len(), 1);
    assert_eq!(audio.scheduled.len(), 1);
}

#[test]
fn session_frame_drains_ordered_skin_input_and_judgement_events() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.autoplay = None;

    process_session_input(&mut session, human_press(TimeUs(0)));
    process_session_input(&mut session, human_release(TimeUs(10_000)));
    session.state = PlayState::Finished;

    let mut audio = TestAudio::default();
    let frame = advance_session_frame(&mut session, &mut audio);

    assert_eq!(frame.skin_events.len(), 3);
    assert_eq!(frame.skin_events.iter().map(|event| event.sequence).collect::<Vec<_>>(), [0, 1, 2]);
    assert!(matches!(
        frame.skin_events[0].kind,
        SkinRuntimeEventKind::Input(InputEvent { kind: InputKind::Press, .. })
    ));
    assert!(matches!(
        frame.skin_events[1].kind,
        SkinRuntimeEventKind::Judgement(JudgementEvent { judge: Judge::PGreat, .. })
    ));
    assert!(matches!(
        frame.skin_events[2].kind,
        SkinRuntimeEventKind::Input(InputEvent { kind: InputKind::Release, .. })
    ));
    assert!(session.pending_skin_events.is_empty());

    let next_frame = advance_session_frame(&mut session, &mut audio);
    assert!(next_frame.skin_events.is_empty());
}

#[test]
fn skin_press_judgements_follow_their_own_outcomes_in_a_simultaneous_group() {
    use crate::replay::TimedInput;

    let mut chart = chart_with_keysound();
    let mut second = chart.lane_notes[Lane::Key1.index()][0].clone();
    second.id = NoteId(2);
    second.lane = Lane::Key2;
    second.time = TimeUs(50_000);
    chart.lane_notes[Lane::Key2.index()].push(second);
    chart.total_notes = 2;
    chart.end_time = TimeUs(50_000);
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    session.state = PlayState::Playing;
    let press = InputEvent { source: InputSource::Replay, ..human_press(TimeUs(0)) };
    let inputs = [
        press,
        InputEvent { lane: Lane::Key2, ..press },
        InputEvent { kind: InputKind::Release, ..press },
        press,
        InputEvent { lane: Lane::Key3, ..press },
    ];
    let judged = super::super::input::apply_timed_inputs(
        &mut session,
        inputs.into_iter().map(|input| TimedInput::new(input, None)).collect(),
        TimeUs(0),
    );
    assert_eq!(judged.len(), 3, "{judged:?}");
    assert_eq!(judged[0].judge, Judge::PGreat);
    assert_eq!(judged[1].side, TimingSide::Fast);
    assert_ne!(judged[1].judge, Judge::PGreat);
    assert_eq!(judged[2].judge, Judge::EmptyPoor, "{judged:?}");
    let events = &session.pending_skin_events;
    assert_eq!(events.len(), 8);
    for (event, input) in events.iter().zip(inputs) {
        assert_eq!(event.kind, SkinRuntimeEventKind::Input(input));
    }
    assert_eq!(events[0].press_judgement, Some((judged[0].judge, judged[0].side)));
    assert_eq!(events[1].press_judgement, Some((judged[1].judge, judged[1].side)));
    assert_eq!(events[2].press_judgement, None);
    assert_eq!(events[3].press_judgement, Some((judged[2].judge, judged[2].side)));
    assert!(events[4..].iter().all(|event| event.press_judgement.is_none()));
}

#[test]
fn skin_press_judgements_distinguish_empty_poor_from_a_deferred_ln() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.autoplay = None;
    process_session_input(&mut session, human_press(TimeUs(150_000)));
    assert_eq!(
        session.pending_skin_events[0].press_judgement,
        Some((Judge::EmptyPoor, TimingSide::Slow))
    );

    let mut session = session_with_autoplay(ln_chart_with_start_sound_and_end_sound(None));
    session.autoplay = None;
    process_session_input(&mut session, human_press(TimeUs(0)));
    process_session_input(&mut session, human_release(TimeUs(1_000_000)));
    assert!(session.pending_skin_events.iter().all(|event| event.press_judgement.is_none()));
}

#[test]
fn auto_key_release_emits_skin_release_event() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.lane_keyon_started_at[Lane::Key1.index()] = Some(TimeUs(0));
    session.lane_auto_release_at[Lane::Key1.index()] = Some(TimeUs(80_000));

    apply_auto_key_release(&mut session, TimeUs(80_000));

    assert!(matches!(
        session.pending_skin_events.as_slice(),
        [SkinRuntimeEvent {
            sequence: 0,
            press_judgement: None,
            kind: SkinRuntimeEventKind::Input(InputEvent {
                lane: Lane::Key1,
                kind: InputKind::Release,
                time: TimeUs(80_000),
                source: InputSource::Auto,
                ..
            }),
        }]
    ));
}

#[test]
fn empty_poor_schedules_target_note_keysound() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.autoplay = None;
    let mut audio = TestAudio::default();

    let judgements = process_session_input(&mut session, human_press(TimeUs(150_000)));
    schedule_keysounds(&mut session, &mut audio);

    assert_eq!(judgements.len(), 1);
    assert_eq!(judgements[0].judge, Judge::EmptyPoor);
    assert_eq!(judgements[0].note_id, None);
    assert_eq!(audio.scheduled.len(), 1);
    assert_eq!(audio.scheduled[0].sound_id, SoundId(7));
}

#[test]
fn note_press_schedules_primary_and_layered_keysounds() {
    let mut chart = chart_with_keysound();
    chart.lane_notes[Lane::Key1.index()][0].layered_sounds = vec![SoundId(8)];
    chart.sounds.push(SoundAssetRef { id: SoundId(8), path: "layer.wav".into(), slice: None });
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    let mut audio = TestAudio::default();

    process_session_input(&mut session, human_press(TimeUs(0)));
    schedule_keysounds(&mut session, &mut audio);

    assert_eq!(
        audio.scheduled.iter().map(|sound| sound.sound_id).collect::<Vec<_>>(),
        vec![SoundId(7), SoundId(8)]
    );
    assert!(audio.scheduled.iter().all(|sound| sound.note_id == Some(NoteId(1))));
    assert!(
        audio.scheduled.iter().all(|sound| !sound.catch_up),
        "manual judgement keysounds must not catch_up into the sample attack"
    );
}

#[test]
fn unjudged_press_after_empty_poor_window_uses_previous_playable_keysound() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.autoplay = None;
    let mut audio = TestAudio::default();

    let judgements = process_session_input(&mut session, human_press(TimeUs(800_000)));
    schedule_keysounds(&mut session, &mut audio);

    assert!(judgements.is_empty());
    assert_eq!(audio.scheduled.len(), 1);
    assert_eq!(audio.scheduled[0].sound_id, SoundId(7));
}

#[test]
fn suppressed_bss_reverse_press_does_not_play_fallback_keysound() {
    let mut chart = chart_with_keysound();
    let mut note = chart.lane_notes[Lane::Key1.index()].remove(0);
    note.lane = Lane::Scratch;
    note.time = TimeUs(20_000);
    chart.lane_notes[Lane::Scratch.index()].push(note);
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    session.judge.core.lanes[Lane::Scratch.index()].scratch_press_suppression =
        Some(ScratchPressSuppression {
            direction: ScratchDirection::Up,
            started_at: TimeUs(0),
            expires_at: TimeUs(30_000),
        });
    let input = InputEvent {
        lane: Lane::Scratch,
        kind: InputKind::Press,
        time: TimeUs(1_000),
        source: InputSource::Human,
        device_kind: InputDeviceKind::Controller,
        scratch_direction: Some(ScratchDirection::Up),
    };

    let judgements = process_session_input(&mut session, input);

    assert!(judgements.is_empty());
    assert!(session.pending_keysounds.is_empty());
}

#[test]
fn unjudged_press_after_empty_poor_window_prefers_previous_invisible_keysound() {
    for show_hidden_notes in [false, true] {
        let mut session = session_with_autoplay(chart_with_invisible_keysound());
        session.autoplay = None;
        session.show_hidden_notes = show_hidden_notes;
        let mut audio = TestAudio::default();

        let judgements = process_session_input(&mut session, human_press(TimeUs(800_000)));
        schedule_keysounds(&mut session, &mut audio);

        assert!(judgements.is_empty());
        assert_eq!(audio.scheduled.len(), 1);
        assert_eq!(audio.scheduled[0].sound_id, SoundId(8));
    }
}

#[test]
fn auto_keysound_fallback_flag_off_suppresses_empty_press_sound() {
    let mut session = session_with_autoplay(chart_with_invisible_keysound());
    session.autoplay = None;
    session.audio_mix.auto_keysound = true;
    // auto_keysound_fallback は既定 false。
    let mut audio = TestAudio::default();

    let judgements = process_session_input(&mut session, human_press(TimeUs(800_000)));
    schedule_keysounds(&mut session, &mut audio);

    assert!(judgements.is_empty());
    assert!(audio.scheduled.is_empty());
}

#[test]
fn auto_keysound_fallback_flag_on_plays_empty_press_sound() {
    let mut session = session_with_autoplay(chart_with_invisible_keysound());
    session.autoplay = None;
    session.audio_mix.auto_keysound = true;
    session.audio_mix.auto_keysound_fallback = true;
    let mut audio = TestAudio::default();

    let judgements = process_session_input(&mut session, human_press(TimeUs(800_000)));
    schedule_keysounds(&mut session, &mut audio);

    assert!(judgements.is_empty());
    assert_eq!(audio.scheduled.len(), 1);
    assert_eq!(audio.scheduled[0].sound_id, SoundId(8));
    assert_eq!(audio.scheduled[0].note_id, None);
}

#[test]
fn mine_hit_schedules_its_chart_keysound() {
    let mut chart = chart_with_mine(TimeUs(1_000_000), 12.5);
    chart.lane_notes[Lane::Key1.index()][0].sound = Some(SoundId(7));
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    let mut audio = TestAudio::default();

    let input = human_press(TimeUs(1_000_000));
    update_lane_key_states(&mut session, &[input]);
    process_session_input(&mut session, input);
    process_mine_passes(&mut session, input.time);
    schedule_keysounds(&mut session, &mut audio);

    assert_eq!(session.pending_mine_hits.len(), 1);
    assert_eq!(session.pending_mine_hits[0].damage, 12.5);
    assert_eq!(session.pending_mine_hits[0].sound, Some(SoundId(7)));
    assert_eq!(audio.scheduled.len(), 1);
    assert_eq!(audio.scheduled[0].sound_id, SoundId(7));
}

#[test]
fn auto_keysound_preserves_custom_mine_sound_on_hit() {
    let mut chart = chart_with_mine(TimeUs(1_000_000), 12.5);
    chart.lane_notes[Lane::Key1.index()][0].sound = Some(SoundId(7));
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    session.audio_mix.auto_keysound = true;
    let mut audio = TestAudio::default();

    let input = human_press(TimeUs(1_000_000));
    update_lane_key_states(&mut session, &[input]);
    process_session_input(&mut session, input);
    process_mine_passes(&mut session, input.time);
    schedule_keysounds(&mut session, &mut audio);

    // 自動キー音モードでも、auto_keysound_mine が既定 true なら
    // 地雷命中時の譜面指定音を鳴らす。
    assert_eq!(audio.scheduled.len(), 1);
    assert_eq!(audio.scheduled[0].sound_id, SoundId(7));
}

#[test]
fn auto_keysound_mine_flag_off_suppresses_mine_sound() {
    let mut chart = chart_with_mine(TimeUs(1_000_000), 12.5);
    chart.lane_notes[Lane::Key1.index()][0].sound = Some(SoundId(7));
    let mut session = session_with_autoplay(chart);
    session.autoplay = None;
    session.audio_mix.auto_keysound = true;
    session.audio_mix.auto_keysound_mine = false;
    let mut audio = TestAudio::default();

    let input = human_press(TimeUs(1_000_000));
    update_lane_key_states(&mut session, &[input]);
    process_session_input(&mut session, input);
    process_mine_passes(&mut session, input.time);
    schedule_keysounds(&mut session, &mut audio);

    // ダメージは変わらず入るが、音は鳴らさない。
    assert_eq!(session.pending_mine_hits.len(), 1);
    assert!(audio.scheduled.is_empty());
}

#[test]
fn ln_release_does_not_replay_start_keysound_when_end_has_no_sound() {
    let mut session = session_with_autoplay(ln_chart_with_start_sound_and_end_sound(None));
    session.autoplay = None;
    let mut audio = TestAudio::default();

    process_session_input(&mut session, human_press(TimeUs(0)));
    schedule_keysounds(&mut session, &mut audio);
    assert_eq!(audio.scheduled.len(), 1);
    assert_eq!(audio.scheduled[0].sound_id, SoundId(7));
    audio.scheduled.clear();

    process_session_input(&mut session, human_release(TimeUs(1_000_000)));
    schedule_keysounds(&mut session, &mut audio);

    assert!(audio.scheduled.is_empty());
}

#[test]
fn ln_release_plays_end_keysound_when_end_has_sound() {
    let mut session =
        session_with_autoplay(ln_chart_with_start_sound_and_end_sound(Some(SoundId(9))));
    session.autoplay = None;
    let mut audio = TestAudio::default();

    process_session_input(&mut session, human_press(TimeUs(0)));
    schedule_keysounds(&mut session, &mut audio);
    audio.scheduled.clear();

    process_session_input(&mut session, human_release(TimeUs(1_000_000)));
    schedule_keysounds(&mut session, &mut audio);

    assert_eq!(audio.scheduled.len(), 1);
    assert_eq!(audio.scheduled[0].sound_id, SoundId(9));
}

#[test]
fn early_bad_ln_release_mutes_held_start_keysound() {
    let mut session = session_with_autoplay(ln_chart_with_start_sound_and_end_sound(None));
    session.autoplay = None;

    process_session_input(&mut session, human_press(TimeUs(0)));
    session.pending_keysounds.clear();
    session.pending_keysound_volumes.clear();

    let judgements = process_session_input(&mut session, human_release(TimeUs(700_000)));

    assert_eq!(judgements.len(), 1);
    assert_eq!(judgements[0].judge, Judge::Bad);
    assert_eq!(session.pending_keysound_volumes, vec![(NoteId(1), 0.0)]);
}

#[test]
fn early_release_does_not_mute_bgm_sharing_the_long_note_sample() {
    use crate::runtime::GameplayRuntime;
    use bmz_audio::command::AudioEngineHandle;
    use bmz_audio::engine::AudioEngine;
    use bmz_audio::sample::DecodedSample;
    use bmz_chart::import::{BmsRandomSource, import_chart_bytes_with_random_source};

    // BGM starts at 750ms. Release before lookahead, while queued, and
    // after its voice has already replaced the LN start.
    for release_ms in [600, 700, 850] {
        let chart = import_chart_bytes_with_random_source(
            std::path::Path::new("shared.bms"),
            b"#PLAYER 1\n#TITLE Shared\n#BPM 120\n#LNTYPE 1\n#LNMODE 1\n#WAV01 loop.wav\n#00051:0101\n#00001:0000000100000000\n",
            BmsRandomSource::Seed(None),
            false,
        ).unwrap().chart;
        let mut engine = AudioEngine::new(48_000);
        for sound in &chart.sounds {
            engine.insert_sample(
                sound.id,
                DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.5; 48_000] },
            );
        }
        let audio = AudioEngineHandle::new(engine);
        let mut processor = audio.processor();
        let clock = Arc::new(AtomicU64::new(0));
        let mut session = session_with_autoplay(chart);
        session.audio_clock = AudioClock::with_position(48_000, 0, 0, clock.clone(), true);
        session.autoplay = None;
        let mut runtime = GameplayRuntime::new(session);
        for ms in (0..900).step_by(5) {
            let pos = ms as u64 * 48;
            clock.store(pos, std::sync::atomic::Ordering::Relaxed);
            if ms == 0 {
                runtime.session.conditional.pending_inputs.push(human_press(TimeUs(0)));
            } else if ms == release_ms {
                runtime.session.conditional.pending_inputs.push(human_release(TimeUs(ms * 1000)));
            }
            let frame = runtime.advance(&audio);
            if ms == release_ms {
                assert!(!frame.keysound_volumes.is_empty());
            }
            let mut output = [0.0; 480];
            processor.render_stereo(pos, &mut output);
            let expected = if (release_ms..750).contains(&ms) { 0.0 } else { 0.5 };
            assert_eq!(output[0], expected, "released at {release_ms}ms, rendering {ms}ms");
        }
    }
}

#[test]
fn input_offset_auto_adjust_uses_average_thresholds_in_both_directions() {
    let mut session = session_with_autoplay(chart_with_keysound());
    assert_eq!(session.scored_total_notes, 1); // Ten samples per batch.
    session.input_offset_auto_adjust = Some(InputOffsetAutoAdjustState::default());
    session.offsets.input_offset_us = 3_000;

    for (mean_us, step_us) in [(1_999, 0), (2_000, 1_000), (4_000, 1_000)] {
        for direction in [-1, 1] {
            session.offsets.visual_offset_us = 0;
            for _ in 0..10 {
                input::apply_input_offset_auto_adjust(&mut session, TimeUs(direction * mean_us));
            }

            assert_eq!(session.offsets.visual_offset_us, direction * step_us, "{mean_us}us");
            assert_eq!(session.offsets.input_offset_us, 3_000);
            assert_eq!(
                session.input_offset_auto_adjust,
                Some(InputOffsetAutoAdjustState::default())
            );
        }
    }
}

#[test]
fn input_offset_auto_adjust_clips_each_error_in_a_chart_sized_batch() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.scored_total_notes = 1_549;
    session.input_offset_auto_adjust = Some(InputOffsetAutoAdjustState::default());

    input::apply_input_offset_auto_adjust(&mut session, TimeUs(-100_000));
    input::apply_input_offset_auto_adjust(&mut session, TimeUs(90_000));
    input::apply_input_offset_auto_adjust(&mut session, TimeUs(80_000));
    for _ in 3..39 {
        input::apply_input_offset_auto_adjust(&mut session, TimeUs(0));
    }

    assert_eq!(session.offsets.visual_offset_us, 0);
    assert_eq!(
        session.input_offset_auto_adjust,
        Some(InputOffsetAutoAdjustState { sum_delta_us: 20_000, count: 39 })
    );

    input::apply_input_offset_auto_adjust(&mut session, TimeUs(0));
    assert_eq!(session.offsets.visual_offset_us, 0);
    assert_eq!(session.input_offset_auto_adjust, Some(InputOffsetAutoAdjustState::default()));
}

#[test]
fn timing_auto_adjust_uses_only_successful_player_owned_presses() {
    let empty = InputOffsetAutoAdjustState::default();
    let success = InputOffsetAutoAdjustState { sum_delta_us: 20_000, count: 1 };
    for (source, display_only, error, judge, expected) in [
        (InputSource::Human, false, 30_000, Judge::Great, success),
        (InputSource::Human, false, 100_000, Judge::Bad, empty),
        (InputSource::Human, true, 30_000, Judge::Great, empty),
        (InputSource::Replay, false, 30_000, Judge::Great, empty),
        (InputSource::Auto, false, 30_000, Judge::Great, empty),
    ] {
        let mut session = session_with_autoplay(chart_with_keysound());
        session.autoplay = None;
        session.input_offset_auto_adjust = Some(empty);
        session.display_only_lane_mask[Lane::Key1.index()] = display_only;

        let press = InputEvent { source, ..human_press(TimeUs(error)) };
        let events = process_session_input(&mut session, press);
        assert_eq!(events[0].judge, judge);
        assert_eq!(session.input_offset_auto_adjust, Some(expected));
    }
}

#[test]
fn input_offset_auto_adjust_stops_at_both_visual_offset_limits() {
    let mut session = session_with_autoplay(chart_with_keysound());
    assert_eq!(session.scored_total_notes, 1);
    session.input_offset_auto_adjust = Some(InputOffsetAutoAdjustState::default());

    for (limit, direction) in
        [(INPUT_OFFSET_AUTO_ADJUST_MIN_US, -1), (INPUT_OFFSET_AUTO_ADJUST_MAX_US, 1)]
    {
        session.offsets.visual_offset_us = limit - direction * 500;
        for _ in 0..10 {
            input::apply_input_offset_auto_adjust(&mut session, TimeUs(direction * 4_000));
        }
        assert_eq!(session.offsets.visual_offset_us, limit);
    }
}
