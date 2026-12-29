use super::*;

#[test]
fn miss_keysound_setting_preserves_score_and_uses_key_mix_without_auto_duplicates() {
    for enabled in [false, true] {
        for auto in [false, true] {
            let mut chart = chart_with_keysound();
            chart.lane_notes[Lane::Key1.index()][0].layered_sounds.push(SoundId(8));
            let mut session = session_with_autoplay(chart);
            // Miss-keysound policy is for human play; full auto uses schedule-ahead.
            session.autoplay = None;
            session.play_keysound_on_miss = enabled;
            session.audio_mix.auto_keysound = auto;
            session.audio_mix.master_volume = 0.8;
            session.audio_mix.key_volume = 0.5;
            session.audio_mix.chart_normalization_gain = 0.5;
            let events = process_misses(&mut session, TimeUs(130_000));
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].judge, Judge::Poor);
            assert_eq!(session.score.past_notes, 1);
            let mut audio = TestAudio::default();
            schedule_keysounds(&mut session, &mut audio);
            assert_eq!(audio.scheduled.len(), if enabled && !auto { 2 } else { 0 });
            for sound in audio.scheduled {
                assert_eq!(sound.start_frame, 0);
                assert!(sound.start_time.is_none());
                assert!(!sound.catch_up);
                assert!((sound.volume - 0.2).abs() < f32::EPSILON);
                assert_eq!(sound.restart_policy, RestartPolicy::StopSameSound);
            }
            assert!(session.pending_keysounds.is_empty());
        }
    }
}

#[test]
fn result_wait_extends_normal_completion_but_not_result_settlement() {
    let mut session = session_with_autoplay(chart_with_keysound());
    session.judge.process_input(&session.chart, human_press(TimeUs(0)));
    assert!(should_finish(&session, TimeUs(5_000_001)));
    session.result_wait_end_time = Some(TimeUs(8_000_000));
    assert!(result_is_settled(&session, TimeUs(200_001)));
    assert!(!should_finish(&session, TimeUs(5_000_001)));
    assert!(!should_finish(&session, TimeUs(13_000_000)));
    assert!(should_finish(&session, TimeUs(13_000_001)));
    assert_eq!(session.chart.end_time, TimeUs(0));
}

#[test]
fn miss_keysound_does_not_escape_display_only_or_viewer_seek_boundaries() {
    for seek in [false, true] {
        let mut session = session_with_autoplay(chart_with_keysound());
        session.play_keysound_on_miss = true;
        if seek {
            prepare_viewer_seek(&mut session, TimeUs(500_000));
        } else {
            session.display_only_lane_mask[Lane::Key1.index()] = true;
        }
        process_misses(&mut session, TimeUs(500_000));
        let mut audio = TestAudio::default();
        schedule_keysounds(&mut session, &mut audio);
        assert!(audio.scheduled.is_empty());
        assert!(session.pending_keysounds.is_empty());
    }
}

#[test]
fn local_battle_early_release_mutes_only_the_intended_player_on_shared_pcm() {
    use crate::runtime::GameplayRuntime;
    use bmz_audio::command::AudioEngineHandle;
    use bmz_audio::engine::AudioEngine;
    use bmz_audio::sample::DecodedSample;

    for auto in [false, true] {
        for release_right in [true, false] {
            let player = || {
                let mut game = session_with_autoplay(ln_chart_with_start_sound_and_end_sound(None));
                game.autoplay = None;
                game.audio_mix.auto_keysound = auto;
                game.conditional.pending_inputs.push(human_press(TimeUs(0)));
                game
            };
            let mut game = player();
            game.opponent.local = Some(Box::new(LocalBattlePlayer {
                session: player(),
                name: "2P".into(),
                guest: true,
                lane_edited: false,
                hispeed_transition_ms: 0,
                frame_judgements: Vec::new(),
            }));
            let clock = Arc::new(AtomicU64::new(0));
            game.audio_clock = AudioClock::with_position(48_000, 0, 0, clock.clone(), true);
            let mut runtime = GameplayRuntime::new(game);
            let mut engine = AudioEngine::new(48_000);
            engine.insert_sample(
                SoundId(7),
                DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.25; 48_000] },
            );
            let audio = AudioEngineHandle::new(engine);
            let mut processor = audio.processor();
            for ms in (0..800).step_by(5) {
                let pos = ms * 48;
                clock.store(pos, std::sync::atomic::Ordering::Relaxed);
                if ms == 700 {
                    let game = &mut runtime.session;
                    let releasing =
                        if release_right { game.local_player_mut().unwrap() } else { game };
                    releasing.conditional.pending_inputs.push(human_release(TimeUs(700_000)));
                }
                let frame = runtime.advance(&audio);
                if ms == 700 && !auto {
                    let note = if release_right { NoteId((1 << 31) | 1) } else { NoteId(1) };
                    assert_eq!(frame.keysound_volumes, [(note, 0.0)]);
                }
                let mut out = [0.0; 480];
                processor.render_stereo(pos, &mut out);
                // Automatic keysounds share a single track throughout the hold.
                let level = if auto || ms >= 700 { 0.25 } else { 0.5 };
                assert_eq!(out[0], level, "auto={auto} release_right={release_right} ms={ms}");
            }
        }
    }
}

#[test]
fn local_battle_hcn_miss_after_single_failure_keeps_both_voices_independent() {
    use bmz_core::clear::GaugeType;
    for end in [0, 50_000, 1_000_000] {
        for right_fails in [true, false] {
            let player = |fail| {
                let mut chart = chart_with_hcn_long_note();
                chart.long_notes[0].end_time = TimeUs(end);
                chart.lane_notes[Lane::Key1.index()][1].time = TimeUs(end);
                let mut game = session_with_autoplay(chart);
                game.judge = game.judge.with_chart_index(Arc::clone(&game.chart));
                game.autoplay = None;
                game.play_keysound_on_miss = true;
                if fail {
                    game.gauge = GaugeState::new(GaugeType::Hazard, 160.0, 2);
                }
                game
            };
            let mut primary = player(!right_fails);
            primary.opponent.local = Some(Box::new(LocalBattlePlayer {
                session: player(right_fails),
                name: "2P".into(),
                guest: true,
                lane_edited: false,
                hispeed_transition_ms: 0,
                frame_judgements: Vec::new(),
            }));
            let clock = Arc::new(AtomicU64::new(250_000));
            primary.audio_clock = AudioClock::with_position(1_000_000, 0, 0, clock.clone(), true);
            let mut audio = TestAudio::default();
            let frame = advance_session_frame(&mut primary, &mut audio);
            assert_eq!(frame.state, PlayState::Playing);
            let other = primary.local_player().unwrap();
            assert_eq!((primary.state, other.state), (PlayState::Playing, PlayState::Playing));
            assert_eq!(primary.gauge.current_closes_play_on_zero(), !right_fails);
            assert_eq!(other.gauge.current_closes_play_on_zero(), right_fails);
            // Both missed heads play. Only an ongoing hold gets a next-update mute.
            assert_eq!(audio.scheduled.len(), 2, "end={end} right_fails={right_fails}");
            let notes = [NoteId(1), NoteId((1 << 31) | 1)];
            assert_eq!(audio.scheduled[0].note_id, Some(notes[0]));
            assert_eq!(audio.scheduled[1].note_id, Some(notes[1]));
            assert_eq!(
                audio.scheduled[1].restart_policy,
                RestartPolicy::StopSameVoice(SoundId((1 << 31) | 7))
            );
            clock.store(251_000, std::sync::atomic::Ordering::Release);
            let next = advance_session_frame(&mut primary, &mut audio);
            if end > 250_000 {
                assert_eq!(next.keysound_volumes, notes.map(|id| (id, 0.0)));
            } else {
                assert!(next.keysound_volumes.is_empty());
            }
        }
    }
}

#[test]
fn local_battle_mine_failure_still_mutes_the_previous_hcn_miss() {
    use bmz_core::clear::GaugeType;
    for right_fails in [true, false] {
        let mut chart = chart_with_hcn_long_note();
        chart.lane_notes[Lane::Key2.index()].push(NoteEvent {
            id: NoteId(3),
            lane: Lane::Key2,
            kind: NoteKind::Mine,
            tick: ChartTick(48),
            sub_tick: 0,
            time: TimeUs(251_000),
            sound: None,
            layered_sounds: Vec::new(),
            damage: Some(100.0),
        });
        let player = |fail| {
            let mut game = session_with_autoplay(chart.clone());
            game.autoplay = None;
            game.play_keysound_on_miss = true;
            game.gauge = GaugeState::new(GaugeType::Hard, 160.0, 2);
            if fail {
                game.lane_key_hold[Lane::Key2.index()].update(InputKind::Press, None);
                game.lane_keyon_started_at[Lane::Key2.index()] = Some(TimeUs(0));
            }
            game
        };
        let mut primary = player(!right_fails);
        primary.opponent.local = Some(Box::new(LocalBattlePlayer {
            session: player(right_fails),
            name: "2P".into(),
            guest: true,
            lane_edited: false,
            hispeed_transition_ms: 0,
            frame_judgements: Vec::new(),
        }));
        let clock = Arc::new(AtomicU64::new(250_000));
        primary.audio_clock = AudioClock::with_position(1_000_000, 0, 0, clock.clone(), true);
        let mut audio = TestAudio::default();
        assert!(advance_session_frame(&mut primary, &mut audio).keysound_volumes.is_empty());
        assert_eq!(audio.scheduled.len(), 2);
        clock.store(251_000, std::sync::atomic::Ordering::Release);
        let frame = advance_session_frame(&mut primary, &mut audio);
        assert_eq!(frame.state, PlayState::Playing);
        let other = primary.local_player().unwrap();
        assert_eq!((primary.state, other.state), (PlayState::Playing, PlayState::Playing));
        assert_eq!(primary.gauge.current_closes_play_on_zero(), !right_fails);
        assert_eq!(other.gauge.current_closes_play_on_zero(), right_fails);
        assert_eq!(frame.keysound_volumes, [(NoteId(1), 0.0), (NoteId((1 << 31) | 1), 0.0)]);
        clock.store(252_000, std::sync::atomic::Ordering::Release);
        assert!(advance_session_frame(&mut primary, &mut audio).keysound_volumes.is_empty());
    }
}

#[test]
fn missed_hcn_head_resets_prior_lane_mute_before_muting_new_voice() {
    for previous in [None, Some(false), Some(true)] {
        let mut session = session_with_autoplay(chart_with_hcn_long_note());
        session.autoplay = None;
        session.play_keysound_on_miss = true;
        process_misses(&mut session, TimeUs(130_000));
        // A frame jump can retain the mute state of the preceding HCN.
        session.lane_hcn_keysound_muted[Lane::Key1.index()] = previous;
        update_hcn_lane_timers(&mut session, TimeUs(130_000));
        assert_eq!(session.lane_hcn_keysound_muted[Lane::Key1.index()], None);
        assert!(session.pending_keysound_volumes.is_empty());
        let mut audio = TestAudio::default();
        schedule_keysounds(&mut session, &mut audio);
        assert_eq!(audio.scheduled.len(), 1);
        assert_eq!(audio.scheduled[0].note_id, Some(NoteId(1)));
        update_hcn_lane_timers(&mut session, TimeUs(131_000));
        assert_eq!(session.lane_hcn_keysound_muted[Lane::Key1.index()], Some(true));
        assert_eq!(session.pending_keysound_volumes, [(NoteId(1), 0.0)]);
    }
}
