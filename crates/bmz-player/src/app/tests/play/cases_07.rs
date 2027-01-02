use super::*;
use crate::gameplay_runtime::PlaySessionObservation;
use bmz_core::key_mode::InputKeyMode;

// HS変更方式 Ratio: プレイ開始時のHS × 比率でE1+鍵盤の変更量を決める。

fn ratio_profile(base: BaseHispeedConfig, hispeed: f32, ratio: f32) -> ProfileConfig {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.lane.base_hispeed = base;
    profile.lane.floating_policy = FloatingPolicyConfig::Disabled;
    profile.lane.hispeed = hispeed;
    profile.lane.hispeed_change_type = HispeedChangeTypeConfig::Ratio;
    profile.lane.hispeed_change_ratio = ratio;
    profile
}

fn ratio_session(
    profile: &ProfileConfig,
    initial_bpm: f64,
    hs_fix: HsFixOption,
) -> bmz_gameplay::session::GameSession {
    let mut chart = app_test_chart();
    chart.metadata.initial_bpm = initial_bpm;
    crate::screens::play_session::build_game_session(
        std::sync::Arc::new(chart),
        profile,
        crate::screens::play_session::PlaySessionOptions {
            hs_fix,
            ..crate::screens::play_session::PlaySessionOptions::default()
        },
    )
}

fn press_hispeed(
    session: &mut bmz_gameplay::session::GameSession,
    profile: &ProfileConfig,
    change: HispeedChange,
) {
    let observation = PlaySessionObservation::from_session(session);
    let steps = active_play_adjustments(profile, &observation);
    let mut lane_target = PlayLaneTarget::Lift;
    assert!(apply_play_lane_action_to_session(
        session,
        &mut lane_target,
        PlayLaneAction::Hispeed(change),
        false,
        steps,
    ));
}

#[test]
fn fixed_change_type_keeps_mode_steps_for_keys_and_covers() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.lane.classic_hispeed_step = 0.3;
    profile.lane.floating_hispeed_step = 0.7;

    assert_eq!(profile.lane.hispeed_change_type, HispeedChangeTypeConfig::Fixed);
    let adjustments = profile.editable_mode_adjustments();
    assert_eq!(
        PlayHispeedSteps::from_adjustments(adjustments, HispeedMode::Classic, 3.0),
        PlayHispeedSteps { key: 0.3, cover: 0.3 }
    );
    assert_eq!(
        PlayHispeedSteps::from_adjustments(adjustments, HispeedMode::Floating, 3.0),
        PlayHispeedSteps { key: 0.7, cover: 0.7 }
    );
}

#[test]
fn ratio_change_type_scales_only_key_step_by_base_hispeed() {
    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 0.5);
    profile.lane.floating_hispeed_step = 0.25;
    let adjustments = profile.editable_mode_adjustments();

    assert_eq!(
        PlayHispeedSteps::from_adjustments(adjustments, HispeedMode::Classic, 3.0),
        PlayHispeedSteps { key: 1.5, cover: 0.25 }
    );
    assert_eq!(
        PlayHispeedSteps::from_adjustments(adjustments, HispeedMode::Floating, 3.0),
        PlayHispeedSteps { key: 1.5, cover: 0.25 }
    );
}

#[test]
fn ratio_step_is_quantized_and_clamped() {
    assert_eq!(ratio_hispeed_step(2.33, 0.25), 0.58);
    assert_eq!(ratio_hispeed_step(0.5, 0.01), 0.01);
    assert_eq!(ratio_hispeed_step(10.0, 10.0), 20.0);
    // 範囲外・非有限の比率は保存値の正規化と同じ規則で扱う。
    assert_eq!(ratio_hispeed_step(3.0, 0.0), 0.03);
    assert_eq!(ratio_hispeed_step(3.0, f32::NAN), 0.75);
}

#[test]
fn ratio_one_doubles_triples_base_hispeed() {
    let profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 1.0);
    let mut session = ratio_session(&profile, 150.0, HsFixOption::Off);
    assert_eq!(session.hispeed, 3.0);
    assert_eq!(session.hispeed_change_base, 3.0);

    press_hispeed(&mut session, &profile, HispeedChange::Up);
    assert_eq!(session.hispeed, 6.0);
    press_hispeed(&mut session, &profile, HispeedChange::Up);
    assert_eq!(session.hispeed, 9.0);
    // 基準はプレイ中に変わらない。
    assert_eq!(session.hispeed_change_base, 3.0);
    press_hispeed(&mut session, &profile, HispeedChange::Down);
    assert_eq!(session.hispeed, 6.0);
}

#[test]
fn ratio_change_stops_at_hispeed_limits() {
    let profile = ratio_profile(BaseHispeedConfig::Classic, 8.0, 1.0);
    let mut session = ratio_session(&profile, 150.0, HsFixOption::Off);

    press_hispeed(&mut session, &profile, HispeedChange::Up);
    press_hispeed(&mut session, &profile, HispeedChange::Up);
    assert_eq!(session.hispeed, crate::config::play::HISPEED_MAX);

    let profile = ratio_profile(BaseHispeedConfig::Classic, 1.0, 2.0);
    let mut session = ratio_session(&profile, 150.0, HsFixOption::Off);
    press_hispeed(&mut session, &profile, HispeedChange::Down);
    assert_eq!(session.hispeed, crate::config::play::HISPEED_MIN);
}

#[test]
fn ratio_change_ignores_hsfix_for_classic() {
    let profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 1.0);
    let mut session = ratio_session(&profile, 300.0, HsFixOption::StartBpm);
    assert_eq!(session.hispeed_change_base, 3.0);

    press_hispeed(&mut session, &profile, HispeedChange::Up);
    assert_eq!(session.hispeed, 6.0);
}

#[test]
fn ratio_change_uses_lr2_hsfix_display_hispeed() {
    let profile = ratio_profile(BaseHispeedConfig::Lr2, 3.0, 1.0);
    let mut session = ratio_session(&profile, 300.0, HsFixOption::StartBpm);
    // BPM300の譜面でLR2 HS 3.00は実効倍率1.50。基準は表示上の3.00にする。
    assert!((session.hispeed - 1.5).abs() < 0.000_01, "hispeed={}", session.hispeed);
    assert_eq!(session.hispeed_change_base, 3.0);

    press_hispeed(&mut session, &profile, HispeedChange::Up);
    assert!((session.hispeed - 3.0).abs() < 0.000_01, "hispeed={}", session.hispeed);
    assert_eq!(crate::screens::play_snapshot::display_hispeed_for_session(&session), 6.0);
}

#[test]
fn ratio_change_applies_to_floating_hispeed() {
    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 0.5);
    profile.lane.floating_policy = FloatingPolicyConfig::Locked;
    let mut session = ratio_session(&profile, 150.0, HsFixOption::Off);
    assert_eq!(session.hispeed_mode, HispeedMode::Floating);
    let base = session.hispeed_change_base;
    assert_eq!(base, session.hispeed);

    press_hispeed(&mut session, &profile, HispeedChange::Up);
    let expected = crate::config::play::quantize_hispeed(base + ratio_hispeed_step(base, 0.5));
    assert_eq!(session.hispeed, expected);
}

#[test]
fn active_hispeed_uses_the_fixed_step_for_the_playing_input_mode() {
    let mut profile = ProfileConfig::new_default("default", "Default", 1);
    profile.lane.base_hispeed = BaseHispeedConfig::Classic;
    profile.lane.floating_policy = FloatingPolicyConfig::Disabled;
    profile.lane.hispeed = 2.0;
    profile.lane.classic_hispeed_step = 0.25;
    profile.normalize_play_mode_configs();
    profile.activate_input_mode(InputKeyMode::K14);
    profile.lane.classic_hispeed_step = 0.75;
    let mut session = crate::screens::play_session::build_game_session(
        std::sync::Arc::new(bpm_change_chart(KeyMode::K14)),
        &profile,
        crate::screens::play_session::PlaySessionOptions::default(),
    );
    profile.activate_input_mode(InputKeyMode::K7);

    assert_eq!(session.key_modes().input(), InputKeyMode::K14);
    assert_eq!(session.hispeed, 2.0);
    press_hispeed(&mut session, &profile, HispeedChange::Down);
    assert_eq!(session.hispeed, 1.25);
}

#[test]
fn ratio_change_keeps_fixed_step_for_cover_fallback() {
    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 1.0);
    profile.lane.classic_hispeed_step = 0.25;
    profile.play.lane_effect = LaneEffectConfig::Off;
    profile.lane.lift_enabled = false;
    profile.lane.hispeed_auto_adjust = false;
    let mut session = ratio_session(&profile, 150.0, HsFixOption::Off);
    let observation = PlaySessionObservation::from_session(&session);
    let steps = active_play_adjustments(&profile, &observation);
    let mut lane_target = PlayLaneTarget::Lift;

    assert!(apply_play_lane_action_to_session(
        &mut session,
        &mut lane_target,
        PlayLaneAction::LaneCoverDelta(-0.01),
        false,
        steps,
    ));
    assert_eq!(session.hispeed, 2.75);
}

#[test]
fn pending_ratio_change_uses_pending_base_and_replays_on_session() {
    let profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 1.0);
    let mut lane = PendingPlayLaneState {
        hispeed_change_base: 3.0,
        hispeed: 3.0,
        hispeed_mode: HispeedMode::Classic,
        base_hispeed_mode: HispeedMode::Classic,
        floating_policy: FloatingPolicy::Disabled,
        normal_hispeed_level: 18,
        target_green_number: 300,
        lane_cover: 0.0,
        lift: 0.0,
        hidden_cover: 0.0,
        sudden_enabled: false,
        lift_enabled: false,
        hidden_enabled: false,
        lane_cover_visible: false,
        lane_target: PlayLaneTarget::Lift,
        lane_cover_changing: false,
        hsfix_base_bpm: 150.0,
        scroll_multiplier: 1.0,
        hsfix_scroll_multiplier: 1.0,
        display_scroll_multiplier: 1.0,
        lr2_hispeed: false,
        classic_hsfix_scale: 1.0,
        hispeed_auto_adjust: false,
        playback_rate_percent: 100,
    };
    let actions = [PlayLaneAction::Hispeed(HispeedChange::Up); 2];
    for action in actions {
        assert!(apply_pending_play_lane_action_to_state(
            &mut lane,
            action,
            profile.editable_mode_adjustments(),
            150.0,
            false,
        ));
    }
    assert_eq!(lane.hispeed, 9.0);
    assert_eq!(lane.hispeed_change_base, 3.0);

    let mut session = ratio_session(&profile, 150.0, HsFixOption::Off);
    let mut lane_target = PlayLaneTarget::Lift;
    replay_pending_play_lane_actions(&mut session, &mut lane_target, &actions, &profile, false);
    assert_eq!(session.hispeed, 9.0);
}

#[test]
fn ratio_changed_hispeed_survives_profile_save_and_next_session() {
    for base in [BaseHispeedConfig::Classic, BaseHispeedConfig::Lr2] {
        let mut profile = ratio_profile(base, 3.0, 0.1);
        assert_eq!(profile.lane.classic_hispeed_step, 0.25);
        let mut session = ratio_session(&profile, 150.0, HsFixOption::StartBpm);
        press_hispeed(&mut session, &profile, HispeedChange::Up);
        let display = crate::screens::play_snapshot::display_hispeed_for_session(&session);
        assert_eq!(display, 3.3, "base={base:?}");

        apply_lane_state_to_profile(
            &mut profile,
            Some(display),
            Some(active_lane_state_for_session(&session)),
        );
        assert_eq!(profile.lane.hispeed, 3.3, "base={base:?}");
        assert_eq!(profile.lane.base_hispeed, base);

        let next = ratio_session(&profile, 150.0, HsFixOption::StartBpm);
        assert_eq!(
            crate::screens::play_snapshot::display_hispeed_for_session(&next),
            3.3,
            "base={base:?}"
        );
        assert_eq!(next.hispeed_change_base, 3.3, "base={base:?}");
    }
}

#[test]
fn fixed_change_type_still_rounds_saved_classic_hispeed_to_quarter_steps() {
    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 0.1);
    profile.lane.hispeed_change_type = HispeedChangeTypeConfig::Fixed;
    let session = ratio_session(&profile, 150.0, HsFixOption::Off);

    apply_lane_state_to_profile(
        &mut profile,
        Some(3.3),
        Some(active_lane_state_for_session(&session)),
    );
    assert_eq!(profile.lane.hispeed, 3.25);
}

/// 初期BPM150、1秒後からBPM300。ノーツはBPM300の区間に置くので、MAIN BPMも300になる。
fn bpm_change_chart(key_mode: KeyMode) -> bmz_chart::model::PlayableChart {
    use bmz_chart::model::{NoteEvent, NoteKind};
    let mut chart = app_test_chart();
    chart.metadata.key_modes = bmz_core::key_mode::PlayKeyModes::from_import(key_mode);
    chart.metadata.initial_bpm = 150.0;
    chart.timing_events.push(bmz_chart::model::TimingEvent {
        tick: bmz_core::time::ChartTick(48),
        sub_tick: 0,
        time: TimeUs(1_000_000),
        kind: bmz_chart::model::TimingEventKind::BpmChange { bpm: 300.0 },
    });
    for (index, time) in [2_000_000, 2_500_000, 3_000_000].into_iter().enumerate() {
        chart.lane_notes[Lane::Key1.index()].push(NoteEvent {
            id: bmz_core::ids::NoteId(index as u32 + 1),
            lane: Lane::Key1,
            kind: NoteKind::Tap,
            tick: bmz_core::time::ChartTick(96 + index as u64 * 24),
            sub_tick: 0,
            time: TimeUs(time),
            sound: None,
            layered_sounds: Vec::new(),
            damage: None,
        });
    }
    chart.total_notes = 3;
    chart
}

/// 譜面の準備がPlay画面に入る前に済んだか、入った後に済んだか。
#[derive(Debug, Clone, Copy)]
enum PreparedTiming {
    BeforeEntry,
    AfterEntry,
}

struct PendingComparison {
    /// 補正前にplaceholderで使っていた比率の基準。
    placeholder_base: f32,
    pending_before_actions: f32,
    session_before_actions: f32,
    duration_ms: i32,
}

/// 本番と同じ `PendingPlayStart::rebase_lane_to_prepared_chart` を通したロード中の状態が、
/// 実sessionへ同じ操作を再適用した結果と一致することを確かめる。
fn assert_pending_matches_session(
    profile: &ProfileConfig,
    chart_key_mode: KeyMode,
    play_config_key_mode: KeyMode,
    hs_fix: HsFixOption,
    timing: PreparedTiming,
) -> PendingComparison {
    let mut chart = bpm_change_chart(play_config_key_mode);
    if chart_key_mode != play_config_key_mode {
        crate::screens::play_session::expand_opponent_for_test(&mut chart);
    }
    assert_eq!(chart.layout_key_mode().raw(), chart_key_mode);
    assert_pending_chart_matches_session(
        profile,
        chart,
        play_config_key_mode,
        hs_fix,
        timing,
        &[PlayLaneAction::Hispeed(HispeedChange::Up)],
        TimeUs(0),
    )
}

fn assert_pending_chart_matches_session(
    profile: &ProfileConfig,
    chart: bmz_chart::model::PlayableChart,
    play_config_key_mode: KeyMode,
    hs_fix: HsFixOption,
    timing: PreparedTiming,
    actions: &[PlayLaneAction],
    playstart: TimeUs,
) -> PendingComparison {
    let chart_key_mode = chart.layout_key_mode().raw();
    let label = format!("{hs_fix:?} {timing:?} {chart_key_mode:?}/{play_config_key_mode:?}");
    let modes = chart.metadata.key_modes;
    assert_eq!(modes.input().raw(), play_config_key_mode);
    let mut start_options = PlayStartOptions { hs_fix, ..Default::default() };
    if modes.has_display_only_opponent() {
        start_options.session_mode = SessionMode::GBattle;
    }
    crate::screens::play_start::apply_freq_option(&mut start_options, profile.play.freq_semitones);
    let app_config = AppConfig::default();
    let session_options = crate::screens::play_start::play_session_options_from_start(
        &app_config,
        start_options.clone(),
    );

    let mut snapshot = bmz_render::snapshot::RenderSnapshot {
        time: playstart,
        now_bpm: chart.metadata.initial_bpm,
        main_bpm: chart.metadata.initial_bpm,
        min_bpm: chart.metadata.initial_bpm,
        max_bpm: chart.metadata.initial_bpm,
        ..Default::default()
    };
    crate::screens::play_session::apply_placeholder_session_visuals(
        &mut snapshot,
        profile,
        modes,
        &session_options,
    );
    let cache = crate::screens::play_snapshot::PlayRenderSnapshotCache::from_chart(&chart);
    if matches!(timing, PreparedTiming::BeforeEntry) {
        crate::screens::play_snapshot::apply_prepared_chart_to_render_snapshot(
            &mut snapshot,
            &chart,
            &cache,
            profile.play.rule_mode,
        );
    }
    let mut pending = PendingPlayStart::from_snapshot(
        1,
        start_options,
        &snapshot,
        profile,
        modes,
        Default::default(),
    );
    let placeholder_base = pending.lane.hispeed_change_base;
    let push_actions =
        |pending: &mut PendingPlayStart, snapshot: &mut bmz_render::snapshot::RenderSnapshot| {
            for &action in actions {
                assert!(apply_pending_play_lane_action_to_state(
                    &mut pending.lane,
                    action,
                    profile.mode_adjustments(pending.key_modes.input()),
                    pending.start_bpm,
                    false,
                ));
                pending.lane_actions.push(action);
                pending.lane.apply_to_snapshot(snapshot);
            }
        };
    let pending_before_actions;
    match timing {
        PreparedTiming::BeforeEntry => {
            pending.rebase_lane_to_prepared_chart(
                &chart,
                None,
                &mut snapshot,
                profile,
                &app_config,
                false,
            );
            pending_before_actions = pending.lane.display_hispeed();
            push_actions(&mut pending, &mut snapshot);
        }
        PreparedTiming::AfterEntry => {
            push_actions(&mut pending, &mut snapshot);
            crate::screens::play_snapshot::apply_prepared_chart_to_render_snapshot(
                &mut snapshot,
                &chart,
                &cache,
                profile.play.rule_mode,
            );
            pending.rebase_lane_to_prepared_chart(
                &chart,
                None,
                &mut snapshot,
                profile,
                &app_config,
                false,
            );
            let mut without_actions = PendingPlayStart::from_snapshot(
                1,
                pending.options.clone(),
                &snapshot,
                profile,
                modes,
                Default::default(),
            );
            without_actions.rebase_lane_to_prepared_chart(
                &chart,
                None,
                &mut snapshot.clone(),
                profile,
                &app_config,
                false,
            );
            pending_before_actions = without_actions.lane.display_hispeed();
        }
    }
    assert!(pending.prepared_lane_time.is_some(), "{label}");

    let mut session = crate::screens::play_session::build_game_session(
        std::sync::Arc::new(chart),
        profile,
        session_options,
    );
    let session_before_actions =
        crate::screens::play_snapshot::display_hispeed_for_session(&session);
    assert_eq!(pending_before_actions, session_before_actions, "{label}");
    let mut lane_target = PlayLaneTarget::Lift;
    replay_pending_play_lane_actions(&mut session, &mut lane_target, actions, profile, false);

    assert_eq!(pending.lane.hispeed_change_base, session.hispeed_change_base, "{label}");
    assert!(
        (pending.lane.hispeed - session.hispeed).abs() < 0.000_01,
        "{label} pending={} session={}",
        pending.lane.hispeed,
        session.hispeed
    );
    assert_eq!(
        pending.lane.display_hispeed(),
        crate::screens::play_snapshot::display_hispeed_for_session(&session),
        "{label}"
    );
    assert_eq!(snapshot.hispeed_display, Some(pending.lane.display_hispeed()), "{label}");
    let ready =
        crate::screens::play_snapshot::build_render_snapshot(&session, playstart, &[], None);
    assert_eq!(snapshot.now_bpm, ready.now_bpm, "{label}");
    assert_eq!(snapshot.note_display_duration_ms, ready.note_display_duration_ms, "{label}");
    assert_eq!(snapshot.target_green_number, ready.target_green_number, "{label}");
    assert_eq!(snapshot.adjusted_rate, ready.adjusted_rate, "{label}");
    assert_eq!(snapshot.adjusted_rate_adot, ready.adjusted_rate_adot, "{label}");
    assert_eq!(snapshot.adjusted_cover_progress, ready.adjusted_cover_progress, "{label}");
    let mut refreshed = crate::screens::play_snapshot::build_render_snapshot(
        &session,
        TimeUs(-1_000_000),
        &[],
        None,
    );
    crate::screens::play_snapshot::update_render_snapshot_play_options(
        &mut refreshed,
        &session,
        playstart,
    );
    assert_eq!(refreshed.now_bpm, ready.now_bpm, "{label}");
    assert_eq!(refreshed.note_display_duration_ms, ready.note_display_duration_ms, "{label}");
    assert_eq!(refreshed.adjusted_rate, ready.adjusted_rate, "{label}");
    assert_eq!(refreshed.adjusted_rate_adot, ready.adjusted_rate_adot, "{label}");
    assert_eq!(refreshed.adjusted_cover_progress, ready.adjusted_cover_progress, "{label}");
    PendingComparison {
        placeholder_base,
        pending_before_actions,
        session_before_actions,
        duration_ms: snapshot.note_display_duration_ms,
    }
}

const TIMINGS: [PreparedTiming; 2] = [PreparedTiming::BeforeEntry, PreparedTiming::AfterEntry];

#[test]
fn pending_speed_matches_session() {
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};

    let chart = import_chart_bytes_with_assets(
        std::path::Path::new("pending-speed.bms"),
        b"#TITLE SPEED\n#BPM 120\n#WAV01 a.wav\n#SPEED01 2\n#001SP:01\n#00119:01\n",
        BmsRandomSource::Seed(Some(1)),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 1.0);
    profile.lane.floating_policy = FloatingPolicyConfig::Locked;
    profile.lane.target_green_number = 300;
    profile.play.lane_effect = LaneEffectConfig::Sudden;
    profile.lane.sudden = 0;
    for timing in TIMINGS {
        for hs_fix in [HsFixOption::Off, HsFixOption::MainBpm] {
            for constant in [false, true] {
                profile.lane.constant_enabled = constant;
                for actions in [
                    &[][..],
                    &[PlayLaneAction::GreenNumberDelta(1)],
                    &[PlayLaneAction::LaneCoverDelta(-0.15)],
                ] {
                    let result = assert_pending_chart_matches_session(
                        &profile,
                        chart.clone(),
                        KeyMode::K7,
                        hs_fix,
                        timing,
                        actions,
                        TimeUs(0),
                    );
                    assert_eq!(result.pending_before_actions, if constant { 4.0 } else { 2.0 });
                }
            }
            let normal = ratio_profile(BaseHispeedConfig::Normal, 3.0, 1.0);
            assert_pending_chart_matches_session(
                &normal,
                chart.clone(),
                KeyMode::K7,
                hs_fix,
                timing,
                &[PlayLaneAction::Hispeed(HispeedChange::Up)],
                TimeUs(0),
            );
        }
    }
}

#[test]
fn pending_speed_uses_the_active_bpm_at_zero_without_changing_start_hsfix() {
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};

    // No leading margin. The header says 120 but the first timeline changes it to 60.
    let chart = import_chart_bytes_with_assets(
        std::path::Path::new("pending-bpm-at-zero.bms"),
        b"#TITLE SPEED\n#BPM 120\n#00003:3C\n#WAV01 a.wav\n#SPEED01 2\n#001SP:01\n#00119:01\n",
        BmsRandomSource::Seed(Some(1)),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 1.0);
    profile.lane.floating_policy = FloatingPolicyConfig::Locked;
    profile.lane.target_green_number = 300;
    profile.lane.hispeed_auto_adjust = true;
    profile.play.lane_effect = LaneEffectConfig::Off;
    profile.lane.lift_enabled = false;
    for timing in TIMINGS {
        for hs_fix in [HsFixOption::Off, HsFixOption::StartBpm, HsFixOption::MainBpm] {
            for actions in [&[][..], &[PlayLaneAction::LaneCoverDelta(0.01)]] {
                let result = assert_pending_chart_matches_session(
                    &profile,
                    chart.clone(),
                    KeyMode::K7,
                    hs_fix,
                    timing,
                    actions,
                    TimeUs(0),
                );
                assert_eq!(
                    result.pending_before_actions,
                    if hs_fix == HsFixOption::MainBpm { 4.0 } else { 2.0 }
                );
            }
        }
    }
}

#[test]
fn pending_speed_applies_freq_before_rounding_a_fractional_bpm() {
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};

    let chart = import_chart_bytes_with_assets(
        std::path::Path::new("pending-speed-freq.bms"),
        b"#BPM 67.66\n#WAV01 a.wav\n#SPEED01 2\n#001SP:01\n#00119:01\n",
        BmsRandomSource::Seed(Some(1)),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 3.25, 1.0);
    profile.play.freq_semitones = -7;
    profile.play.lane_effect = LaneEffectConfig::Off;
    profile.lane.lift_enabled = false;
    profile.lane.floating_policy = FloatingPolicyConfig::Toggle;
    for timing in TIMINGS {
        for actions in [&[][..], &[PlayLaneAction::GreenNumberDelta(1)]] {
            let result = assert_pending_chart_matches_session(
                &profile,
                chart.clone(),
                KeyMode::K7,
                HsFixOption::Off,
                timing,
                actions,
                TimeUs(0),
            );
            if actions.is_empty() {
                // 240000 / (67.66 * 0.67 * 3.25 * 2) is just over 814.5 ms.
                assert_eq!(result.duration_ms, 815);
            }
        }
    }
}

#[test]
fn pending_speed_uses_playstart_and_visual_offset_only_for_display() {
    use bmz_chart::import::{AssetLookup, BmsRandomSource, import_chart_bytes_with_assets};

    // At 120 BPM the first second ramps from 1x to 3x. There is no leading margin.
    let chart = import_chart_bytes_with_assets(
        std::path::Path::new("pending-speed-offset.bms"),
        b"#TITLE SPEED\n#BPM 120\n#WAV01 a.wav\n#SPEED01 1\n#SPEED02 3\n#000SP:0102\n#00119:01\n",
        BmsRandomSource::Seed(Some(1)),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 1.0, 1.0);
    profile.play.lane_effect = LaneEffectConfig::Off;
    profile.lane.lift_enabled = false;
    profile.lane.hispeed_auto_adjust = true;
    profile.lane.target_green_number = 300;
    // 50msでBPM120→60、SPEED 1→3。全カバー無効時の自動調整は曲頭の120 × 1を使う。
    let change = import_chart_bytes_with_assets(
        std::path::Path::new("pending-bpm-offset.bms"),
        b"#BPM 120\n#WAV01 a.wav\n#SPEED01 1\n#SPEED02 3\n#00002:0.05\n#00003:003C\n#000SP:0102\n#00219:01\n",
        BmsRandomSource::Seed(Some(1)),
        AssetLookup::Declared,
    )
    .unwrap()
    .chart;
    for timing in TIMINGS {
        for (offset, playstart, expected) in [
            (100_000, 0, 1667),
            (100_000, -50_000, 1818),
            (100_000, -200_000, 2000),
            (-100_000, 0, 2000),
        ] {
            profile.judge.visual_offset_us = offset;
            profile.lane.floating_policy = FloatingPolicyConfig::Disabled;
            let result = assert_pending_chart_matches_session(
                &profile,
                chart.clone(),
                KeyMode::K7,
                HsFixOption::Off,
                timing,
                &[],
                TimeUs(playstart),
            );
            assert_eq!(result.duration_ms, expected);
            profile.lane.floating_policy = FloatingPolicyConfig::Locked;
            for action in
                [PlayLaneAction::GreenNumberDelta(1), PlayLaneAction::LaneCoverDelta(0.01)]
            {
                let result = assert_pending_chart_matches_session(
                    &profile,
                    chart.clone(),
                    KeyMode::K7,
                    HsFixOption::MainBpm,
                    timing,
                    &[action],
                    TimeUs(playstart),
                );
                assert!((result.pending_before_actions - 4.0 / 3.0).abs() < 0.000_01);
            }
        }
        profile.judge.visual_offset_us = 100_000;
        profile.lane.floating_policy = FloatingPolicyConfig::Locked;
        let result = assert_pending_chart_matches_session(
            &profile,
            change.clone(),
            KeyMode::K7,
            HsFixOption::MainBpm,
            timing,
            &[PlayLaneAction::LaneCoverDelta(0.01)],
            TimeUs(-20_000),
        );
        assert_eq!(result.duration_ms, 333);
        let mut hidden = profile.clone();
        hidden.play.lane_effect = LaneEffectConfig::Hidden;
        assert_pending_chart_matches_session(
            &hidden,
            change.clone(),
            KeyMode::K7,
            HsFixOption::MainBpm,
            timing,
            &[],
            TimeUs(-20_000),
        );
    }
}

#[test]
fn local_battle_late_pad_resolution_keeps_both_sides_on_the_dp_bindings() {
    use crate::config::play_input::gamepad_play_binding_for_device;
    use crate::config::profile_config::{LaneConfig, PlayModeInputConfig};
    use crate::input::gamepad::GamepadSlotMap;
    use bmz_core::key_mode::{KeyTransformation, PlayKeyModes, SourceKeyMode};
    use bmz_gameplay::input::backend::{DeviceId, PhysicalControl};
    for source in [SourceKeyMode::K5, SourceKeyMode::K7] {
        let modes =
            PlayKeyModes::try_new(source, KeyTransformation::LocalBattle { auto_scratch: false })
                .unwrap();
        let mut host = ProfileConfig::new_default("host", "Host", 1);
        host.input.play.insert(
            modes.bindings().play_map_key().to_owned(),
            PlayModeInputConfig {
                inherit: None,
                bindings: vec![
                    gamepad_play_binding_for_device("gamepad1", "Button1", LaneConfig::Key1),
                    gamepad_play_binding_for_device("gamepad2", "Button1", LaneConfig::Key8),
                ],
                ..Default::default()
            },
        );
        let options = PlayStartOptions {
            session_mode: SessionMode::LocalBattle,
            local_battle: Some(Box::new(crate::local_battle::Player2Options::from_profile(
                &host, true,
            ))),
            ..Default::default()
        };
        let mut pending = PendingPlayStart::from_snapshot(
            1,
            options,
            &Default::default(),
            &host,
            modes,
            Default::default(),
        );
        let slots = GamepadSlotMap::from_device_ids([Some(DeviceId(11)), Some(DeviceId(22))]);
        pending.options.local_battle.as_mut().unwrap().invert_e2_key_green_number = true;
        let input = pending.refresh_input_bindings(&host.input, slots);
        assert_eq!(input.key_mode, modes.bindings());
        let button = PhysicalControl::GamepadButton("Button1".into());
        assert!(!input.player2(DeviceId(11), &button));
        assert!(input.player2(DeviceId(22), &button));
        for (device, direction) in [(11, GreenNumberChange::Down), (22, GreenNumberChange::Up)] {
            assert_eq!(
                play_option_for(DeviceId(device), &button, false, true, Some(&input), &host.input),
                Some(PlayOptionControl::GreenNumber(direction))
            );
            assert_eq!(
                play_option_for(DeviceId(device), &button, true, false, Some(&input), &host.input),
                Some(PlayOptionControl::Hispeed(HispeedChange::Down))
            );
        }
        assert_eq!(
            pending.visual_input.binding.resolve_entry(DeviceId(22), &button).unwrap().lane,
            Lane::Key8
        );
        assert!(pending.resolve_key_modes(modes, &host, slots).is_none());
    }
}

#[test]
fn local_battle_only_commits_cover_defaults_for_the_installed_mode() {
    use crate::config::profile_config::{DEFAULT_LANE_COVER_AMOUNT, LaneEffectConfig};
    use bmz_core::key_mode::{KeyTransformation, PlayKeyModes, SourceKeyMode};
    let modes = |source| {
        PlayKeyModes::try_new(source, KeyTransformation::LocalBattle { auto_scratch: false })
            .unwrap()
    };
    for prepared in [true, false] {
        let mut host = ProfileConfig::new_default("host", "Host", 1);
        host.activate_play_mode(InputKeyMode::K7);
        let mut player = crate::local_battle::Player2Options::from_profile(&host, false);
        for lane in [&mut player.mode5, &mut player.mode7] {
            lane.lane_effect = LaneEffectConfig::HiddenSudden;
            lane.lift_enabled = true;
            lane.sudden = 0;
            lane.hidden = 0;
            lane.lift = 0;
        }
        let original = player.mode7.clone();
        let options = PlayStartOptions {
            session_mode: SessionMode::LocalBattle,
            local_battle: Some(Box::new(player.clone())),
            ..Default::default()
        };
        let session = crate::screens::play_start::play_session_options_from_start(
            &AppConfig::default(),
            options.clone(),
        );
        let mut snapshot =
            bmz_render::snapshot::RenderSnapshot { now_bpm: 150.0, ..Default::default() };
        let final_modes = modes(SourceKeyMode::K5);
        let initial = if prepared { final_modes } else { modes(SourceKeyMode::K7) };
        let mut pending = PendingPlayStart::from_snapshot(
            1,
            options,
            &snapshot,
            &host,
            initial,
            Default::default(),
        );
        pending.initialize_player2(&mut snapshot, &host, &session);
        if pending.resolve_key_modes(final_modes, &host, Default::default()).is_some() {
            pending.initialize_player2(&mut snapshot, &host, &session);
        }
        pending.local_lane.unwrap().commit_cover_defaults(&mut player, final_modes.input());
        assert_eq!(player.mode7, original);
        assert_eq!(
            [player.mode5.sudden, player.mode5.hidden, player.mode5.lift],
            [DEFAULT_LANE_COVER_AMOUNT; 3]
        );
    }
}

#[test]
fn local_battle_pending_player2_uses_own_main_bpm_and_note_count_after_auto_scratch() {
    use crate::config::profile_config::{HsFixConfig, LaneEffectConfig};
    let mode = KeyMode::K7;
    let host = ratio_profile(BaseHispeedConfig::Classic, 3.0, 1.0);
    let mut second = crate::local_battle::Player2Options::from_profile(&host, true);
    second.gauge = crate::config::profile_config::GaugeTypeConfig::Normal;
    second.shift_mut(bmz_core::key_mode::SourceKeyMode::K7).unwrap().gauge_auto_shift =
        crate::config::profile_config::GaugeAutoShiftConfig::BestClear;
    second.mode7.hs_fix = HsFixConfig::MainBpm;
    second.mode7.floating_policy = FloatingPolicyConfig::Locked;
    second.mode7.lift_enabled = true;
    second.mode7.lane_effect = LaneEffectConfig::HiddenSudden;
    second.auto_scratch = true;
    let mut primary = bpm_change_chart(mode);
    let mut taps = std::mem::take(&mut primary.lane_notes[Lane::Key1.index()]);
    let mut first = taps[0].clone();
    first.id = bmz_core::ids::NoteId(4);
    first.tick = bmz_core::time::ChartTick(24);
    first.time = TimeUs(500_000);
    primary.lane_notes[Lane::Key1.index()].push(first);
    for tap in &mut taps {
        tap.lane = Lane::Scratch;
    }
    primary.lane_notes[Lane::Scratch.index()] = taps;
    primary.total_notes = 4;
    let mut opponent = primary.clone();
    opponent.lane_notes[Lane::Scratch.index()].clear();
    opponent.total_notes = 1;
    let app = AppConfig::default();
    let options = PlayStartOptions {
        hs_fix: HsFixOption::MainBpm,
        session_mode: SessionMode::LocalBattle,
        local_battle: Some(Box::new(second)),
        ..Default::default()
    };
    let session =
        crate::screens::play_start::play_session_options_from_start(&app, options.clone());
    let mut snapshot = bmz_render::snapshot::RenderSnapshot {
        now_bpm: 150.0,
        main_bpm: 300.0,
        min_bpm: 150.0,
        max_bpm: 300.0,
        total_notes: 4,
        ..Default::default()
    };
    let mut pending = PendingPlayStart::from_snapshot(
        1,
        options,
        &snapshot,
        &host,
        bmz_core::key_mode::PlayKeyModes::try_new(
            bmz_core::key_mode::SourceKeyMode::K7,
            bmz_core::key_mode::KeyTransformation::LocalBattle { auto_scratch: false },
        )
        .unwrap(),
        Default::default(),
    );
    pending.initialize_player2(&mut snapshot, &host, &session);
    let other = snapshot.opponent.as_ref().unwrap();
    assert_eq!(other.gauge_type, bmz_core::clear::GaugeType::Hazard as i32);
    assert_eq!(other.local.as_deref().unwrap().gauge_type, other.gauge_type);
    assert!(!snapshot.auto_note_lanes[Lane::Scratch.index()]);
    assert!(snapshot.auto_note_lanes[Lane::Scratch2.index()]);
    // Even before installing the session, only the manual scratch lights up.
    let visual = &mut pending.visual_input;
    visual.binding.entries.clear();
    for (key, lane) in [(KeyCode::KeyA, Lane::Scratch), (KeyCode::KeyL, Lane::Scratch2)] {
        let press =
            physical_key_to_device_input(PhysicalKey::Code(key), ElementState::Pressed, false)
                .unwrap();
        visual.binding.entries.push(bmz_gameplay::input::binding::BindingEntry {
            device: None,
            control: press.control.clone(),
            lane,
            scratch_direction: None,
        });
        visual.apply_event(&press, TimeUs(100_000));
    }
    assert_eq!(visual.lane_keyon_started_at[Lane::Scratch.index()], Some(TimeUs(100_000)));
    assert_eq!(visual.lane_keyon_started_at[Lane::Scratch2.index()], None);
    pending.rebase_lane_to_prepared_chart(
        &primary,
        Some(&opponent),
        &mut snapshot,
        &host,
        &app,
        false,
    );
    let lane = pending.local_lane.as_mut().unwrap();
    assert_eq!(pending.lane.hsfix_base_bpm, 300.0);
    assert_eq!(lane.lane.hsfix_base_bpm, 150.0);
    let other = snapshot.opponent.as_ref().unwrap();
    assert_eq!(other.total_notes, 1);
    assert_eq!(other.local.as_ref().unwrap().display_hispeed, lane.lane.display_hispeed());
    lane.actions.push(PlayLaneAction::ToggleLaneCoverVisibility);
    lane.actions.push(PlayLaneAction::ToggleHispeedMode);
    assert!(!lane.settings_edited());
    lane.actions.push(PlayLaneAction::Hispeed(HispeedChange::Up));
    assert!(lane.settings_edited());
}

#[test]
fn pending_floating_ratio_change_matches_session_after_chart_is_prepared() {
    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 1.0);
    profile.lane.floating_policy = FloatingPolicyConfig::Locked;
    profile.lane.target_green_number = 300;
    for timing in TIMINGS {
        for hs_fix in
            [HsFixOption::StartBpm, HsFixOption::MaxBpm, HsFixOption::MinBpm, HsFixOption::MainBpm]
        {
            let result =
                assert_pending_matches_session(&profile, KeyMode::K7, KeyMode::K7, hs_fix, timing);
            if hs_fix == HsFixOption::MaxBpm && matches!(timing, PreparedTiming::AfterEntry) {
                // placeholderは初期BPM150、実sessionは最大BPM300から求めるため基準が異なる。
                assert!(
                    (result.placeholder_base - 3.2).abs() < 0.01,
                    "placeholder={}",
                    result.placeholder_base
                );
            }
        }
    }
}

#[test]
fn pending_lr2_ratio_change_matches_session_after_chart_is_prepared() {
    let profile = ratio_profile(BaseHispeedConfig::Lr2, 3.0, 1.0);
    for timing in TIMINGS {
        for hs_fix in
            [HsFixOption::Off, HsFixOption::MaxBpm, HsFixOption::MinBpm, HsFixOption::MainBpm]
        {
            let result =
                assert_pending_matches_session(&profile, KeyMode::K7, KeyMode::K7, hs_fix, timing);
            // 操作前の表示HSは、どの基準BPMでも保存値の3.00のまま。
            assert_eq!(result.pending_before_actions, 3.0, "{hs_fix:?} {timing:?}");
            assert_eq!(result.session_before_actions, 3.0, "{hs_fix:?} {timing:?}");
        }
    }
}

#[test]
fn pending_lr2_main_bpm_uses_chart_main_bpm_for_display_scale() {
    let chart = bpm_change_chart(KeyMode::K7);
    let timing_map = bmz_chart::timing::TimingMap::from_chart_timing_events(
        chart.metadata.initial_bpm,
        &chart.timing_events,
    );
    assert_eq!(crate::screens::play_session::main_bpm_for_chart(&chart, &timing_map, false), 300.0);
    let profile = ratio_profile(BaseHispeedConfig::Lr2, 3.0, 1.0);
    for timing in TIMINGS {
        let _ = assert_pending_matches_session(
            &profile,
            KeyMode::K7,
            KeyMode::K7,
            HsFixOption::MainBpm,
            timing,
        );
    }
}

#[test]
fn pending_lane_refresh_uses_the_resolved_visual_offset_even_when_editing_dp() {
    use bmz_core::key_mode::PlayKeyModes;

    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 1.0, 1.0);
    profile.normalize_play_mode_configs();
    profile.activate_play_mode(InputKeyMode::K7);
    profile.judge.visual_offset_us = 40_000;
    profile.activate_play_mode(InputKeyMode::K14);
    profile.judge.visual_offset_us = 0;
    let mut chart = bpm_change_chart(KeyMode::K7);
    crate::screens::play_session::expand_opponent_for_test(&mut chart);
    let mut snapshot =
        RenderSnapshot { time: TimeUs(980_000), now_bpm: 150.0, ..Default::default() };
    let mut pending = PendingPlayStart::from_snapshot(
        1,
        PlayStartOptions { session_mode: SessionMode::GBattle, ..Default::default() },
        &snapshot,
        &profile,
        PlayKeyModes::from_import(KeyMode::K14),
        Default::default(),
    );
    profile.activate_input_mode(InputKeyMode::K7);
    let modes = chart.metadata.key_modes;
    assert!(pending.resolve_key_modes(modes, &profile, Default::default()).is_some());
    let rebase =
        |pending: &mut PendingPlayStart, snapshot: &mut RenderSnapshot, profile: &ProfileConfig| {
            pending.rebase_lane_to_prepared_chart(
                &chart,
                None,
                snapshot,
                profile,
                &AppConfig::default(),
                false,
            );
        };
    rebase(&mut pending, &mut snapshot, &profile);
    assert_eq!(pending.prepared_lane_time, Some(TimeUs(1_020_000)));
    assert_eq!(snapshot.now_bpm, 300.0);
    // Changing the editable mode alone must not invalidate a 7K lane in a 14K layout.
    profile.activate_input_mode(InputKeyMode::K14);
    assert!(pending.prepared_lane_is_current(&profile, snapshot.time));
    // The editable mode now matches the old cache, but the 7K visual offset crossed a BPM change.
    profile.judge.visual_offset_us = 40_000;
    profile.activate_input_mode(InputKeyMode::K7);
    profile.judge.visual_offset_us = -40_000;
    profile.activate_input_mode(InputKeyMode::K14);
    assert!(!pending.prepared_lane_is_current(&profile, snapshot.time));
    rebase(&mut pending, &mut snapshot, &profile);
    assert_eq!(pending.prepared_lane_time, Some(TimeUs(940_000)));
    assert_eq!(snapshot.now_bpm, 150.0);
    assert!(pending.prepared_lane_is_current(&profile, snapshot.time));
    assert!(!pending.prepared_lane_is_current(&profile, TimeUs(990_000)));
}

#[test]
fn a_visual_offset_refresh_replays_hispeed_steps_for_the_resolved_input_mode() {
    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 2.0, 0.5);
    profile.normalize_play_mode_configs();
    profile.activate_input_mode(InputKeyMode::K14);
    profile.lane.hispeed_change_ratio = 0.25;
    profile.activate_input_mode(InputKeyMode::K7);
    let mut chart = bpm_change_chart(KeyMode::K7);
    crate::screens::play_session::expand_opponent_for_test(&mut chart);
    let options = PlayStartOptions {
        session_mode: SessionMode::GBattle,
        hs_fix: HsFixOption::Off,
        ..Default::default()
    };
    let mut snapshot = RenderSnapshot { now_bpm: 150.0, ..Default::default() };
    let config = AppConfig::default();
    let mut pending = PendingPlayStart::from_snapshot(
        1,
        options.clone(),
        &snapshot,
        &profile,
        chart.metadata.key_modes,
        Default::default(),
    );
    pending.lane_actions.push(PlayLaneAction::Hispeed(HispeedChange::Up));
    pending.rebase_lane_to_prepared_chart(&chart, None, &mut snapshot, &profile, &config, false);
    let expected = pending.lane.hispeed;
    assert_eq!(expected, 3.0);

    profile.judge.visual_offset_us = 12_000;
    profile.activate_input_mode(InputKeyMode::K14);
    assert!(!pending.prepared_lane_is_current(&profile, snapshot.time));
    pending.rebase_lane_to_prepared_chart(&chart, None, &mut snapshot, &profile, &config, false);
    assert_eq!(pending.lane.hispeed, expected);

    let mut session = crate::screens::play_session::build_game_session(
        std::sync::Arc::new(chart),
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
    assert_eq!(session.hispeed, expected);

    // 引き継ぎ後の操作にも7Kの比率 (2.0 × 0.5) を使う。
    assert_eq!(session.key_modes().input(), InputKeyMode::K7);
    press_hispeed(&mut session, &profile, HispeedChange::Up);
    assert_eq!(session.hispeed, 4.0);
}

#[test]
fn pending_rebinds_when_a_native_dp_plan_resolves_to_an_opponent_layout() {
    use bmz_core::key_mode::PlayKeyModes;
    use bmz_gameplay::input::backend::{DeviceId, PhysicalControl};

    let mut profile = ratio_profile(BaseHispeedConfig::Classic, 3.0, 1.0);
    profile.play.hs_fix = crate::config::profile_config::HsFixConfig::StartBpm;
    profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K14);
    profile.play.hs_fix = crate::config::profile_config::HsFixConfig::Off;
    let mut chart = bpm_change_chart(KeyMode::K7);
    crate::screens::play_session::expand_opponent_for_test(&mut chart);
    let planned = PlayKeyModes::from_import(KeyMode::K14);
    let actual = chart.metadata.key_modes;
    assert_eq!(planned.layout(), actual.layout());
    let mut pending = PendingPlayStart::from_snapshot(
        1,
        PlayStartOptions { session_mode: SessionMode::GBattle, ..Default::default() },
        &RenderSnapshot::default(),
        &profile,
        planned,
        Default::default(),
    );
    let control = PhysicalControl::KeyboardKey("M".into());
    let dp_lane = pending.visual_input.binding.resolve(DeviceId(1), &control).unwrap();
    pending.visual_input.lane_keyon_started_at[dp_lane.index()] = Some(TimeUs(10));
    pending.lane_actions.push(PlayLaneAction::Hispeed(HispeedChange::Up));
    assert!(pending.resolve_key_modes(planned, &profile, Default::default()).is_none());
    assert_eq!(pending.visual_input.lane_keyon_started_at[dp_lane.index()], Some(TimeUs(10)));

    profile.activate_play_mode(bmz_core::key_mode::InputKeyMode::K7);
    let input = pending.resolve_key_modes(actual, &profile, Default::default()).unwrap();
    assert_eq!(input.key_mode, InputKeyMode::K7);
    assert_eq!(pending.key_modes, actual);
    assert_eq!(pending.options.hs_fix, HsFixOption::StartBpm);
    assert_eq!(pending.lane_actions.len(), 1);
    assert_eq!(input.binding.resolve(DeviceId(1), &control), None);
    assert_eq!(pending.visual_input.binding.resolve(DeviceId(1), &control), None);
    assert_eq!(pending.visual_input.lane_keyon_started_at[dp_lane.index()], None);
    let native = PlayKeyModes::from_import(KeyMode::K7);
    assert!(pending.resolve_key_modes(native, &profile, Default::default()).is_none());
    assert_eq!(pending.key_modes, native);
}

/// G-BATTLEでは表示用のレーンが増えても、設定は元譜面のものを使う。
#[test]
fn pending_uses_the_input_mode_for_expanded_battle_charts() {
    for (single, double) in [
        (InputKeyMode::K7, InputKeyMode::K14),
        (InputKeyMode::K5, InputKeyMode::K10),
        (InputKeyMode::K24, InputKeyMode::K48),
    ] {
        for change_type in HispeedChangeTypeConfig::ORDER {
            let mut profile = ratio_profile(BaseHispeedConfig::Classic, 1.0, 1.0);
            profile.lane.hispeed_change_type = change_type;
            profile.activate_play_mode(double);
            profile.lane.hispeed = 1.0;
            profile.activate_play_mode(single);
            profile.lane.hispeed = 3.0;
            profile.sync_active_play_mode();
            assert_eq!(profile.play_mode_config(double).hispeed, 1.0);
            assert_eq!(profile.play_mode_config(single).hispeed, 3.0);

            for timing in TIMINGS {
                let result = assert_pending_matches_session(
                    &profile,
                    double.raw(),
                    single.raw(),
                    HsFixOption::Off,
                    timing,
                );
                assert_eq!(result.pending_before_actions, 3.0, "{single:?} {change_type:?}");
            }
        }
    }
}
