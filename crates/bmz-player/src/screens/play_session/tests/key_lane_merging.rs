use bmz_audio_contract::queue::ScheduledSoundQueue;
use bmz_chart::model::{LongNoteMode, LongNotePair, LongNoteStyle, NoteEvent, NoteKind};
use bmz_core::judge::Judge;
use bmz_core::time::ChartTick;
use bmz_gameplay::session::{SessionFrame, advance_session_frame};

use super::*;
use crate::config::profile_config::{KeyboardBindingSlotConfig, LaneConfig};
use crate::input::shared::SharedInputBackend;

const RULES: [RuleMode; 3] = [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx];

fn profile_with_two_keys(rule: RuleMode) -> ProfileConfig {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.rule_mode = rule;
    profile.play.additional_rules = RULES.to_vec();
    profile.input.keyboard_release_bounce_ms = 0;
    let bindings = &mut profile.input.play.get_mut("7k").unwrap().bindings;
    let x = bindings
        .iter_mut()
        .find(|binding| binding.device == "keyboard" && binding.control == "X")
        .unwrap();
    x.lane = Some(LaneConfig::Key1);
    x.keyboard_slot = Some(KeyboardBindingSlotConfig::Secondary);
    profile
}

fn key_event(backend: &SharedInputBackend, key: &str, kind: InputKind, time: i64) {
    backend.push_shared_event(DeviceInputEvent {
        device: crate::input::winit::W_KEYBOARD_DEVICE_ID,
        control: PhysicalControl::KeyboardKey(key.into()),
        kind,
        timestamp: DeviceTimestamp::MonotonicNs(time as u128 * 1_000),
        bounce_policy: Default::default(),
    });
}

fn key1_chart(times: &[i64]) -> PlayableChart {
    let mut chart = chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7);
    chart.lane_notes[Lane::Key1.index()] = times
        .iter()
        .enumerate()
        .map(|(index, &time)| NoteEvent {
            id: NoteId(index as u32 + 1),
            lane: Lane::Key1,
            kind: NoteKind::Tap,
            tick: ChartTick(index as u64 * 192),
            sub_tick: 0,
            time: TimeUs(time),
            sound: Some(SoundId(1)),
            layered_sounds: Vec::new(),
            damage: None,
        })
        .collect();
    chart.total_notes = times.len() as u32;
    chart.end_time = TimeUs(*times.last().unwrap());
    chart
}

fn advance(session: &mut GameSession, audio: &mut ScheduledSoundQueue, time: i64) -> SessionFrame {
    session.audio_clock.pause_at(TimeUs(time));
    advance_session_frame(session, audio)
}

#[test]
fn multiple_key_bindings_share_scoring_keysounds_and_replay_for_every_rule() {
    let chart = Arc::new(key1_chart(&[2_000_000, 2_100_000, 3_000_000]));
    for rule in RULES {
        for simultaneous in [false, true] {
            let profile = profile_with_two_keys(rule);
            let backend = SharedInputBackend::default();
            let mut live = build_game_session_with_input_backend(
                chart.clone(),
                &profile,
                PlaySessionOptions { compare_rules: true, ..Default::default() },
                Box::new(backend.clone()),
            );
            let mut audio = ScheduledSoundQueue::new();

            key_event(&backend, "Z", InputKind::Press, 2_000_000);
            if simultaneous {
                key_event(&backend, "X", InputKind::Press, 2_000_000);
            }
            advance(&mut live, &mut audio, 2_000_000);
            assert_eq!(live.score.ex_score(), 2);
            assert_eq!(audio.len(), 1);

            if !simultaneous {
                key_event(&backend, "X", InputKind::Press, 2_100_000);
            }
            let second = advance(&mut live, &mut audio, 2_100_000);
            assert_eq!(live.score.ex_score(), 2);
            assert_eq!(audio.len(), 1);
            assert!(second.skin_events.is_empty());
            assert_eq!(live.lane_keyon_started_at[Lane::Key1.index()], Some(TimeUs(2_000_000)));
            assert_eq!(live.replay_recorder.events.len(), 1);

            key_event(&backend, "Z", InputKind::Release, 2_150_000);
            key_event(&backend, "X", InputKind::Release, 2_150_000);
            advance(&mut live, &mut audio, 2_150_000);
            key_event(&backend, "X", InputKind::Press, 3_000_000);
            advance(&mut live, &mut audio, 3_000_000);
            advance(&mut live, &mut audio, 3_600_000);
            assert_eq!((live.score.ex_score(), live.score.bp(), live.score.past_notes), (4, 1, 3));
            assert_eq!(audio.len(), 2);
            assert_eq!(live.comparisons.len(), RULES.len() - 1);
            for comparison in &live.comparisons {
                assert_eq!(comparison.session.score.ghost, live.score.ghost);
            }
            let events = live.replay_recorder.events;
            assert_eq!(
                events.iter().map(|event| (event.kind, event.time)).collect::<Vec<_>>(),
                [
                    (InputKind::Press, TimeUs(2_000_000)),
                    (InputKind::Release, TimeUs(2_150_000)),
                    (InputKind::Press, TimeUs(3_000_000)),
                ]
            );

            let mut replay = build_game_session(
                chart.clone(),
                &profile,
                PlaySessionOptions {
                    replay_player: Some(ReplayPlayer::new(events)),
                    ..Default::default()
                },
            );
            advance(&mut replay, &mut ScheduledSoundQueue::new(), 3_600_000);
            assert_eq!(replay.score.ghost, live.score.ghost);
        }
    }
}

#[test]
fn releasing_one_binding_ends_an_ln_even_if_another_key_stays_down() {
    let mut chart = key1_chart(&[1_000_000, 2_000_000]);
    let notes = &mut chart.lane_notes[Lane::Key1.index()];
    notes[0].kind = NoteKind::LongStart;
    notes[1].kind = NoteKind::LongEnd;
    notes[1].sound = None;
    chart.total_notes = 1;
    chart.long_notes.push(LongNotePair {
        lane: Lane::Key1,
        style: LongNoteStyle::ChannelPair,
        mode: Some(LongNoteMode::Ln),
        start_note_id: notes[0].id,
        end_note_id: notes[1].id,
        start_tick: notes[0].tick,
        start_sub_tick: 0,
        end_tick: notes[1].tick,
        end_sub_tick: 0,
        start_time: notes[0].time,
        end_time: notes[1].time,
        sound: notes[0].sound,
    });
    let profile = profile_with_two_keys(RuleMode::Lr2Oraja);
    let backend = SharedInputBackend::default();
    let mut session = build_game_session_with_input_backend(
        Arc::new(chart),
        &profile,
        PlaySessionOptions::default(),
        Box::new(backend.clone()),
    );
    let mut audio = ScheduledSoundQueue::new();
    key_event(&backend, "Z", InputKind::Press, 1_000_000);
    advance(&mut session, &mut audio, 1_000_000);
    key_event(&backend, "X", InputKind::Press, 1_250_000);
    advance(&mut session, &mut audio, 1_250_000);
    assert_eq!(session.score.past_notes, 0);

    key_event(&backend, "X", InputKind::Release, 1_500_000);
    let early = advance(&mut session, &mut audio, 1_500_000);
    assert!(early.judgements.iter().any(|event| event.judge == Judge::Bad));
    assert_eq!(session.score.past_notes, 1);
    assert_eq!(session.lane_keyon_started_at[Lane::Key1.index()], None);
    assert_eq!(session.replay_recorder.events.len(), 2);
}
