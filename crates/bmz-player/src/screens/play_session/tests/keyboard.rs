use super::*;
use crate::config::key_config::{KeyBindingSlot, restore_key_mode_defaults};
use crate::config::profile_config::PLAY_MODE_CONFIG_MODES;
use crate::input::shared::SharedInputBackend;
use crate::storage::replay::{ReplayFile, load_replay, save_replay};
use bmz_audio_contract::queue::ScheduledSoundQueue;
use bmz_core::input::InputDeviceKind;
use bmz_gameplay::session::advance_session_frame;

fn all_lanes(mode: KeyMode, simultaneous: bool) -> PlayableChart {
    let mut chart = chart();
    chart.metadata.key_modes = PlayKeyModes::from_import(mode);
    for (column, &lane) in mode.active_lanes().iter().enumerate() {
        let at = 2_000_000 + if simultaneous { 0 } else { column as i64 * 180_000 };
        chart.lane_notes[lane.index()].push(note(column as u32 + 1, lane, at));
        chart.end_time = TimeUs(at + 500_000);
    }
    chart.total_notes = mode.lane_count() as u32;
    chart
}

fn advance(session: &mut GameSession, at: i64) {
    session.audio_clock.pause_at(TimeUs(at));
    advance_session_frame(session, &mut ScheduledSoundQueue::new());
}

#[test]
fn midi_chords_survive_profile_roundtrip_record_save_and_rescore_in_every_mode() {
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(PLAY_MODE_CONFIG_MODES.len(), 10);
    for mode in PLAY_MODE_CONFIG_MODES {
        let mut profile = ProfileConfig::new_default("midi", "MIDI", 1);
        if !mode.is_keyboard() {
            restore_key_mode_defaults(&mut profile.input, mode, KeyBindingSlot::Midi).unwrap();
        }
        let mut profile: ProfileConfig =
            toml::from_str(&toml::to_string(&profile).unwrap()).unwrap();
        let bindings =
            crate::config::play_input::resolve_play_bindings(&profile.input, mode).unwrap();
        let controls: Vec<_> = mode
            .active_lanes()
            .iter()
            .map(|&lane| {
                let binding = bindings
                    .iter()
                    .find(|entry| entry.device == "midi" && entry.lane == Some(lane))
                    .unwrap();
                PhysicalControl::Midi(binding.control.clone())
            })
            .collect();
        let source = Arc::new(all_lanes(mode, true));
        for rule in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
            profile.play.rule_mode = rule;
            let backend = SharedInputBackend::default();
            let mut live = build_game_session_with_input_backend(
                source.clone(),
                &profile,
                PlaySessionOptions::default(),
                Box::new(backend.clone()),
            );
            for (at, kind) in [(2_000_000, InputKind::Press), (2_080_000, InputKind::Release)] {
                for control in &controls {
                    backend.push_shared_event(DeviceInputEvent {
                        device: DeviceId(41),
                        control: control.clone(),
                        kind,
                        timestamp: DeviceTimestamp::MonotonicNs(at as u128 * 1_000),
                        bounce_policy: bmz_gameplay::input::backend::InputBouncePolicy::Bypass,
                    });
                }
                advance(&mut live, at);
            }
            advance(&mut live, 2_500_000);
            assert_eq!(live.score.ex_score(), 2 * source.total_notes, "{mode:?} {rule:?}");
            let events = live.replay_recorder.events;
            assert_eq!(events.len(), mode.lane_count() * 2);
            assert!(events.iter().all(|event| event.device_kind == InputDeviceKind::Midi));
            let file = ReplayFile::new(
                source.identity.file_sha256,
                1,
                None,
                ArrangeOption::Normal,
                None,
                None,
                events,
            );
            let path = directory.path().join(format!("{mode:?}-{rule:?}.json"));
            save_replay(&path, &file).unwrap();
            let saved = load_replay(&path).unwrap();
            assert_eq!(file.events, saved.events);
            let mut replay = build_game_session(
                source.clone(),
                &profile,
                PlaySessionOptions { replay_player: Some(saved.player()), ..Default::default() },
            );
            advance(&mut replay, 2_500_000);
            assert_eq!(replay.score.ghost, live.score.ghost);
            assert_eq!(replay.gauge.result_gauge().value, live.gauge.result_gauge().value);
        }
    }
}

#[test]
fn keyboard_arrangements_keep_each_side_and_retry_static_and_per_note_lanes() {
    use ArrangeOption::*;
    for mode in [KeyMode::K24, KeyMode::K48] {
        for arrange in [
            Mirror, Random, RRandom, RandomEx, SRandom, SRandomEx, HRandom, AllScratch, Spiral,
            FRandom, MFRandom,
        ] {
            let second = if arrange.is_per_note() { RandomEx } else { SRandom };
            let run = |pattern: Option<&[u8]>| {
                let mut source = all_lanes(mode, false);
                let applied = apply_arrange_pair(
                    &mut source,
                    arrange,
                    second,
                    Some(12345),
                    Some(67890),
                    false,
                    SRandomScheme::default(),
                    None,
                    None,
                    pattern,
                );
                (source, applied)
            };
            let (arranged, applied) = run(None);
            let (retried, _) = run(applied.pattern.as_deref());
            let lanes = lanes_for_notes(&arranged);
            assert_eq!(lanes, lanes_for_notes(&retried), "{mode:?} {arrange:?}");
            assert_eq!(lanes.len(), mode.lane_count());
            for (id, lane) in lanes {
                let original = mode.active_lanes()[id.0 as usize - 1];
                let p2 = mode.is_second_player(lane);
                assert_eq!(p2, mode.is_second_player(original));
                if !matches!(if p2 { second } else { arrange }, RandomEx | SRandomEx | AllScratch) {
                    assert_eq!(lane.is_wheel(), original.is_wheel());
                    if lane.is_wheel() {
                        assert_eq!(lane, original);
                    }
                }
            }
            if mode == KeyMode::K48 {
                assert!(applied.pattern_is_partial);
                assert!(
                    applied.packed_beatoraja_seed(PlayKeyModes::from_import(mode).rule()).is_some()
                );
            }
        }
    }
}

#[test]
fn keyboard_mirror_keeps_the_exact_permutation_without_inverting_a_seed() {
    let mode = KeyMode::K48;
    let mut pattern: Vec<_> = (0..mode.pattern_len() as u8).collect();
    pattern.swap(Lane::Key1.index(), Lane::WheelUp.index());
    pattern.swap(Lane::Key48.index(), Lane::Key25.index());
    let mirrored = mirror_copied_arrangement(
        mode,
        &CopiedArrangement {
            arrange: ArrangeOption::RandomEx,
            arrange_2p: ArrangeOption::Random,
            double_option: DoubleOption::Off,
            seed: None,
            seed_2p: None,
            legacy_seed: false,
            pattern: Some(&pattern),
        },
    )
    .unwrap();
    let mut source = all_lanes(mode, false);
    let applied = apply_arrange_pair(
        &mut source,
        mirrored.arrange,
        mirrored.arrange_2p,
        mirrored.seed,
        mirrored.seed_2p,
        false,
        SRandomScheme::default(),
        None,
        None,
        mirrored.pattern.as_deref(),
    );
    assert_eq!(applied.pattern, mirrored.pattern);
    assert_eq!(applied.packed_beatoraja_seed(PlayKeyModes::from_import(mode).rule()), None);
    assert_eq!(source.notes_for_lane(Lane::Key24)[0].id, NoteId(25));
    assert_eq!(source.notes_for_lane(Lane::WheelUp)[0].id, NoteId(1));
    assert_eq!(source.notes_for_lane(Lane::Key25)[0].id, NoteId(27));
    assert_eq!(source.notes_for_lane(Lane::Key26)[0].id, NoteId(49));
    pattern[1] = 255;
    assert!(checked_lane_pattern(mode, &pattern).is_none());
    pattern[1] = 2;
    assert!(checked_lane_pattern(mode, &pattern).is_none());
    pattern[1] = Lane::WheelUp as u8;
    pattern.swap(Lane::Key2.index(), Lane::Key26.index());
    assert!(checked_lane_pattern(mode, &pattern).is_none());
}

#[test]
fn replay_uses_the_complete_legacy_layout_and_does_not_pack_a_partial_dp_seed() {
    let mode = KeyMode::K14;
    let mut source = all_lanes(mode, false);
    let mut legacy: Vec<u8> = (0..16).collect();
    legacy.swap(Lane::Key2.index(), Lane::Key10.index());
    legacy.swap(Lane::Scratch.index(), Lane::Scratch2.index());
    let mut applied = apply_arrange_pair(
        &mut source,
        ArrangeOption::RandomEx,
        ArrangeOption::RandomEx,
        Some(1),
        Some(2),
        false,
        SRandomScheme::default(),
        None,
        None,
        Some(&legacy),
    );
    assert_eq!(applied.pattern.as_deref(), Some(legacy.as_slice()));
    assert_eq!(scored_note_count(&source), 16);
    for &lane in mode.active_lanes() {
        assert_eq!(source.notes_for_lane(lane)[0].id, NoteId(u32::from(legacy[lane.index()]) + 1));
    }
    applied.seed_2p = None;
    applied.source_key_mode = Some(SourceKeyMode::K48);
    assert!(applied.packed_beatoraja_seed_from_sides().is_none());
    applied.source_key_mode = Some(SourceKeyMode::K24);
    assert!(applied.packed_beatoraja_seed_from_sides().is_some());
    applied.double_option = DoubleOption::Battle;
    assert!(applied.packed_beatoraja_seed_from_sides().is_none());
}

#[test]
fn keyboard_battle_duplicates_wheels_and_keeps_the_opponent_out_of_primary_scoring() {
    let mut source = all_lanes(KeyMode::K24, false);
    apply_double_option(&mut source, DoubleOption::Battle);
    assert_eq!(source.layout_key_mode().raw(), KeyMode::K48);
    assert_eq!(source.total_notes, 52);
    let p2 = second_player_lane_mask(bmz_core::key_mode::LayoutKeyMode::K48);
    assert_eq!(bmz_gameplay::score::scored_note_count_excluding_lanes(&source, &p2), 26);
    for &lane in KeyMode::K24.active_lanes() {
        let other = KeyMode::K48.flipped_lane(lane);
        let first = &source.notes_for_lane(lane)[0];
        let second = &source.notes_for_lane(other)[0];
        assert_eq!(first.time, second.time);
        assert_ne!(first.id, second.id);
        assert!(!p2[lane.index()] && p2[other.index()]);
    }
    let profile = ProfileConfig::new_default("test", "Test", 1);
    let session = build_game_session(
        Arc::new(source),
        &profile,
        PlaySessionOptions { double_option: DoubleOption::BattleAutoScratch, ..Default::default() },
    );
    // An unapplied AS request cannot change the scoring of a prepared D-BATTLE.
    assert_eq!(session.scored_total_notes, 52);
    assert!(!session.auto_scratch_lanes.iter().any(|&lane| lane));

    let mut source = all_lanes(KeyMode::K24, false);
    apply_double_option(&mut source, DoubleOption::BattleAutoScratch);
    let session = build_game_session(Arc::new(source), &profile, PlaySessionOptions::default());
    assert_eq!(session.scored_total_notes, 48);
    for &lane in KeyMode::K48.active_lanes() {
        assert_eq!(session.auto_scratch_lanes[lane.index()], lane.is_wheel());
    }
}
