use super::*;
use crate::app::select_flow_mode_config::{
    play_config_key_mode_for_runtime, select_item_play_mode, select_item_source_mode,
};
use bmz_core::key_mode::{InputKeyMode, SourceKeyMode};

#[test]
fn take_analog_scroll_steps_keeps_remainder() {
    let mut buffer = 7;
    assert_eq!(take_analog_scroll_steps(&mut buffer, 3), 2);
    assert_eq!(buffer, 1);

    let mut buffer = -7;
    assert_eq!(take_analog_scroll_steps(&mut buffer, 3), -2);
    assert_eq!(buffer, -1);

    let mut buffer = 2;
    assert_eq!(take_analog_scroll_steps(&mut buffer, 3), 0);
    assert_eq!(buffer, 2);
}

#[test]
fn select_modifier_keys_are_handled_before_folder_back() {
    let keys = default_select_keys();
    assert!(!{
        let control = resolve_key(&keys, KeyCode::ArrowLeft);
        control.is_start() || control.is_e2()
    });
    assert!({
        let control = resolve_key(&keys, KeyCode::KeyW);
        control.is_start() || control.is_e2()
    });
    assert!(!{
        let control = resolve_key(&keys, KeyCode::KeyS);
        control.is_start() || control.is_e2()
    });
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::ArrowLeft), ElementState::Pressed, false, &keys),
        Some(SelectAction::ExitFolder)
    );
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyW), ElementState::Pressed, false, &keys),
        Some(SelectAction::ExitFolder)
    );
    assert_eq!(
        select_action(PhysicalKey::Code(KeyCode::KeyS), ElementState::Pressed, false, &keys),
        Some(SelectAction::ExitFolder)
    );
}

#[test]
fn select_start_key_uses_profile_start_binding() {
    let keys = default_select_keys();
    assert!(resolve_key(&keys, KeyCode::KeyQ).is_start());
    assert!(!resolve_key(&keys, KeyCode::KeyW).is_start());
    assert!(!resolve_key(&keys, KeyCode::KeyS).is_start());
}

#[test]
fn select_key_bindings_map_e1_plus_key7_to_autoplay_option() {
    let keys = default_select_keys();

    assert!(resolve_named(&keys, "Q").is_start());
    assert!(resolve_named(&keys, "V").is_ui_key(7));
    assert!(resolve_named(&keys, "V").is_enter());
}

#[test]
fn select_key_bindings_include_e3_action() {
    let keys = default_select_keys();

    assert!(resolve_named(&keys, "E").is_e3());
}

#[test]
fn select_key_bindings_expose_key2_for_gas_toggle() {
    let keys = default_select_keys();

    assert!(resolve_named(&keys, "Q").is_start());
    assert!(resolve_named(&keys, "W").is_back());
    assert!(resolve_named(&keys, "S").is_back());
    assert!(resolve_named(&keys, "D").is_back());
    assert!(resolve_named(&keys, "F").is_back());
    assert!(resolve_named(&keys, "S").select_lane().map(|lane| lane.lane) == Some(Lane::Key2));
}

#[test]
fn select_key_bindings_expose_2p_keys_for_random2() {
    let keys = default_select_keys();

    assert!(resolve_named(&keys, "M").select_lane().map(|lane| lane.lane) == Some(Lane::Key8));
    assert!(resolve_named(&keys, "K").select_lane().map(|lane| lane.lane) == Some(Lane::Key9));
    assert!(resolve_named(&keys, "Comma").select_lane().map(|lane| lane.lane) == Some(Lane::Key10));
    assert!(resolve_named(&keys, "L").select_lane().map(|lane| lane.lane) == Some(Lane::Key11));
    assert!(
        resolve_named(&keys, "Period").select_lane().map(|lane| lane.lane) == Some(Lane::Key12)
    );
    assert!(
        resolve_named(&keys, "Semicolon").select_lane().map(|lane| lane.lane) == Some(Lane::Key13)
    );
    assert!(resolve_named(&keys, "Slash").select_lane().map(|lane| lane.lane) == Some(Lane::Key14));
}

#[test]
fn select_key_bindings_treat_2p_keys_as_ui_equivalents() {
    let keys = select_keys_with_full_2p_bindings();

    for control in ["M", "Comma", "Period", "Slash", "P2K7"] {
        assert!(
            resolve_named(&keys, control).is_enter(),
            "{control} should decide like odd 1P keys"
        );
    }
    for control in ["K", "L", "Semicolon", "P2K6"] {
        assert!(
            resolve_named(&keys, control).is_back(),
            "{control} should go back like even 1P keys"
        );
    }
    assert_eq!(resolve_named(&keys, "M").ui_lane(), Some(Lane::Key1));
    assert_eq!(resolve_named(&keys, "K").ui_lane(), Some(Lane::Key2));
    assert_eq!(resolve_named(&keys, "Comma").ui_lane(), Some(Lane::Key3));
    assert_eq!(resolve_named(&keys, "L").ui_lane(), Some(Lane::Key4));
    assert_eq!(resolve_named(&keys, "Period").ui_lane(), Some(Lane::Key5));
    assert_eq!(resolve_named(&keys, "Semicolon").ui_lane(), Some(Lane::Key6));
    assert_eq!(resolve_named(&keys, "Slash").ui_lane(), Some(Lane::Key7));
    assert_eq!(resolve_named(&keys, "P2K6").ui_lane(), Some(Lane::Key6));
    assert_eq!(resolve_named(&keys, "P2K7").ui_lane(), Some(Lane::Key7));
}

#[test]
fn select_gauge_auto_shift_toggle_requires_start_then_key2() {
    let keys = default_select_keys();

    assert!(should_toggle_select_gauge_auto_shift(&resolve_named(&keys, "S"), true, true));
    assert!(should_toggle_select_gauge_auto_shift(&resolve_named(&keys, "K"), true, true));
    assert!(!should_toggle_select_gauge_auto_shift(&resolve_named(&keys, "Q"), false, true));
    assert!(!should_toggle_select_gauge_auto_shift(&resolve_named(&keys, "Q"), true, true));
    assert!(!should_toggle_select_gauge_auto_shift(&resolve_named(&keys, "W"), true, false));
}

#[test]
fn select_judge_auto_adjust_toggle_requires_start_then_key3() {
    let keys = default_select_keys();

    assert!(should_toggle_select_judge_auto_adjust(&resolve_named(&keys, "X"), true, true));
    assert!(should_toggle_select_judge_auto_adjust(&resolve_named(&keys, "Comma"), true, true));
    assert!(!should_toggle_select_judge_auto_adjust(&resolve_named(&keys, "X"), false, true));
    assert!(!should_toggle_select_judge_auto_adjust(&resolve_named(&keys, "S"), true, true));
    assert!(!should_toggle_select_judge_auto_adjust(&resolve_named(&keys, "W"), true, false));
}

#[test]
fn select_skin_cover_events_toggle_sudden_and_hidden_independently() {
    assert_eq!(toggled_select_sudden(LaneEffectConfig::Off), LaneEffectConfig::Sudden);
    assert_eq!(toggled_select_sudden(LaneEffectConfig::Hidden), LaneEffectConfig::HiddenSudden);
    assert_eq!(toggled_select_sudden(LaneEffectConfig::HiddenSudden), LaneEffectConfig::Hidden);

    assert_eq!(toggled_select_hidden(LaneEffectConfig::Off), LaneEffectConfig::Hidden);
    assert_eq!(toggled_select_hidden(LaneEffectConfig::Sudden), LaneEffectConfig::HiddenSudden);
    assert_eq!(toggled_select_hidden(LaneEffectConfig::HiddenSudden), LaneEffectConfig::Sudden);
}

#[test]
fn select_play_mode_uses_chart_mode_and_filter_fallback() {
    assert_eq!(select_item_source_mode(None, SelectModeFilter::All), None);
    assert_eq!(select_item_source_mode(None, SelectModeFilter::K14), Some(SourceKeyMode::K14));

    let chart = chart_row_with_mode(1, "5K");
    assert_eq!(
        select_item_source_mode(Some(&chart), SelectModeFilter::All),
        Some(SourceKeyMode::K5)
    );
    assert_eq!(
        select_item_source_mode(Some(&chart), SelectModeFilter::K14),
        Some(SourceKeyMode::K5)
    );
}

#[test]
fn selection_converts_only_known_sources_and_preserves_the_mixed_course_guard() {
    use crate::config::profile_config::KeyModeConversionConfig as Conversion;
    use crate::play_key_modes::PlayKeyOptions;

    let mut missing = select_chart_row(1);
    missing.chart = None;
    let missing = SelectItem::Chart(missing);
    let unknown = chart_row_with_mode(2, "unknown");
    let chart = chart_row_with_mode(3, "7K");
    let mut course = select_course_row(2, 2);
    let mixed = SelectItem::Course(course.clone());
    course.common_key_mode = Some(KeyMode::K7);
    let mut partial = course.clone();
    partial.resolved_count = 1;
    let partial = SelectItem::Course(partial);
    let course = SelectItem::Course(course);
    for (double, conversion, expected) in [
        (DoubleOption::Off, Conversion::SevenToNine, InputKeyMode::K9),
        (DoubleOption::Off, Conversion::SpToDp, InputKeyMode::K14),
        (DoubleOption::Battle, Conversion::Off, InputKeyMode::K14),
        (DoubleOption::BattleAutoScratch, Conversion::Off, InputKeyMode::K14),
    ] {
        let options = PlayKeyOptions::for_profile(SessionMode::Normal, false, double, conversion);
        let slot = |item, filter| {
            select_item_play_mode(
                item,
                filter,
                options,
                bmz_gameplay::rule::RuleMode::Beatoraja.into(),
            )
        };
        assert_eq!(slot(None, SelectModeFilter::All), Some(InputKeyMode::K7));
        assert_eq!(slot(None, SelectModeFilter::K7), Some(expected));
        for filter in [SelectModeFilter::All, SelectModeFilter::K7, SelectModeFilter::K14] {
            for item in [&missing, &unknown] {
                assert_eq!(select_item_source_mode(Some(item), filter), None);
                assert_eq!(slot(Some(item), filter), Some(InputKeyMode::K7));
            }
            assert_eq!(slot(Some(&mixed), filter), None);
            assert_eq!(select_item_source_mode(Some(&partial), filter), Some(SourceKeyMode::K7));
            assert_eq!(slot(Some(&partial), filter), None);
            assert_eq!(slot(Some(&chart), filter), Some(expected));
            assert_eq!(slot(Some(&course), filter), Some(expected));
        }
    }
}

#[test]
fn select_conversion_keeps_source_mode_for_random_mix_and_attempt_identity() {
    use crate::config::profile_config::KeyModeConversionConfig as Conversion;
    let item = chart_row_with_mode(1, "7K");
    let SelectItem::Chart(row) = &item else { unreachable!() };
    let chart = row.chart.as_ref().unwrap();
    for (conversion, expected) in [
        (Conversion::SevenToNine, KeyMode::K9),
        (Conversion::SpToDp, KeyMode::K14),
        (Conversion::SevenToSix, KeyMode::K6),
    ] {
        let source = select_item_source_mode(Some(&item), SelectModeFilter::All).unwrap();
        assert_eq!(source, SourceKeyMode::K7);
        let mix = crate::app::select_random_mix::build_random_mix_definition(
            std::slice::from_ref(chart),
            crate::config::profile_config::RandomMixConfig { bpm_range: 0, ..Default::default() },
            source,
            7,
        )
        .expect("conversion must not exclude the selected source mode from RANDOM MIX");
        assert_eq!(mix.entries[0].chart_id, Some(chart.chart_id));
        assert!(conversion.applies_to(source));
        assert_eq!(
            conversion
                .resolve(source, crate::config::profile_config::SevenToNineRuleMode::Keys7)
                .unwrap()
                .input()
                .raw(),
            expected
        );
        assert_eq!(
            crate::skin_extension::select_keys(
                Some(
                    crate::play_key_modes::PlayKeyOptions::for_profile(
                        SessionMode::Normal,
                        false,
                        DoubleOption::Off,
                        conversion
                    )
                    .resolve(source)
                ),
                DoubleOption::Off,
                Default::default(),
            )
            .effective_key_mode()
            .unwrap(),
            expected
        );
    }
}

#[test]
fn select_play_mode_requires_a_common_resolved_course_mode() {
    let mut same_mode = select_course_row(2, 2);
    same_mode.common_key_mode = Some(KeyMode::K14);
    let same_mode = SelectItem::Course(same_mode);
    assert_eq!(
        select_item_source_mode(Some(&same_mode), SelectModeFilter::All),
        Some(SourceKeyMode::K14)
    );

    let mixed = SelectItem::Course(select_course_row(2, 2));
    assert_eq!(select_item_source_mode(Some(&mixed), SelectModeFilter::K7), None);
}

#[test]
fn visual_offset_runtime_mode_prefers_active_then_pending_play_mode() {
    assert_eq!(
        play_config_key_mode_for_runtime(Some(InputKeyMode::K9), Some(InputKeyMode::K7)),
        Some(InputKeyMode::K9)
    );
    assert_eq!(
        play_config_key_mode_for_runtime(None, Some(InputKeyMode::K10)),
        Some(InputKeyMode::K10)
    );
    assert_eq!(play_config_key_mode_for_runtime(None, None), None);
}

#[test]
fn visual_offset_runtime_mode_updates_only_actual_mode_and_roundtrips() {
    let mut profile = ProfileConfig::new_default("default", "Default", 0);
    profile.activate_play_mode(InputKeyMode::K7);
    profile.judge.visual_offset_us = 1_000;
    profile.sync_active_play_mode();
    profile.activate_play_mode(InputKeyMode::K9);
    profile.judge.visual_offset_us = 2_000;
    profile.sync_active_play_mode();

    let runtime_mode =
        play_config_key_mode_for_runtime(Some(InputKeyMode::K9), Some(InputKeyMode::K7)).unwrap();
    profile.activate_play_mode(runtime_mode);
    assert!(crate::config::settings_registry::adjust_settings_value(
        &mut profile,
        crate::config::settings_registry::SettingsEntryId::VisualOffsetMs,
        1,
    ));
    profile.sync_active_play_mode();

    let mut restored: ProfileConfig = toml::from_str(&toml::to_string(&profile).unwrap()).unwrap();
    restored.normalize_play_mode_configs();
    assert_eq!(restored.play_mode_config(InputKeyMode::K7).visual_offset_us, 1_000);
    assert_eq!(restored.play_mode_config(InputKeyMode::K9).visual_offset_us, 3_000);
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "creates a Winit event loop; run alone with --ignored"]
fn visual_offset_change_during_play_load_keeps_play_preload() {
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        maintenance_tx,
        None,
    )
    .unwrap();
    app.viewer_mode = false;
    app.boot.profile_config.activate_play_mode(InputKeyMode::K7);
    app.boot.profile_config.judge.visual_offset_us = 0;
    app.boot.profile_config.sync_active_play_mode();
    app.play.pending_play_start = Some(PendingPlayStart::from_snapshot(
        1,
        Default::default(),
        &RenderSnapshot::default(),
        &app.boot.profile_config,
        bmz_core::key_mode::PlayKeyModes::from_import(KeyMode::K7),
        Default::default(),
    ));
    let generation = app.play.play_preload_generation;

    // LOAD中 (active_play 前) の変更でpreloadを捨てると、Play開始が永久に止まる。
    assert!(app.adjust_visual_offset_ms(1));

    assert_eq!(app.play.play_preload_generation, generation);
    assert!(app.play.pending_play_start.is_some());
    assert_eq!(app.boot.profile_config.play_mode_config(InputKeyMode::K7).visual_offset_us, 1_000);
}

#[test]
fn result_panel_direct_selection_matches_tab_availability() {
    assert_eq!(selected_result_panel(1, 2, true, true), Some(2));
    assert_eq!(selected_result_panel(2, 1, true, true), Some(1));
    assert_eq!(selected_result_panel(2, 1, true, false), None);
    assert_eq!(selected_result_panel(1, 2, true, false), Some(2));
    assert_eq!(selected_result_panel(2, 2, true, true), None);
    assert_eq!(selected_result_panel(1, 2, false, true), None);
}

#[test]
fn play_option_control_uses_chart_mode_instead_of_select_input_mode() {
    let input = crate::config::play_input::default_profile_input();
    assert_eq!(input.select_input_mode, SelectInputModeConfig::Key7Key14);
    let keys = SceneInputResolver::from_profile(&input);
    let play_input = play_option_input_for(&input, KeyMode::K9);

    assert_eq!(
        keyboard_play_option("B", true, false, &keys, &play_input, &input),
        Some(PlayOptionControl::LaneCoverKey { direction: -1, fine: false })
    );
    assert_eq!(
        keyboard_play_option("G", true, false, &keys, &play_input, &input),
        Some(PlayOptionControl::LaneCoverKey { direction: 1, fine: false })
    );
}

#[test]
fn configured_note_duration_uses_saved_target_with_covers_in_every_hispeed_mode() {
    for (base_hispeed, floating_policy) in [
        (BaseHispeedConfig::Normal, FloatingPolicyConfig::Disabled),
        (BaseHispeedConfig::Classic, FloatingPolicyConfig::Disabled),
        (BaseHispeedConfig::Lr2, FloatingPolicyConfig::Disabled),
        (BaseHispeedConfig::Classic, FloatingPolicyConfig::Locked),
        (BaseHispeedConfig::Normal, FloatingPolicyConfig::Toggle),
        (BaseHispeedConfig::Classic, FloatingPolicyConfig::Toggle),
    ] {
        let config = PlayModeConfig {
            base_hispeed,
            floating_policy,
            normal_hispeed_level: 18,
            target_green_number: 283,
            lane_effect: LaneEffectConfig::HiddenSudden,
            sudden: 224,
            lift: 136,
            lift_enabled: true,
            hidden: 150,
            ..PlayModeConfig::default()
        };
        let duration_ms = WinitApp::configured_note_display_duration_ms(&config);
        assert_eq!(duration_ms, 472, "{base_hispeed:?}, {floating_policy:?}");
        assert_eq!(bmz_render::skin::duration_to_green_number_ms(duration_ms), 283);
    }
}

#[test]
fn profile_play_option_changes_sync_all_select_runtime_options() {
    let profile = ProfileConfig::new_default("default", "Default", 1);
    let before = profile.play.clone();
    let current = select_play_options_from_profile(&before);
    let mut after = before.clone();
    after.gauge = GaugeTypeConfig::AutoShift;
    after.gauge_auto_shift = GaugeAutoShiftConfig::Continue;
    after.bottom_shiftable_gauge = BottomShiftableGaugeConfig::Normal;
    after.random = RandomOptionConfig::SRandom;
    after.random2 = RandomOptionConfig::RRandom;
    after.double_option = DoubleOptionConfig::Flip;
    after.hs_fix = HsFixConfig::MainBpm;
    after.target = TargetOptionConfig::RankAaa;
    after.auto_play = true;

    let synced = merge_changed_select_play_options_from_profile(current, &before, &after);

    assert_eq!(synced.gauge, GaugeTypeConfig::ExHard);
    assert_eq!(synced.gauge_auto_shift, GaugeAutoShiftConfig::BestClear);
    assert_eq!(synced.bottom_shiftable_gauge, BottomShiftableGaugeConfig::Normal);
    assert_eq!(synced.arrange, ArrangeOption::SRandom);
    assert_eq!(synced.arrange_2p, ArrangeOption::RRandom);
    assert_eq!(synced.double_option, DoubleOption::Flip);
    assert_eq!(synced.hs_fix, HsFixOption::MainBpm);
    assert_eq!(synced.target, TargetOption::RankAaa);
    assert_eq!(synced.session_mode, SessionMode::Autoplay);
}
