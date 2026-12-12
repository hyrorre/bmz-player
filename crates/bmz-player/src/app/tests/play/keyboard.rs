use super::*;

#[test]
fn keyboard_midi_routes_all_pitches_and_wheels_without_select_conflicts() {
    for mode in [KeyMode::K24, KeyMode::K48] {
        let mut input = crate::config::play_input::default_profile_input();
        let play = play_option_input_for(&input, mode);
        let scene = SceneInputResolver::from_profile(&input);
        let press = |name: &str| {
            resolved_play_press(&scene, &play, DeviceId(41), &PhysicalControl::Midi(name.into()))
        };
        assert!(press("Note44").play().unwrap().is_play_start());
        assert!(press("Note46").play().unwrap().is_e2());
        for (i, &lane) in mode.active_lanes().iter().enumerate() {
            let key = i % 26;
            let name = match i {
                24 => "PitchBend+".into(),
                25 => "PitchBend-".into(),
                50 => "Note99".into(),
                51 => "Note97".into(),
                _ => format!("Note{}", 48 + (i / 26) * 24 + key),
            };
            let event = press(&name);
            let control = event.play().unwrap();
            assert_eq!(control.lane().unwrap().lane, lane);
            assert!(!control.is_e2() && !control.is_play_start());
            let action = match key {
                1 | 13 => ResultLaneAction::RetryDifferent,
                2 | 14 => ResultLaneAction::Graph,
                3 | 15 => ResultLaneAction::RetrySame,
                24 | 25 => ResultLaneAction::Ignore,
                _ => ResultLaneAction::Confirm,
            };
            assert_eq!(ResultLaneAction::keyboard(control), Some(action), "{name}");
            let black = matches!(key % 12, 1 | 3 | 6 | 8 | 10);
            let e1 = match key {
                24 => PlayOptionControl::LaneCover(LaneCoverChange::Down),
                25 => PlayOptionControl::LaneCover(LaneCoverChange::Up),
                _ if black => PlayOptionControl::Hispeed(HispeedChange::Up),
                _ => PlayOptionControl::Hispeed(HispeedChange::Down),
            };
            assert_eq!(
                play_option_control_for_input(&event, true, false, Some(&play), &input),
                Some(e1),
                "{name}"
            );
            for invert in [false, true] {
                input.invert_e2_key_green_number = invert;
                let up = if key >= 24 { key == 25 } else { black != invert };
                let change = if up { GreenNumberChange::Up } else { GreenNumberChange::Down };
                assert_eq!(
                    play_option_control_for_input(&event, false, true, Some(&play), &input),
                    Some(PlayOptionControl::GreenNumber(change)),
                    "{name} invert={invert}"
                );
            }
        }
    }
}

#[test]
fn keyboard_practice_maps_the_first_octave_and_wheels_on_both_sides() {
    use crate::app::play_flow_practice::{PracticeGamepadAction::*, keyboard_practice_action};
    let mode = KeyMode::K48;
    for (i, &lane) in mode.active_lanes().iter().enumerate() {
        for horizontal in [false, true] {
            let expected = match i % 26 {
                0 => Start,
                5 => Adjust(false),
                6 | 10 => Move(false),
                7 | 9 => Move(true),
                11 => Adjust(true),
                24 if horizontal => Adjust(false),
                25 if horizontal => Adjust(true),
                24 => Move(true),
                25 => Move(false),
                _ => Ignore,
            };
            assert_eq!(keyboard_practice_action(mode.side_key(lane), horizontal), expected);
        }
    }
}
