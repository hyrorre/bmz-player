use super::*;
use crate::config::play_input::{gamepad_play_binding_for_device, play_binding};
use crate::config::profile_config::{GaugeTypeConfig, LaneConfig, PlayModeInputConfig};
use crate::input::shared::SharedInputBackend;
use crate::local_battle::Player2Options;
use bmz_audio::queue::{RestartPolicy, ScheduledSoundQueue};
use bmz_core::time::ChartTick;
use bmz_gameplay::session::{PlayState, SessionFrame, advance_session_frame};

fn local_options(host: &ProfileConfig) -> PlaySessionOptions {
    PlaySessionOptions {
        session_mode: SessionMode::LocalBattle,
        local_battle: Some(Box::new(Player2Options::from_profile(host, true))),
        gamepad_slots: GamepadSlotMap::from_device_ids([Some(DeviceId(11)), Some(DeviceId(22))]),
        score_save_disabled: true,
        ..Default::default()
    }
}

fn prepare(
    mode: KeyMode,
    p1: GaugeTypeConfig,
    p2: GaugeTypeConfig,
) -> (GameSession, SharedInputBackend, ScheduledSoundQueue) {
    prepare_with_chart(mode, p1, p2, RuleMode::Beatoraja, |_| {})
}

fn prepare_with_chart(
    mode: KeyMode,
    p1: GaugeTypeConfig,
    p2: GaugeTypeConfig,
    rule: RuleMode,
    customize: impl FnOnce(&mut PlayableChart),
) -> (GameSession, SharedInputBackend, ScheduledSoundQueue) {
    let mut profile = ProfileConfig::new_default("host", "Host", 1);
    profile.normalize_play_mode_configs();
    let modes = PlayKeyModes::from_import(mode);
    let input_mode = modes.input();
    profile.activate_play_mode(input_mode);
    profile.play.rule_mode = rule;
    profile.play.gauge = p1;
    profile.lane.hispeed = 2.75;
    profile.input.keyboard_release_bounce_ms = 0;
    profile.input.play.insert(
        input_mode.local_battle_bindings().play_map_key().into(),
        PlayModeInputConfig {
            inherit: None,
            bindings: vec![
                play_binding("Z", LaneConfig::Key1),
                play_binding("M", LaneConfig::Key8),
                play_binding("A", LaneConfig::Scratch),
                play_binding("L", LaneConfig::Scratch2),
                gamepad_play_binding_for_device("gamepad1", "Button1", LaneConfig::Key1),
                gamepad_play_binding_for_device("gamepad2", "Button1", LaneConfig::Key8),
            ],
            ..Default::default()
        },
    );
    let mut opts = local_options(&profile);
    let other = opts.local_battle.as_mut().unwrap();
    other.gauge = p2;
    other.mode_mut(input_mode).hispeed = 4.25;
    other.mode_mut(input_mode).visual_offset_us = 37_000;
    other.mode_mut(input_mode).lane_effect = LaneEffectConfig::Sudden;
    other.mode_mut(input_mode).sudden = 275;
    let mut source = chart();
    source.metadata.key_modes = modes;
    for id in 1..=2 {
        let mut tap = note(id, Lane::Key1, i64::from(id) * 1_000_000);
        tap.sound = Some(SoundId(9));
        source.lane_notes[Lane::Key1.index()].push(tap);
    }
    source.total_notes = 2;
    source.end_time = TimeUs(3_000_000);
    source.bgm_events.push(bmz_chart::model::SoundEvent {
        tick: ChartTick(192),
        sub_tick: 0,
        time: TimeUs(2_000_000),
        sound: SoundId(3),
    });
    customize(&mut source);
    let input = SharedInputBackend::default();
    let session = build_game_session_with_input_backend(
        Arc::new(source),
        &profile,
        opts,
        Box::new(input.clone()),
    );
    (session, input, ScheduledSoundQueue::new())
}

fn key(input: &SharedInputBackend, right: bool, controller: bool, kind: InputKind) {
    let (device, control) = if controller {
        (DeviceId(if right { 22 } else { 11 }), PhysicalControl::GamepadButton("Button1".into()))
    } else {
        (
            crate::input::winit::W_KEYBOARD_DEVICE_ID,
            PhysicalControl::KeyboardKey(if right { "M" } else { "Z" }.into()),
        )
    };
    input.push_shared_event(DeviceInputEvent {
        device,
        control,
        kind,
        timestamp: DeviceTimestamp::Unknown,
        bounce_policy: Default::default(),
    });
}

fn advance(session: &mut GameSession, audio: &mut ScheduledSoundQueue, time: i64) -> SessionFrame {
    session.audio_clock.pause_at(TimeUs(time));
    advance_session_frame(session, audio)
}

#[test]
fn local_battle_ready_rebases_both_held_keys_before_mines_and_scratch_motion() {
    use bmz_gameplay::session::drain_pre_ready_visual_inputs;
    let (mut game, input, mut audio) = prepare_with_chart(
        KeyMode::K7,
        GaugeTypeConfig::Hard,
        GaugeTypeConfig::Hard,
        RuleMode::Beatoraja,
        |chart| {
            let mine = &mut chart.lane_notes[Lane::Key1.index()][0];
            mine.kind = bmz_chart::model::NoteKind::Mine;
            mine.damage = Some(10.0);
            chart.total_notes = 1;
        },
    );
    for right in [false, true] {
        key(&input, right, false, InputKind::Press);
    }
    drain_pre_ready_visual_inputs(&mut game, TimeUs(2_000_000));
    drain_pre_ready_visual_inputs(&mut game, TimeUs(5_000_000));
    advance(&mut game, &mut audio, -1_000_000);
    for side in [&game, game.local_player().unwrap()] {
        assert_eq!(side.lane_keyon_started_at[Lane::Key1.index()], Some(TimeUs(-4_000_000)));
    }
    for key in ["A", "L"] {
        input.push_shared_event(DeviceInputEvent {
            device: crate::input::winit::W_KEYBOARD_DEVICE_ID,
            control: PhysicalControl::KeyboardKey(key.into()),
            kind: InputKind::Press,
            timestamp: DeviceTimestamp::Unknown,
            bounce_policy: Default::default(),
        });
    }
    advance(&mut game, &mut audio, -500_000);
    for side in [&game, game.local_player().unwrap()] {
        assert_eq!(side.lane_scratch_angle_delta_ms[Lane::Scratch.index()], 0);
    }
    advance(&mut game, &mut audio, 0);
    let frame = advance(&mut game, &mut audio, 1_000_000);
    assert_eq!(frame.mine_hits.len(), 2);
    assert_eq!(frame.mine_hits[0].lane, Lane::Key1);
    assert_eq!(frame.mine_hits[1].lane, Lane::Key8);
    for side in [&game, game.local_player().unwrap()] {
        assert!(side.gauge.current().value < 100.0);
    }
}

#[test]
fn local_battle_ready_scratch_holds_survive_only_on_the_manual_side() {
    for right in [true, false] {
        let (mut game, input, mut audio) =
            prepare(KeyMode::K7, GaugeTypeConfig::Normal, GaugeTypeConfig::Normal);
        let auto = if right { game.local_player_mut().unwrap() } else { &mut game };
        auto.auto_scratch_lanes[Lane::Scratch.index()] = true;
        auto.autoplay =
            Some(bmz_gameplay::autoplay::AutoplayController::for_lanes(&[Lane::Scratch]));
        let observed = crate::gameplay_runtime::PlaySessionObservation::from_session(&game);
        assert!(!observed.uses_playback_rate_keys());
        let scratch = |kind| {
            for key in ["A", "L"] {
                input.push_shared_event(DeviceInputEvent {
                    device: crate::input::winit::W_KEYBOARD_DEVICE_ID,
                    control: PhysicalControl::KeyboardKey(key.into()),
                    kind,
                    timestamp: DeviceTimestamp::Unknown,
                    bounce_policy: Default::default(),
                });
            }
        };
        scratch(InputKind::Press);
        advance(&mut game, &mut audio, -100_000);
        advance(&mut game, &mut audio, 0);
        let held = |s: &GameSession| s.lane_key_hold[Lane::Scratch.index()].is_held();
        assert_eq!(held(&game), right);
        assert_eq!(held(game.local_player().unwrap()), !right);
        scratch(InputKind::Release);
        advance(&mut game, &mut audio, 50_000);
        assert!(!held(&game) && !held(game.local_player().unwrap()));
    }
}

#[test]
fn independent_keyboards_and_controllers_share_one_song_and_keep_two_sp_judges() {
    for mode in [KeyMode::K5, KeyMode::K7] {
        for controller in [false, true] {
            let (mut game, input, mut audio) =
                prepare(mode, GaugeTypeConfig::Normal, GaugeTypeConfig::Hard);
            assert_eq!(game.key_modes().input().raw(), mode);
            assert_eq!(game.key_modes().rule().raw(), mode);
            assert_eq!(game.hispeed, 2.75);
            let second = game.local_player().unwrap();
            assert_eq!(second.key_modes(), PlayKeyModes::from_import(mode));
            assert_eq!(second.hispeed, 4.25);
            assert_eq!(second.offsets.visual_offset_us, 37_000);
            assert_eq!(second.lane_cover, 0.275);
            assert_eq!(second.gauge.current().definition.gauge_type, GaugeType::Hard);
            assert!(game.comparisons.is_empty() && game.opponent.independent.is_none());
            assert!(game.autoplay.is_none() && second.autoplay.is_none());
            key(&input, true, controller, InputKind::Press);
            advance(&mut game, &mut audio, -100_000);
            assert!(game.local_player().unwrap().lane_key_hold[Lane::Key1.index()].is_held());
            assert!(!game.lane_key_hold[Lane::Key1.index()].is_held());
            key(&input, true, controller, InputKind::Release);
            advance(&mut game, &mut audio, -50_000);
            advance(&mut game, &mut audio, 0);
            key(&input, true, controller, InputKind::Press);
            advance(&mut game, &mut audio, 1_000_000);
            assert_eq!(game.score.ex_score(), 0);
            assert_eq!(game.local_player().unwrap().score.ex_score(), 2);
            key(&input, true, controller, InputKind::Release);
            advance(&mut game, &mut audio, 1_200_000);
            key(&input, false, controller, InputKind::Press);
            key(&input, true, controller, InputKind::Press);
            let frame = advance(&mut game, &mut audio, 2_000_000);
            assert_eq!(frame.state, PlayState::Playing);
            assert_eq!(game.score.ex_score(), 2);
            assert_eq!(game.local_player().unwrap().score.ex_score(), 4);
            assert!(game.all_notes_processed());
            let snapshot = crate::screens::play_snapshot::build_render_snapshot(
                &game,
                TimeUs(2_000_000),
                &game.recent_judgements,
                None,
            );
            assert_eq!(snapshot.layout_key_mode().raw(), game.key_modes().bindings().raw());
            assert_eq!(snapshot.total_notes, 2);
            let other = snapshot.opponent.as_ref().unwrap();
            assert_eq!((other.ex_score, other.total_notes, other.combo), (4, 2, 2));
            assert_eq!(other.local.as_ref().unwrap().visual_offset_ms, 37);
            assert!(
                snapshot.recent_judgements.iter().any(|j| j.lane == Lane::Key8 && j.combo == 2)
            );
            assert!(
                snapshot.recent_judgements.iter().any(|j| j.lane == Lane::Key1 && j.combo == 1)
            );
            let sounds: Vec<_> = audio.drain_all().collect();
            assert_eq!(sounds.iter().filter(|s| s.sound_id == SoundId(3)).count(), 1);
            assert_eq!(sounds.iter().filter(|s| s.sound_id == SoundId(9)).count(), 3);
            assert_eq!(
                sounds
                    .iter()
                    .filter(|s| matches!(s.restart_policy, RestartPolicy::StopSameVoice(_)))
                    .count(),
                2
            );
            assert_eq!(advance(&mut game, &mut audio, 10_000_000).state, PlayState::Finished);
            assert!(game.battle_settled_at().is_some());
        }
    }
}

#[test]
fn auto_keysounds_share_a_single_track_even_without_scheduling_ahead() {
    for ahead in [false, true] {
        let (mut game, _, mut audio) =
            prepare(KeyMode::K7, GaugeTypeConfig::Normal, GaugeTypeConfig::Normal);
        game.audio_clock.schedule_ahead = ahead;
        game.audio_mix.auto_keysound = true;
        advance(&mut game, &mut audio, 0);
        advance(&mut game, &mut audio, 2_000_000);
        let sounds: Vec<_> = audio.drain_all().collect();
        assert_eq!(sounds.iter().filter(|s| s.sound_id == SoundId(9)).count(), 2);
        assert_eq!(sounds.iter().filter(|s| s.sound_id == SoundId(3)).count(), 1);
    }
}

fn double_failure_game(
    mode: KeyMode,
    rule: RuleMode,
    lane: Lane,
    second_tap: i64,
) -> (GameSession, ScheduledSoundQueue) {
    use bmz_chart::model::{JudgeRankKind, JudgeRankSpec};
    let (game, _, audio) =
        prepare_with_chart(mode, GaugeTypeConfig::Hazard, GaugeTypeConfig::Hazard, rule, |chart| {
            chart.metadata.judge_rank_spec =
                Some(JudgeRankSpec { kind: JudgeRankKind::BmsRank, value: 2 });
            chart.lane_notes[Lane::Key1.index()].pop();
            chart.lane_notes[lane.index()].push(note(2, lane, second_tap));
        });
    (game, audio)
}

fn queue_second_tap(game: &mut GameSession, right: bool, lane: Lane, time: i64) {
    use bmz_core::input::{InputEvent, InputSource};
    let player = if right { game.local_player_mut().unwrap() } else { game };
    player.conditional.pending_inputs.push(InputEvent {
        lane,
        kind: InputKind::Press,
        time: TimeUs(time),
        source: InputSource::Human,
        device_kind: Default::default(),
        scratch_direction: None,
    });
}

fn charge_game(
    mode: LongNoteMode,
    gauge: GaugeTypeConfig,
    tap: i64,
) -> (GameSession, ScheduledSoundQueue) {
    use bmz_chart::model::{JudgeRankKind, JudgeRankSpec, LongNoteStyle};
    let (game, _, audio) =
        prepare_with_chart(KeyMode::K7, gauge, gauge, RuleMode::Beatoraja, |chart| {
            chart.metadata.judge_rank_spec =
                Some(JudgeRankSpec { kind: JudgeRankKind::BmsRank, value: 2 });
            let notes = &mut chart.lane_notes[Lane::Key1.index()];
            notes[0].kind = NoteKind::LongStart;
            notes[1].kind = NoteKind::LongEnd;
            chart.long_notes.push(LongNotePair {
                lane: Lane::Key1,
                style: LongNoteStyle::ChannelPair,
                mode: Some(mode),
                start_note_id: notes[0].id,
                end_note_id: notes[1].id,
                start_tick: notes[0].tick,
                start_sub_tick: 0,
                end_tick: notes[1].tick,
                end_sub_tick: 0,
                start_time: notes[0].time,
                end_time: notes[1].time,
                sound: None,
            });
            chart.lane_notes[Lane::Key2.index()].push(note(3, Lane::Key2, tap));
            chart.total_notes = 3;
        });
    (game, audio)
}

#[test]
fn local_battle_empty_free_zone_closes_both_before_the_next_press() {
    for split in [false, true] {
        let (mut game, _, mut audio) = prepare_with_chart(
            KeyMode::K7,
            GaugeTypeConfig::Hazard,
            GaugeTypeConfig::Hazard,
            RuleMode::Beatoraja,
            |chart| {
                let mut end = note(1, Lane::Key1, 1_500_000);
                end.kind = NoteKind::FreeZoneEnd;
                chart.metadata.free_zones.push(bmz_chart::model::FreeZone {
                    note_id: end.id,
                    lane: end.lane,
                    start_tick: ChartTick(0),
                    start_sub_tick: 0,
                    end_tick: end.tick,
                    end_sub_tick: 0,
                    start_time: TimeUs(1_000_000),
                    end_time: end.time,
                    inner_notes: vec![],
                });
                chart.lane_notes[Lane::Key1.index()] = vec![end];
                chart.lane_notes[Lane::Key2.index()].push(note(2, Lane::Key2, 1_500_500));
            },
        );
        advance(&mut game, &mut audio, 0);
        assert_eq!(advance(&mut game, &mut audio, 1_499_999).state, PlayState::Playing);
        queue_second_tap(&mut game, false, Lane::Key2, 1_500_500);
        if split {
            assert_eq!(advance(&mut game, &mut audio, 1_500_000).state, PlayState::Failed);
        }
        assert_eq!(advance(&mut game, &mut audio, 1_501_000).state, PlayState::Failed);
        for player in [&game, game.local_player().unwrap()] {
            assert_eq!(player.score.ex_score(), 0);
            assert_eq!(player.scoring_closed_at, Some(TimeUs(1_500_000)));
        }
    }
}

#[test]
fn local_battle_deferred_bad_closes_both_before_a_later_press() {
    for (mode, end) in [(LongNoteMode::Ln, 2_000_001), (LongNoteMode::Hln, 2_000_000)] {
        let (mut game, mut audio) = charge_game(mode, GaugeTypeConfig::Hazard, 2_000_500);
        advance(&mut game, &mut audio, 0);
        for side in [false, true] {
            queue_second_tap(&mut game, side, Lane::Key1, 1_190_000);
        }
        advance(&mut game, &mut audio, 1_190_000);
        assert_eq!(advance(&mut game, &mut audio, end - 1).state, PlayState::Playing);
        queue_second_tap(&mut game, true, Lane::Key2, 2_000_500);
        assert_eq!(advance(&mut game, &mut audio, 2_001_000).state, PlayState::Failed);
        for player in [&game, game.local_player().unwrap()] {
            assert_eq!(player.score.ex_score(), 0);
            assert_eq!(player.scoring_closed_at, Some(TimeUs(end)));
        }
    }
}

#[test]
fn local_battle_hcn_damage_closes_both_before_a_later_submillisecond_press() {
    for right in [false, true] {
        for split in [false, true] {
            let (mut game, mut audio) =
                charge_game(LongNoteMode::Hcn, GaugeTypeConfig::ExHard, 1_410_500);
            advance(&mut game, &mut audio, 0);
            advance(&mut game, &mut audio, 1_210_001);
            game.gauge.set_initial_value(4.0);
            game.local_player_mut().unwrap().gauge.set_initial_value(4.0);
            assert_eq!(advance(&mut game, &mut audio, 1_410_001).state, PlayState::Playing);
            queue_second_tap(&mut game, right, Lane::Key2, 1_410_500);
            if split {
                assert_eq!(advance(&mut game, &mut audio, 1_410_002).state, PlayState::Failed);
            }
            assert_eq!(advance(&mut game, &mut audio, 1_411_001).state, PlayState::Failed);
            for player in [&game, game.local_player().unwrap()] {
                assert_eq!(player.score.ex_score(), 0);
                assert_eq!(player.scoring_closed_at, Some(TimeUs(1_410_002)));
            }
        }
    }
}

#[test]
fn local_battle_charge_tail_closes_both_before_a_later_submillisecond_press() {
    for mode in [LongNoteMode::Cn, LongNoteMode::Hcn] {
        for right in [false, true] {
            for split in [false, true] {
                let (mut game, mut audio) = charge_game(mode, GaugeTypeConfig::Hazard, 2_210_500);
                advance(&mut game, &mut audio, 0);
                for side in [false, true] {
                    queue_second_tap(&mut game, side, Lane::Key1, 1_000_000);
                }
                advance(&mut game, &mut audio, 1_000_000);
                assert_eq!(advance(&mut game, &mut audio, 2_210_000).state, PlayState::Playing);
                queue_second_tap(&mut game, right, Lane::Key2, 2_210_500);
                if split {
                    assert_eq!(advance(&mut game, &mut audio, 2_210_001).state, PlayState::Failed);
                }
                assert_eq!(advance(&mut game, &mut audio, 2_211_000).state, PlayState::Failed);
                for player in [&game, game.local_player().unwrap()] {
                    assert_eq!(player.score.ex_score(), 2, "{mode:?} {right} {split}");
                    assert_eq!(player.scoring_closed_at, Some(TimeUs(2_210_001)));
                }
            }
        }
    }
}

#[test]
fn local_battle_double_failure_cuts_off_the_same_inputs_across_wake_intervals() {
    for (rule, before) in [(RuleMode::Lr2, 1_200_000), (RuleMode::Beatoraja, 1_210_000)] {
        for right in [false, true] {
            for split in [false, true] {
                let (mut game, mut audio) =
                    double_failure_game(KeyMode::K7, rule, Lane::Key1, 1_200_000);
                advance(&mut game, &mut audio, 0);
                assert_eq!(advance(&mut game, &mut audio, before).state, PlayState::Playing);
                queue_second_tap(&mut game, right, Lane::Key1, before + 2_000);
                if split {
                    assert_eq!(
                        advance(&mut game, &mut audio, before + 1_000).state,
                        PlayState::Failed
                    );
                }
                let frame = advance(&mut game, &mut audio, before + 2_000);
                assert_eq!(frame.state, PlayState::Failed);
                for player in [&game, game.local_player().unwrap()] {
                    assert_eq!(player.score.ex_score(), 0, "{rule:?} {right} {split}");
                    assert_eq!(player.score.past_notes, 1);
                    assert!(player.scoring_closed_at.unwrap() <= TimeUs(before + 1_000));
                }
            }
        }
    }
}

#[test]
fn local_battle_counts_the_whole_closing_lr2_poll_but_no_later_beatoraja_press() {
    for (rule, time, ex) in [(RuleMode::Lr2, 1_201_500, 2), (RuleMode::Beatoraja, 1_210_500, 0)] {
        let (mut game, mut audio) = double_failure_game(KeyMode::K7, rule, Lane::Key2, time);
        advance(&mut game, &mut audio, 1_200_000);
        for right in [false, true] {
            queue_second_tap(&mut game, right, Lane::Key2, time);
        }
        assert_eq!(advance(&mut game, &mut audio, 1_212_000).state, PlayState::Failed);
        for side in [&game, game.local_player().unwrap()] {
            assert_eq!(side.score.ex_score(), ex, "{rule:?}");
        }
    }
}

#[test]
fn local_battle_double_failure_respects_each_sides_input_delivery_grace() {
    for rule in [RuleMode::Lr2, RuleMode::Beatoraja] {
        for right in [false, true] {
            for split in [false, true] {
                let (mut game, mut audio) =
                    double_failure_game(KeyMode::K7, rule, Lane::Key2, 1_240_000);
                let delayed = if right { &mut game } else { game.local_player_mut().unwrap() };
                delayed.offsets.input_offset_us = -50_000;
                advance(&mut game, &mut audio, 1_200_000);
                // One gauge is already empty at 1240 ms. The other side's miss is
                // pending until 1254 ms (LR2) or just after 1263 ms (beatoraja).
                queue_second_tap(&mut game, right, Lane::Key2, 1_240_000);
                if split {
                    assert_eq!(advance(&mut game, &mut audio, 1_240_000).state, PlayState::Playing);
                }
                assert_eq!(advance(&mut game, &mut audio, 1_270_000).state, PlayState::Failed);
                let player = if right { game.local_player().unwrap() } else { &game };
                assert_eq!(player.score.ex_score(), 2, "{rule:?} {right} {split}");
            }
        }
    }
}

#[test]
fn local_battle_double_failure_orders_received_inputs_within_delivery_grace() {
    // The first miss at RANK 2 uses the SP windows, including FIVEKEYS.
    for (mode, rule, miss) in [
        (KeyMode::K5, RuleMode::Lr2, 1_201_000),
        (KeyMode::K7, RuleMode::Lr2, 1_201_000),
        (KeyMode::K5, RuleMode::Beatoraja, 1_112_501),
        (KeyMode::K7, RuleMode::Beatoraja, 1_210_001),
    ] {
        let tap = miss + 52_000;
        for right in [false, true] {
            // With -50 ms, the second miss is due 53 ms later. A received
            // edge can bring it forward to the edge's physical timestamp.
            for (arrival, expected_ex) in [(miss + 51_000, 0), (miss + 53_000, 2)] {
                for split in [false, true] {
                    let (mut game, mut audio) = double_failure_game(mode, rule, Lane::Key2, tap);
                    let delayed = if right { &mut game } else { game.local_player_mut().unwrap() };
                    delayed.offsets.input_offset_us = -50_000;
                    advance(&mut game, &mut audio, 0);
                    advance(&mut game, &mut audio, miss + 49_000);
                    let mut inputs = [
                        (tap, right, Lane::Key2, tap),
                        (arrival, !right, Lane::Key3, arrival - 50_000),
                    ];
                    inputs.sort_by_key(|input| input.0);
                    for (at, side, lane, time) in inputs {
                        queue_second_tap(&mut game, side, lane, time);
                        if split {
                            advance(&mut game, &mut audio, at);
                        }
                    }
                    let frame = advance(&mut game, &mut audio, miss + 53_000);
                    assert_eq!(frame.state, PlayState::Failed);
                    let player = if right { game.local_player().unwrap() } else { &game };
                    assert_eq!(
                        player.score.ex_score(),
                        expected_ex,
                        "{mode:?} {rule:?} {right} {split}"
                    );
                    assert_eq!(game.battle_settled_at(), Some(TimeUs(arrival)));
                }
            }
        }
    }
}

#[test]
fn local_battle_keeps_press_results_when_merging_both_skin_event_streams() {
    use bmz_gameplay::session::SkinRuntimeEventKind;
    for rule in [RuleMode::Beatoraja, RuleMode::Lr2] {
        let (mut game, input, mut audio) = prepare_with_chart(
            KeyMode::K7,
            GaugeTypeConfig::Normal,
            GaugeTypeConfig::Normal,
            rule,
            |_| {},
        );
        advance(&mut game, &mut audio, 0);
        for right in [false, true] {
            key(&input, right, false, InputKind::Press);
        }
        let frame = advance(&mut game, &mut audio, 1_005_000);
        assert!(frame.skin_events.windows(2).all(|pair| pair[0].sequence < pair[1].sequence));
        let presses: Vec<_> = frame
            .skin_events
            .iter()
            .filter_map(|event| {
                let SkinRuntimeEventKind::Input(input) = &event.kind else { return None };
                Some((input.lane, event.press_judgement))
            })
            .collect();
        let hit = Some((bmz_core::judge::Judge::PGreat, bmz_core::judge::TimingSide::Slow));
        assert_eq!(presses, [(Lane::Key1, hit), (Lane::Key8, hit)], "{rule:?}");
    }
}

#[test]
fn either_side_keeps_scoring_after_failing_without_losing_the_shared_bgm() {
    for rule in RuleMode::ALL {
        for loser_is_right in [false, true] {
            let (mut game, input, mut audio) = prepare_with_chart(
                KeyMode::K7,
                GaugeTypeConfig::Hazard,
                GaugeTypeConfig::Hazard,
                rule,
                |_| {},
            );
            advance(&mut game, &mut audio, 0);
            key(&input, !loser_is_right, false, InputKind::Press);
            advance(&mut game, &mut audio, 1_000_000);
            key(&input, !loser_is_right, false, InputKind::Release);
            let frame = advance(&mut game, &mut audio, 1_500_000);
            assert_eq!(frame.state, PlayState::Playing);
            let other = game.local_player().unwrap();
            assert_eq!((game.state, other.state), (PlayState::Playing, PlayState::Playing));
            assert_eq!(game.gauge.current_closes_play_on_zero(), !loser_is_right, "{rule:?}");
            assert_eq!(other.gauge.current_closes_play_on_zero(), loser_is_right, "{rule:?}");
            assert!(!game.all_notes_processed());
            assert!(game.battle_settled_at().is_none());
            key(&input, loser_is_right, false, InputKind::Press);
            key(&input, !loser_is_right, false, InputKind::Press);
            advance(&mut game, &mut audio, 2_000_000);
            let winner = if loser_is_right { &game } else { game.local_player().unwrap() };
            let failed = if loser_is_right { game.local_player().unwrap() } else { &game };
            assert_eq!(winner.score.ex_score(), 4, "{rule:?}");
            assert_eq!(failed.score.ex_score(), 2, "{rule:?}");
            assert!(failed.gauge.current_closes_play_on_zero());
            assert_eq!(failed.gauge.current().value, 0.0);
            let sounds: Vec<_> = audio.drain_all().collect();
            assert_eq!(sounds.iter().filter(|s| s.sound_id == SoundId(3)).count(), 1);
            assert_eq!(sounds.iter().filter(|s| s.sound_id == SoundId(9)).count(), 3);
            assert_eq!(advance(&mut game, &mut audio, 10_000_000).state, PlayState::Finished);
            let (winner, failed) = if loser_is_right {
                (&game, game.local_player().unwrap())
            } else {
                (game.local_player().unwrap(), &game)
            };
            use crate::screens::play_finish::play_result_from_session;
            use bmz_core::clear::ClearType;
            assert_eq!(play_result_from_session(failed).clear_type, ClearType::Failed);
            assert_ne!(play_result_from_session(winner).clear_type, ClearType::Failed);
        }
    }
    let (mut game, _, mut audio) =
        prepare(KeyMode::K5, GaugeTypeConfig::Hazard, GaugeTypeConfig::Hazard);
    assert_eq!(advance(&mut game, &mut audio, 1_500_000).state, PlayState::Failed);
    assert!(game.battle_settled_at().is_some());
}

#[test]
fn local_battle_random_branch_uses_registered_gauge_and_resolved_lane_options() {
    use crate::config::profile_config::{BottomShiftableGaugeConfig, GaugeAutoShiftConfig};
    use bmz_core::key_mode::SourceKeyMode;
    for (registered, resolved) in
        [(SourceKeyMode::K7, KeyMode::K5), (SourceKeyMode::K5, KeyMode::K7)]
    {
        let host = ProfileConfig::new_default("host", "Host", 1);
        let mut source = chart();
        source.metadata.registered_key_mode = Some(registered);
        source.metadata.key_modes = PlayKeyModes::from_import(resolved);
        let mut options = local_options(&host);
        let player = options.local_battle.as_mut().unwrap();
        player.gauge = GaugeTypeConfig::Hard;
        let shift = player.shift_mut(registered).unwrap();
        shift.gauge_auto_shift = GaugeAutoShiftConfig::HardToGroove;
        shift.bottom_shiftable_gauge = BottomShiftableGaugeConfig::Easy;
        let mode = player.mode_mut(source.metadata.key_modes.input());
        mode.visual_offset_us = 11_000;
        mode.judge.as_mut().unwrap().input_offset_us = -13_000;
        mode.hispeed_auto_adjust = false;
        mode.lift_enabled = true;
        mode.lift = 120;
        mode.lane_effect = mode.lane_effect.with_hidden_enabled(true).with_sudden_enabled(true);
        mode.sudden = 220;
        mode.hidden = 160;
        let game = build_game_session(Arc::new(source), &host, options);
        let other = game.local_player().unwrap();
        assert_eq!(other.gauge.auto_shift_mode, GaugeAutoShiftMode::HardToGroove);
        assert_eq!(other.gauge.bottom_shiftable_gauge, GaugeType::Easy);
        assert_eq!(other.offsets.visual_offset_us, 11_000);
        assert_eq!(other.offsets.input_offset_us, -13_000);
        assert!(!other.hispeed_auto_adjust);
        assert!(other.lift_enabled && other.hidden_enabled && other.lanecover_enabled);
        assert_eq!((other.lift, other.lane_cover, other.hidden_cover), (0.12, 0.22, 0.16));
    }
}

#[test]
fn local_battle_applies_gauge_auto_shift_before_testing_for_a_double_failure() {
    use crate::config::profile_config::GaugeAutoShiftConfig;

    let host = ProfileConfig::new_default("host", "Host", 1);
    for mode in [KeyMode::K5, KeyMode::K7] {
        for right_shifts in [true, false] {
            let mut source = chart();
            source.metadata.key_modes = PlayKeyModes::from_import(mode);
            source.lane_notes[Lane::Key1.index()] =
                vec![note(1, Lane::Key1, 1_000_000), note(2, Lane::Key1, 2_000_000)];
            source.total_notes = 2;
            source.end_time = TimeUs(3_000_000);
            let mut opts = local_options(&host);
            opts.gauge_override = Some(GaugeType::Hazard);
            let player = opts.local_battle.as_mut().unwrap();
            player.gauge = GaugeTypeConfig::Hazard;
            if right_shifts {
                player.shift_mut(source.profile_key_mode()).unwrap().gauge_auto_shift =
                    GaugeAutoShiftConfig::HardToGroove;
            } else {
                opts.gauge_auto_shift = GaugeAutoShiftMode::HardToGroove;
            }
            let mut game = build_game_session_with_input_backend(
                Arc::new(source),
                &host,
                opts,
                Box::new(SharedInputBackend::default()),
            );
            let mut audio = ScheduledSoundQueue::new();
            assert_eq!(advance(&mut game, &mut audio, 1_500_000).state, PlayState::Playing);
            let other = game.local_player().unwrap();
            let (failed, shifted) = if right_shifts { (&game, other) } else { (other, &game) };
            assert!(failed.gauge.current_closes_play_on_zero());
            assert_eq!(shifted.gauge.current().definition.gauge_type, GaugeType::Normal);
            assert!(!shifted.gauge.current_closes_play_on_zero());
        }
    }
}

#[test]
fn single_failure_keeps_held_keys_until_physical_release_and_plays_late_bgm() {
    for loser_is_right in [true, false] {
        let (mut game, input, mut audio) =
            prepare(KeyMode::K7, GaugeTypeConfig::Hazard, GaugeTypeConfig::Hazard);
        Arc::make_mut(&mut game.chart).bgm_events[0].time = TimeUs(12_000_000);
        advance(&mut game, &mut audio, 0);
        for side in [false, true] {
            key(&input, side, false, InputKind::Press);
        }
        advance(&mut game, &mut audio, 1_000_000);
        key(&input, !loser_is_right, false, InputKind::Release);
        advance(&mut game, &mut audio, 1_200_000);
        key(&input, !loser_is_right, false, InputKind::Press);
        advance(&mut game, &mut audio, 2_000_000);
        let frame = advance(&mut game, &mut audio, 2_500_000);
        assert_eq!(frame.state, PlayState::Playing);
        let failed = if loser_is_right { game.local_player().unwrap() } else { &game };
        assert!(failed.gauge.current_closes_play_on_zero());
        assert!(failed.lane_key_hold[Lane::Key1.index()].is_held());
        key(&input, loser_is_right, false, InputKind::Release);
        let frame = advance(&mut game, &mut audio, 2_600_000);
        let lane = if loser_is_right { Lane::Key8 } else { Lane::Key1 };
        assert!(frame.skin_events.iter().any(|e| matches!(&e.kind,
            bmz_gameplay::session::SkinRuntimeEventKind::Input(i)
                if i.lane == lane && i.kind == InputKind::Release)));
        let failed = if loser_is_right { game.local_player().unwrap() } else { &game };
        assert_eq!(failed.state, PlayState::Playing);
        assert!(!failed.lane_key_hold[Lane::Key1.index()].is_held());
        assert!(failed.lane_keyon_started_at[Lane::Key1.index()].is_none());
        assert!(failed.lane_keyoff_started_at[Lane::Key1.index()].is_some());
        assert_eq!(advance(&mut game, &mut audio, 10_000_000).state, PlayState::Playing);
        assert_eq!(advance(&mut game, &mut audio, 12_100_000).state, PlayState::Finished);
        assert_eq!(audio.drain_all().filter(|s| s.sound_id == SoundId(3)).count(), 1);
    }
}

#[test]
fn local_battle_extra_note_placement_precedes_all_scratch_and_bgm_deduplication() {
    // Five simultaneous keys leave no free key at +125 ms. ALL-SCR would
    // open a candidate on only one side if applied before EXTRA NOTE.
    let (path, db, id) = super::extra_notes::library_from_bms(
        "#TITLE Common\n#BPM 120\n#WAV01 X.wav\n#WAV02 Y.wav\n#00111:01\n#00112:01\n#00113:01\n#00114:01\n#00115:01\n#00101:00020000000000000000000000000000\n#00211:01\n",
    );
    let host = ProfileConfig::new_default("host", "Host", 1);
    let mut opts = local_options(&host);
    opts.arrange = ArrangeOption::AllScratch;
    opts.arrange_2p = ArrangeOption::Normal;
    opts.assist.extra_note_depth = 16;
    opts.assist.extra_note_scratch = false;
    for auto in [false, true] {
        opts.local_battle.as_mut().unwrap().auto_scratch = auto;
        let prepared = prepare_play_chart(&db, id, &opts, false).unwrap();
        let second = prepared.opponent_chart.unwrap();
        assert_eq!(prepared.chart.bgm_events.len(), 1);
        assert!(second.bgm_events.is_empty());
        assert_eq!(prepared.chart.total_notes, second.total_notes);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn local_battle_shares_assist_draws_across_arrangements_and_same_layout_retries() {
    let (path, db, id) = super::extra_notes::library_from_bms(
        "#TITLE Common\n#BPM 150\n#WAV01 key.wav\n#00111:01\n#00219:01\n#00313:01\n#00414:01\n",
    );
    let host = ProfileConfig::new_default("host", "Host", 1);
    let mut opts = local_options(&host);
    opts.arrange_2p = ArrangeOption::Mirror;
    opts.assist.long_note_mode = crate::config::profile_config::AssistLongNoteMode::AddCn;
    opts.assist.long_note_rate = 0.5;
    for trainer in [None, Some(2)] {
        opts.arrange =
            if trainer.is_some() { ArrangeOption::Random } else { ArrangeOption::Normal };
        opts.arrange_seed = Some(1);
        opts.arrange_seed_2p = Some(2);
        opts.random_trainer_seed = trainer;
        let first = prepare_play_chart(&db, id, &opts, false).unwrap();
        let pairs = |chart: &PlayableChart| {
            chart
                .long_notes
                .iter()
                .map(|pair| (pair.start_time, pair.end_time, pair.mode))
                .collect::<Vec<_>>()
        };
        let expected = pairs(&first.chart);
        assert_eq!(pairs(first.opponent_chart.as_ref().unwrap()), expected);
        let mut retry = opts.clone();
        retry.random_trainer_seed = None;
        retry.arrange_seed = first.applied_arrange.seed;
        retry.arrange_seed_2p = first.applied_arrange.seed_2p;
        retry.arrange_pattern = first.applied_arrange.pattern;
        let same = prepare_play_chart(&db, id, &retry, false).unwrap();
        assert_eq!(pairs(&same.chart), expected);
        assert_eq!(pairs(same.opponent_chart.as_ref().unwrap()), expected);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn distinct_input_offsets_and_stop_requests_respect_both_boundaries() {
    let (mut game, input, mut audio) =
        prepare(KeyMode::K7, GaugeTypeConfig::Normal, GaugeTypeConfig::Normal);
    game.local_player_mut().unwrap().offsets.input_offset_us = 30_000;
    advance(&mut game, &mut audio, 0);
    key(&input, true, false, InputKind::Press);
    advance(&mut game, &mut audio, 970_000);
    assert_eq!(game.local_player().unwrap().score.ex_score(), 0);
    key(&input, false, false, InputKind::Press);
    advance(&mut game, &mut audio, 1_000_000);
    assert_eq!(game.score.ex_score(), 2);
    assert_eq!(game.local_player().unwrap().score.ex_score(), 2);
    assert!(game.request_manual_stop());
    assert_eq!(game.play_state(), PlayState::Failed);
    assert!(game.manually_stopped && game.local_player().unwrap().manually_stopped);
    let snapshot = crate::screens::play_snapshot::build_render_snapshot(
        &game,
        TimeUs(1_000_000),
        &game.recent_judgements,
        None,
    );
    let other = snapshot.opponent.unwrap();
    assert!(other.local.as_ref().unwrap().aborted);
    assert_eq!(other.local_outcome(snapshot.ex_score, snapshot.total_notes), None);
    let (mut game, _, mut audio) =
        prepare(KeyMode::K7, GaugeTypeConfig::Normal, GaugeTypeConfig::Normal);
    advance(&mut game, &mut audio, 0);
    game.scoring_closed_at = Some(TimeUs(1));
    assert!(game.request_manual_stop());
    assert_eq!(game.state, PlayState::Finished);
    assert!(!game.manually_stopped);
    assert_eq!(game.play_state(), PlayState::Failed);
}

#[test]
fn same_source_preload_keeps_arrangement_and_assist_metadata_per_side() {
    let (path, db, id) = super::extra_notes::library_from_bms(
        "#TITLE Local\n#BPM 150\n#WAV01 key.wav\n#00111:01\n#00219:01\n#00316:01\n#00101:01\n#RANDOM 2\n#IF 1\n#00311:01\n#ENDIF\n#IF 2\n#00312:01\n#ENDIF\n#ENDRANDOM\n",
    );
    let host = ProfileConfig::new_default("host", "Host", 1);
    let mut opts = local_options(&host);
    opts.arrange = ArrangeOption::Random;
    opts.arrange_2p = ArrangeOption::Random;
    let same = prepare_play_chart(&db, id, &opts, false).unwrap();
    assert!(same.score_save_disabled);
    assert_eq!(same.chart.metadata.key_modes, PlayKeyModes::from_import(KeyMode::K7));
    let second = same.opponent_chart.as_deref().unwrap();
    assert_eq!(lanes_for_notes(&same.chart), lanes_for_notes(second));
    assert!(second.bgm_events.is_empty());
    assert_eq!(same.applied_arrange.seed, same.applied_arrange.seed_2p);
    let both = same.applied_arrange.display_pattern();
    for key in 1..=7 {
        assert_eq!(both[key + 7], both[key] + 7);
    }
    opts.arrange = ArrangeOption::Normal;
    opts.arrange_2p = ArrangeOption::RandomEx;
    opts.arrange_seed_2p = Some(67);
    let right = prepare_play_chart(&db, id, &opts, false).unwrap();
    assert!(right.applied_arrange.pattern.is_none());
    let display = right.applied_arrange.display_pattern();
    let other = right.opponent_chart.as_deref().unwrap();
    for &lane in KeyMode::K7.active_lanes() {
        let dest = bmz_gameplay::session::second_player_lane(lane);
        let source = Lane::ALL[usize::from(display[dest.index()])];
        let original =
            if source == Lane::Scratch2 { Lane::Scratch } else { Lane::ALL[source.index() - 7] };
        assert_eq!(
            other.notes_for_lane(lane).iter().map(|n| n.time).collect::<Vec<_>>(),
            right.chart.notes_for_lane(original).iter().map(|n| n.time).collect::<Vec<_>>()
        );
    }
    opts.arrange_2p = ArrangeOption::Mirror;
    opts.local_battle.as_mut().unwrap().auto_scratch = true;
    let mixed = prepare_play_chart(&db, id, &opts, false).unwrap();
    let second = mixed.opponent_chart.as_deref().unwrap();
    assert_eq!(mixed.applied_arrange.arrange_2p, ArrangeOption::Mirror);
    assert_eq!(mixed.chart.total_notes, second.total_notes + 1);
    assert_eq!(mixed.chart.bgm_events.len(), 1);
    assert_eq!(second.bgm_events.len(), 1);
    assert!(mixed.assist_runtime.score_update_enabled());
    assert!(!mixed.player2_assist.unwrap().score_update_enabled());
    opts.autoplay = true;
    assert!(prepare_play_chart(&db, id, &opts, false).is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn local_battle_retry_restores_both_sp_layouts_and_the_shared_branches() {
    use crate::screens::play_start::{
        PlayStartOptions, apply_arrange_override, play_session_options_from_start,
    };
    use ArrangeOption::{Mirror, Random, SRandom};
    use SRandomScheme::{Legacy40MsV1, Lm120HzV1};
    let host = ProfileConfig::new_default("host", "Host", 1);
    for (mode, last) in [(KeyMode::K5, 5), (KeyMode::K7, 9)] {
        let (path, db, id) = super::extra_notes::library_from_bms(&format!(
            "#PLAYER 1\n#TITLE Local retry\n#BPM 150\n#WAV01 key.wav\n\
             #0011{last}:01010101\n#00216:01\n#00211:00010101\n\
             #RANDOM 2\n#IF 1\n#00311:01\n#ENDIF\n#IF 2\n#00312:01\n#ENDIF\n#ENDRANDOM\n\
             #SWITCH 2\n#CASE 1\n#00413:01\n#SKIP\n#CASE 2\n#00414:01\n#ENDSW\n"
        ));
        for rule in [RuleMode::Beatoraja, RuleMode::Lr2] {
            for (left, right, correction) in [
                (Random, Random, Lm120HzV1),
                (Mirror, Random, Lm120HzV1),
                (Random, SRandom, Lm120HzV1),
                (SRandom, Random, Lm120HzV1),
                (SRandom, SRandom, Lm120HzV1),
                (SRandom, SRandom, Legacy40MsV1),
            ] {
                let mut start = PlayStartOptions {
                    session_mode: SessionMode::LocalBattle,
                    local_battle: local_options(&host).local_battle,
                    arrange: left,
                    arrange_2p: right,
                    s_random_scheme: Lm120HzV1,
                    s_random_scheme_2p: Some(correction),
                    ..Default::default()
                };
                let prepare = |start| {
                    let mut options = play_session_options_from_start(&Default::default(), start);
                    options.rule_mode = rule;
                    assert!(options.score_save_disabled && !options.compare_rules);
                    prepare_play_chart(&db, id, &options, false).unwrap()
                };
                let first = prepare(start.clone());
                let second = first.opponent_chart.as_ref().unwrap();
                let case = format!("{mode:?} {rule:?} {left:?} {right:?} {correction:?}");
                assert_eq!(
                    first.chart.metadata.key_modes,
                    PlayKeyModes::from_import(mode),
                    "{case}"
                );
                assert_eq!(first.chart.metadata.key_modes, second.metadata.key_modes, "{case}");
                assert_eq!(first.chart.total_notes, second.total_notes, "{case}");
                if left == right && correction == Lm120HzV1 {
                    assert_eq!(lanes_for_notes(&first.chart), lanes_for_notes(second), "{case}");
                }
                apply_arrange_override(&mut start, &first.applied_arrange);
                let retry = prepare(start);
                assert_eq!(
                    retry.applied_arrange.bms_random_choices,
                    first.applied_arrange.bms_random_choices,
                    "{case}"
                );
                assert_eq!(
                    retry.applied_arrange.bms_switch_choices,
                    first.applied_arrange.bms_switch_choices,
                    "{case}"
                );
                assert_eq!(
                    lanes_for_notes(&retry.chart),
                    lanes_for_notes(&first.chart),
                    "1P {case}"
                );
                assert_eq!(
                    lanes_for_notes(retry.opponent_chart.as_ref().unwrap()),
                    lanes_for_notes(second),
                    "2P {case}"
                );
            }
        }
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn local_battle_uses_the_default_score_branch_for_both_humans() {
    let (path, db, id) = super::extra_notes::library_from_bms(
        "#PLAYER 1\n#TITLE Branch\n#BPM 120\n#WAV01 key.wav\n#00019:01\n\
         #CONDITIONAL 0.75\n#WHEN SCORE>=0\n#00111:0101\n\
         #DEFAULT\n#00112:01\n#ENDCONDITIONAL\n",
    );
    let host = ProfileConfig::new_default("host", "Host", 1);
    for rule_mode in [RuleMode::Beatoraja, RuleMode::Lr2] {
        let normal = PlaySessionOptions { rule_mode, ..Default::default() };
        let solo = prepare_play_chart(&db, id, &normal, false).unwrap();
        assert!(solo.chart.metadata.conditional.is_some());
        let options = PlaySessionOptions { rule_mode, ..local_options(&host) };
        let battle = prepare_play_chart(&db, id, &options, false).unwrap();
        for chart in [&battle.chart, battle.opponent_chart.as_ref().unwrap()] {
            assert!(chart.metadata.conditional.is_none());
            assert!(chart.notes_for_lane(Lane::Key1).is_empty());
            assert_eq!(chart.notes_for_lane(Lane::Key2).len(), 1);
            assert_eq!(chart.total_notes, 2);
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn local_battle_rejects_double_charts_at_preload() {
    let host = ProfileConfig::new_default("host", "Host", 1);
    for last in [5, 9] {
        let (path, db, id) = super::extra_notes::library_from_bms(&format!(
            "#PLAYER 3\n#TITLE DP\n#BPM 150\n#WAV01 key.wav\n#00111:01\n#0022{last}:01\n"
        ));
        assert!(prepare_play_chart(&db, id, &local_options(&host), false).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
