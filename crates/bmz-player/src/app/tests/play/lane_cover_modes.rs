use super::*;
use crate::gameplay_runtime::PlaySessionObservation;
use crate::screens::play_session::{PlaySessionOptions, build_game_session};
use bmz_core::key_mode::{InputKeyMode, PlayKeyModes};

fn cover_profile() -> ProfileConfig {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.lane_effect = LaneEffectConfig::Sudden;
    profile.lane.sudden = 200;
    profile.input.lane_cover_step = 10;
    profile.input.lane_cover_wheel_step = 5;
    profile.input.lane_cover_hold_delay_ms = 150;
    profile.input.lane_cover_hold_step = 3;
    profile.normalize_play_mode_configs();
    profile.activate_input_mode(InputKeyMode::K14);
    profile.input.lane_cover_step = 30;
    profile.input.lane_cover_wheel_step = 20;
    profile.input.lane_cover_hold_delay_ms = 300;
    profile.input.lane_cover_hold_step = 6;
    profile
}

fn down(profile: &ProfileConfig, fine: bool) -> PlayLaneAction {
    let event = ControlInputEvent::keyboard_parts(
        PhysicalKey::Code(KeyCode::ArrowDown),
        ElementState::Pressed,
        false,
    );
    crate::app::play_control::keyboard_lane_action_for_event(&event, &profile.input, fine).unwrap()
}

#[test]
fn cover_presses_use_playing_mode_for_arrows_and_nine_key_buttons() {
    let profile = cover_profile();
    let mut chart = app_test_chart();
    chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K9);
    let mut session = build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
    let keys = SceneInputResolver::from_profile(&profile.input);
    let play_input = play_option_input_for(&profile.input, KeyMode::K9);
    let mut target = PlayLaneTarget::Lift;
    for fine in [false, true] {
        let option =
            keyboard_play_option("B", !fine, fine, &keys, &play_input, &profile.input).unwrap();
        let key = lane_action_from_option(option, false).unwrap();
        for action in [down(&profile, fine), key] {
            let observation = PlaySessionObservation::from_session(&session);
            let steps = active_play_adjustments(&profile, &observation);
            let before = session.lane_cover;
            assert!(apply_play_lane_action_to_session(
                &mut session,
                &mut target,
                action,
                false,
                steps,
            ));
            let expected = if fine { 1 } else { 10 };
            assert_eq!(((session.lane_cover - before) * 1000.0).round() as i32, expected);
        }
    }
}

#[test]
fn loading_cover_steps_are_reapplied_for_the_resolved_g_battle_input() {
    let profile = cover_profile();
    let mut chart = app_test_chart();
    chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K7);
    crate::screens::play_session::expand_opponent_for_test(&mut chart);
    let options = PlayStartOptions { session_mode: SessionMode::GBattle, ..Default::default() };
    let mut snapshot = RenderSnapshot { now_bpm: 120.0, ..Default::default() };
    let mut pending = PendingPlayStart::from_snapshot(
        1,
        options.clone(),
        &snapshot,
        &profile,
        PlayKeyModes::from_import(KeyMode::K14),
        Default::default(),
    );
    pending.lane_actions.push(down(&profile, false));
    pending.lane_actions.push(down(&profile, true));
    for fine in [false, true] {
        pending
            .lane_actions
            .push(PlayLaneAction::LaneCoverStep(LaneCoverStep::Wheel { direction: -1, fine }));
    }
    pending.resolve_key_modes(chart.metadata.key_modes, &profile, Default::default()).unwrap();
    assert_eq!(pending.key_modes.input(), InputKeyMode::K7);
    let config = AppConfig::default();
    pending.rebase_lane_to_prepared_chart(&chart, None, &mut snapshot, &profile, &config, false);
    // 7Kの初期値200 + ↓10 + 微調整1 + ホイール5 + 微調整1。
    assert!((pending.lane.lane_cover - 0.217).abs() < 0.000_01, "{}", pending.lane.lane_cover);

    let mut session = build_game_session(
        Arc::new(chart),
        &profile,
        crate::screens::play_start::play_session_options_from_start(&config, options),
    );
    let mut target = PlayLaneTarget::Lift;
    replay_pending_play_lane_actions(
        &mut session,
        &mut target,
        &pending.lane_actions,
        &profile,
        false,
    );
    assert_eq!(session.lane_cover, pending.lane.lane_cover);
}

#[test]
fn cover_hold_intervals_replay_once_across_input_mode_resolution_and_session_start() {
    let profile = cover_profile();
    for fine in [false, true] {
        let mut chart = app_test_chart();
        chart.metadata.key_modes = PlayKeyModes::from_import(KeyMode::K7);
        let mut session =
            build_game_session(Arc::new(chart), &profile, PlaySessionOptions::default());
        let start = Instant::now();
        let mut hold = LaneCoverKeyHold::new(
            (W_KEYBOARD_DEVICE_ID, PhysicalControl::KeyboardKey("ArrowDown".into())),
            -1,
            fine,
            false,
            start,
        );
        let end = start + Duration::from_millis(200);
        let samples = [hold.sample(start + Duration::from_millis(150)), hold.sample(end)];
        assert!(
            samples.iter().all(|step| step.units(profile.mode_adjustments(InputKeyMode::K14)) == 0)
        );
        let mut target = PlayLaneTarget::Lift;
        replay_pending_play_lane_actions(
            &mut session,
            &mut target,
            &samples.map(PlayLaneAction::LaneCoverStep),
            &profile,
            false,
        );
        let step = if fine { 0.001 } else { 0.003 };
        // 7Kでは150msの初回と、その後の3回が有効。
        assert!((session.lane_cover - (0.200 + 4.0 * step)).abs() < 0.000_01);
        let settings =
            active_play_adjustments(&profile, &PlaySessionObservation::from_session(&session));
        assert_eq!(hold.sample(end).units(settings), 0);
        let next = hold.sample(end + Duration::from_micros(LANE_COVER_HOLD_TICK_US));
        assert!(apply_play_lane_action_to_session(
            &mut session,
            &mut target,
            PlayLaneAction::LaneCoverStep(next),
            false,
            settings,
        ));
        assert!((session.lane_cover - (0.200 + 5.0 * step)).abs() < 0.000_01);
    }
}

#[test]
fn waiting_cover_hold_does_not_step_hispeed_when_covers_are_disabled() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.play.lane_effect = LaneEffectConfig::Off;
    profile.lane.lift_enabled = false;
    profile.lane.hispeed_auto_adjust = false;
    profile.input.lane_cover_hold_delay_ms = 300;
    let mut session =
        build_game_session(Arc::new(app_test_chart()), &profile, PlaySessionOptions::default());
    let action = PlayLaneAction::LaneCoverStep(LaneCoverStep::Hold {
        direction: -1,
        fine: false,
        previous: None,
        elapsed: Duration::from_millis(100),
    });
    let before = session.hispeed;
    let mut target = PlayLaneTarget::Lift;
    replay_pending_play_lane_actions(&mut session, &mut target, &[action], &profile, false);
    assert_eq!(session.hispeed, before);
}
