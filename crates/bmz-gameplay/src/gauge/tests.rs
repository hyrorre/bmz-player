use super::*;

#[test]
fn assist_easy_equal_damage_only_changes_beatoraja_assist_easy_deltas() {
    for (property, key_mode) in [
        (GaugeProperty::FiveKeys, RuleKeyMode::K5),
        (GaugeProperty::SevenKeys, RuleKeyMode::K7),
        (GaugeProperty::Pms, RuleKeyMode::K9),
        (GaugeProperty::Keyboard, RuleKeyMode::K24),
        (GaugeProperty::Lr2, RuleKeyMode::K7),
    ] {
        for rule_mode in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx, RuleMode::Lr2] {
            let make = |enabled| {
                GaugeState::for_play(
                    GaugeType::AssistEasy,
                    GaugeAutoShiftMode::Off,
                    160.0,
                    1000,
                    GaugeRules {
                        property,
                        rule_mode,
                        key_mode,
                        legacy_beatoraja_gauge: false,
                        assist_easy_equal_damage: enabled,
                        legacy_course: None,
                    },
                )
            };
            let base = make(false);
            let mut expected = base.clone();
            expected.configured_assist_easy_equal_damage = true;
            if rule_mode == RuleMode::Beatoraja {
                let values = base
                    .gauges
                    .iter()
                    .find(|g| g.definition.gauge_type == GaugeType::Easy)
                    .unwrap()
                    .definition
                    .values;
                expected.assist_easy_equal_damage = true;
                let assist = expected
                    .gauges
                    .iter_mut()
                    .find(|g| g.definition.gauge_type == GaugeType::AssistEasy)
                    .unwrap();
                assert_eq!(assist.definition.values[..3], values[..3]);
                assert!(
                    assist.definition.values[3..]
                        .iter()
                        .zip(&values[3..])
                        .all(|(old, easy)| easy <= old)
                );
                assist.definition.values = values;
            }
            assert_eq!(make(true), expected, "{property:?} {rule_mode:?}");
        }
    }
}

#[test]
fn assist_easy_equal_damage_applies_before_gas_selects_result_gauge() {
    for mode in [GaugeAutoShiftMode::Off, GaugeAutoShiftMode::BestClear] {
        for (enabled, expected, clears) in [(false, 61.0, true), (true, 59.5, false)] {
            let selected = if mode == GaugeAutoShiftMode::Off {
                GaugeType::AssistEasy
            } else {
                GaugeType::Hazard
            };
            let mut gauge = GaugeState::for_play(
                selected,
                mode,
                160.0,
                1000,
                GaugeRules {
                    property: GaugeProperty::SevenKeys,
                    rule_mode: RuleMode::Beatoraja,
                    key_mode: RuleKeyMode::K7,
                    legacy_beatoraja_gauge: false,
                    assist_easy_equal_damage: enabled,
                    legacy_course: None,
                },
            );
            for g in &mut gauge.gauges {
                g.value = if g.definition.gauge_type == GaugeType::AssistEasy { 64.0 } else { 0.0 };
            }
            gauge.apply_judge(Judge::Poor, 1.0);
            let assist = gauge
                .gauges
                .iter()
                .find(|g| g.definition.gauge_type == GaugeType::AssistEasy)
                .unwrap();
            assert_eq!(assist.value, expected);
            assert_eq!(assist.definition.border, 60.0);
            assert_eq!(assist.is_qualified(), clears);
            assert_eq!(gauge.result_gauge().is_qualified(), clears);
            if clears {
                assert_eq!(
                    gauge.result_gauge().definition.clear_type,
                    Some(ClearType::LightAssistEasy)
                );
            }
        }
    }
}

#[test]
fn kaleid_death_points_survive_auto_shift_and_exclude_carried_zero() {
    let mut state = GaugeState::new_auto_shift(260.0, 500);
    let point = |notes| {
        Some(GaugeDeathPoint {
            time: bmz_core::time::TimeUs(1000 * i64::from(notes)),
            past_notes: notes,
        })
    };
    let death = |state: &GaugeState, kind| {
        state.gauges.iter().find(|g| g.definition.gauge_type == kind).unwrap().death_point
    };
    state.apply_judge_at(Judge::Poor, 1.0, point(4));
    assert_eq!(death(&state, GaugeType::Hazard), point(4));
    assert_ne!(state.selected, GaugeType::Hazard);
    assert_eq!(death(&state, GaugeType::Hard), None);
    state.apply_mine_at(200.0, point(5));
    assert_eq!(death(&state, GaugeType::Hazard), point(4));
    assert_eq!(death(&state, GaugeType::Hard), point(5));
    assert_eq!(death(&state, GaugeType::Normal), None);

    let mut stage = GaugeState::new(GaugeType::Class, 260.0, 500);
    stage.set_initial_values(&[
        GaugeCarryValue { gauge_type: GaugeType::Class, value: 0.0, legacy_hp: None },
        GaugeCarryValue { gauge_type: GaugeType::ExClass, value: 0.1, legacy_hp: None },
    ]);
    stage.apply_hcn_drain_at(point(10));
    stage.apply_mine_at(200.0, point(12));
    assert_eq!(death(&stage, GaugeType::Class), None);
    assert_eq!(death(&stage, GaugeType::ExClass), point(10));
    assert_eq!(death(&stage, GaugeType::ExHardClass), point(12));
}

#[test]
fn default_gauge_total_matches_beatoraja_formula() {
    assert_eq!(default_gauge_total(0), 260.0);
    assert_eq!(default_gauge_total(100), 260.0);
    let dense = default_gauge_total(2000);
    assert!(dense > 260.0);
}

#[test]
fn lr2oraja_default_gauge_total_matches_endlessdream_formula() {
    assert_eq!(lr2oraja_default_gauge_total(0), 160.0);
    assert_eq!(lr2oraja_default_gauge_total(400), 224.0);
    assert_eq!(lr2oraja_default_gauge_total(500), 256.0);
    assert_eq!(lr2oraja_default_gauge_total(600), 288.0);
    assert_eq!(lr2oraja_default_gauge_total(1000), 352.0);
}

#[test]
fn gauge_total_for_chart_uses_metadata_when_positive() {
    assert_eq!(gauge_total_for_chart(Some(320.0), 500), 320.0);
    assert_eq!(gauge_total_for_chart(Some(0.0), 500), default_gauge_total(500));
    assert_eq!(gauge_total_for_chart(None, 500), default_gauge_total(500));
}

#[test]
fn gauge_total_for_chart_and_rule_mode_uses_lr2oraja_default() {
    assert_eq!(
        gauge_total_for_chart_and_rule_mode(None, 500, RuleMode::Beatoraja),
        default_gauge_total(500)
    );
    assert_eq!(
        gauge_total_for_chart_and_rule_mode(None, 500, RuleMode::Dx),
        default_gauge_total(500)
    );
    assert_eq!(
        gauge_total_for_chart_and_rule_mode(None, 500, RuleMode::Lr2Oraja),
        lr2oraja_default_gauge_total(500)
    );
    assert_eq!(gauge_total_for_chart_and_rule_mode(Some(320.0), 500, RuleMode::Lr2Oraja), 320.0);
}

#[test]
fn bmson_total_percent_is_resolved_against_the_selected_rules_scored_note_count() {
    use bmz_chart::model::ChartMetadata;
    for (percent, expected) in [(100.0, 352.0), (0.0, 352.0), (-1.0, 352.0), (150.0, 528.0)] {
        let metadata = ChartMetadata {
            bmson_total_percent: Some(percent),
            total: Some(460.909),
            ..Default::default()
        };
        let total = gauge_total_for_play(&metadata, 1000, RuleMode::Lr2Oraja);
        assert_eq!(total, expected);
        let gauge = GaugeState::new_with_property_and_rule_mode(
            GaugeType::Normal,
            total,
            1000,
            GaugeProperty::Lr2,
            RuleMode::Lr2Oraja,
        );
        assert_eq!(gauge.current().definition.values[0], (expected / 1000.0) as f32);
    }
    let bms = ChartMetadata { total: Some(100.0), ..Default::default() };
    assert_eq!(gauge_total_for_play(&bms, 1000, RuleMode::Lr2Oraja), 100.0);
}

#[test]
fn beatoraja_recovery_rounds_after_division_and_preserves_legacy_clears() {
    // beatoraja 0.9.0, #TOTAL 144.85714. Rounding the numerator to f32
    // before division changes the clear result at the 80% border.
    for (legacy_beatoraja_gauge, expected, qualified) in
        [(false, 79.999_985_f32, false), (true, 80.000_01_f32, true)]
    {
        let mut gauge = GaugeState::for_play(
            GaugeType::Normal,
            GaugeAutoShiftMode::Off,
            144.85714,
            26,
            GaugeRules {
                key_mode: RuleKeyMode::K7,
                rule_mode: RuleMode::Beatoraja,
                property: GaugeProperty::SevenKeys,
                legacy_beatoraja_gauge,
                assist_easy_equal_damage: false,
                legacy_course: None,
            },
        );
        for _ in 0..12 {
            gauge.apply_judge(Judge::Poor, 1.0);
        }
        for _ in 0..14 {
            gauge.apply_judge(Judge::PGreat, 1.0);
        }
        assert_eq!(gauge.current().value, expected);
        assert_eq!(gauge.current().is_qualified(), qualified);
    }
}

#[test]
fn beatoraja_recovery_matches_the_hard_cap_and_operation_order() {
    let hard = definition_for_property(GaugeType::Hard, GaugeProperty::SevenKeys);
    // 0.9.0 GrooveGauge, #TOTAL 175.12345, 800 judgments (400 CNs).
    let compiled = compile_gauge_definition(&hard, 175.12345, 800);
    assert_eq!(&compiled.values.map(f32::to_bits)[..3], &[0x3d1a_dd36, 0x3cf7_c856, 0x3bf7_c856]);
    assert_eq!(&compile_gauge_definition(&hard, 160.0, 800).values[..3], &[0.0; 3]);
    assert_eq!(compile_gauge_definition(&hard, 300.0, 800).values, hard.values);
}

#[test]
fn five_keys_exhard_damage_stays_fixed_but_replays_keep_the_old_scale() {
    let base = definition_for_property(GaugeType::ExHard, GaugeProperty::FiveKeys);
    assert_eq!(base.modifier, GaugeModifier::LimitIncrement);
    for (total, notes, expected) in
        [(200.0, 1000, -15.0), (128.0, 1000, -50.0), (260.0, 100, -10.0)]
    {
        let compiled = compile_gauge_definition(&base, total, notes);
        assert_eq!(compiled.values, [0.0, 0.0, 0.0, -10.0, -20.0, -10.0]);
        let legacy = GaugeState::for_play(
            GaugeType::ExHard,
            GaugeAutoShiftMode::Off,
            total,
            notes,
            GaugeRules {
                key_mode: RuleKeyMode::K5,
                rule_mode: RuleMode::Beatoraja,
                property: GaugeProperty::FiveKeys,
                legacy_beatoraja_gauge: true,
                assist_easy_equal_damage: false,
                legacy_course: None,
            },
        );
        assert_eq!(legacy.current().definition.values[GaugeJudgeIndex::Bd as usize], expected);
    }
}

#[test]
fn beatoraja_lr2_damage_takes_the_larger_of_total_and_note_count_scales() {
    let hard = definition_for_property(GaugeType::Hard, GaugeProperty::Lr2);
    let ex = definition_for_property(GaugeType::ExHard, GaugeProperty::Lr2);
    for (notes, scale) in [
        (0, 10.0),
        (20, 10.0),
        (21, 9.8),
        (29, 8.2),
        (30, 7.0),
        (45, 6.0),
        (60, 5.0),
        (100, 4.0 + 25.0 / 65.0),
        (125, 4.0),
        (200, 3.4),
        (250, 3.0),
        (400, 2.4),
        (500, 2.0),
        (750, 1.5),
        (999, 1.002),
        (1000, 1.0),
        (1300, 1.0),
    ] {
        for (base, damage) in [(&hard, -6.0), (&ex, -12.0)] {
            let compiled = compile_gauge_definition(base, 260.0, notes);
            assert_eq!(compiled.values[0], 0.1);
            assert_eq!(compiled.values[3], damage * scale, "{notes} notes");
            assert_eq!(compiled.values[5], -2.0 * scale, "{notes} notes");
        }
    }
    // At 500 notes the note multiplier is 2. The TOTAL threshold is inclusive.
    for (total, scale) in [(240.0, 2.0), (160.0, 2.0), (159.9, 2.5), (128.0, 5.0)] {
        assert_eq!(compile_gauge_definition(&hard, total, 500).values[3], -6.0 * scale);
    }
}

#[test]
fn beatoraja_revision_does_not_change_other_rules_or_their_course_overrides() {
    for rule_mode in [RuleMode::Lr2Oraja, RuleMode::Lr2, RuleMode::Dx] {
        for property in [GaugeProperty::FiveKeys, GaugeProperty::Lr2, GaugeProperty::SevenKeys] {
            let build = |legacy_beatoraja_gauge| {
                GaugeState::for_play(
                    GaugeType::ExHard,
                    GaugeAutoShiftMode::Off,
                    200.3,
                    1000,
                    GaugeRules {
                        key_mode: RuleKeyMode::K5,
                        rule_mode,
                        property,
                        legacy_beatoraja_gauge,
                        assist_easy_equal_damage: false,
                        legacy_course: None,
                    },
                )
            };
            let current = build(false);
            assert_eq!(current, build(true));
            if rule_mode == RuleMode::Lr2Oraja && property == GaugeProperty::FiveKeys {
                assert_eq!(current.current().definition.values[3], -10.0 * (10.0 / 7.0));
            }
        }
    }
}

#[test]
fn beatoraja_lr2_guts_start_below_30_percent() {
    for ty in [GaugeType::Hard, GaugeType::Class, GaugeType::ExClass] {
        for (value, rate) in [(29.999, 0.6), (30.0, 1.0), (30.001, 1.0)] {
            let mut gauge = GaugeState::new_with_property(ty, 260.0, 1000, GaugeProperty::Lr2);
            gauge.set_initial_value(value);
            let damage = gauge.current().definition.values[GaugeJudgeIndex::Bd as usize];
            gauge.apply_judge(Judge::Bad, 1.0);
            assert!((gauge.current().value - (value + damage * rate)).abs() < 0.0001);
        }
    }
}

#[test]
fn lr2oraja_exhardclass_closes_below_but_not_at_two_percent() {
    for (value, expected) in [(3.5, 0.0), (3.999, 0.0), (4.0, 2.0), (4.001, 2.001)] {
        let mut gauge = GaugeState::new_with_property_and_rule_mode(
            GaugeType::ExHardClass,
            352.0,
            1000,
            GaugeProperty::Lr2,
            RuleMode::Lr2Oraja,
        );
        gauge.set_initial_value(value);
        gauge.apply_judge(Judge::EmptyPoor, 1.0);
        assert!((gauge.current().value - expected).abs() < 0.0001);
    }
    assert_eq!(definition_for_property(GaugeType::ExHardClass, GaugeProperty::Lr2).death, 0.0);
    assert_eq!(
        definition_for_rule_mode_and_keymode(GaugeType::ExHardClass, RuleMode::Dx, RuleKeyMode::K9)
            .death,
        0.0
    );
}

#[test]
fn modify_damage_scale_matches_lr2oraja_formula() {
    assert!((modify_damage_scale(225.0, 1000) - 10.0 / 9.0).abs() < 0.000_1);
    assert!((modify_damage_scale(205.0, 1000) - 10.0 / 7.0).abs() < 0.000_1);
    assert!((modify_damage_scale(115.0, 1000) - 5.0).abs() < 0.000_1);
    assert!((modify_damage_scale(260.0, 20) - 10.0).abs() < 0.000_1);
    assert!((modify_damage_scale(260.0, 25) - 9.0).abs() < 0.000_1);
    assert!((modify_damage_scale(260.0, 45) - 6.0).abs() < 0.000_1);
}

#[test]
fn creates_selected_gauge_state_from_defaults() {
    let gauge = GaugeState::new(GaugeType::Hard, 160.0, 1000);

    assert_eq!(gauge.selected, GaugeType::Hard);
    assert_eq!(gauge.current().definition.gauge_type, GaugeType::Hard);
    assert_eq!(gauge.current().value, 100.0);
}

#[test]
fn hazard_fails_on_any_damage_judge() {
    let mut gauge = GaugeState::new(GaugeType::Hazard, 160.0, 1000);

    gauge.apply_judge(Judge::Bad, 1.0);

    assert_eq!(gauge.current().value, 0.0);
    assert!(!gauge.current().is_qualified());
    assert!(gauge.current_closes_play_on_zero());
}

#[test]
fn auto_shift_starts_from_hazard_and_falls_back_to_exhard() {
    let mut gauge = GaugeState::new_auto_shift(160.0, 1000);

    // Poor at rate 1.0 drains Hazard (value -100) in one hit, then
    // ExHard only loses -16 and stays alive.
    gauge.apply_judge(Judge::Poor, 1.0);

    assert!(gauge.auto_shift);
    assert_eq!(gauge.original, GaugeType::Hazard);
    assert_eq!(gauge.selected, GaugeType::ExHard);
}

#[test]
fn auto_shift_result_uses_highest_qualified_gauge() {
    let mut gauge = GaugeState::new_auto_shift(160.0, 1000);

    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::Hazard)
        .unwrap()
        .value = 0.0;
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::ExHard)
        .unwrap()
        .value = 0.0;
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::Hard)
        .unwrap()
        .value = 0.0;
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::Normal)
        .unwrap()
        .value = 70.0;
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::Easy)
        .unwrap()
        .value = 82.0;
    gauge.selected = GaugeType::Normal;

    let result_gauge = gauge.result_gauge();

    assert_eq!(result_gauge.definition.gauge_type, GaugeType::Easy);
}

#[test]
fn continue_mode_does_not_fail_or_shift_at_zero() {
    let mut gauge =
        GaugeState::new_with_auto_shift(GaugeType::Hard, GaugeAutoShiftMode::Continue, 160.0, 1000);

    gauge.apply_judge(Judge::Poor, 20.0);

    assert_eq!(gauge.selected, GaugeType::Hard);
    assert_eq!(gauge.current().value, 0.0);
    assert!(!gauge.current_closes_play_on_zero());
}

#[test]
fn hard_to_groove_shifts_survival_gauge_to_normal() {
    let mut gauge = GaugeState::new_with_auto_shift(
        GaugeType::ExHard,
        GaugeAutoShiftMode::HardToGroove,
        160.0,
        1000,
    );

    gauge.apply_judge(Judge::Poor, 20.0);

    assert_eq!(gauge.selected, GaugeType::Normal);
}

#[test]
fn hard_to_groove_keeps_course_gauge_at_zero() {
    let mut gauge = GaugeState::new_with_auto_shift(
        GaugeType::ExHardClass,
        GaugeAutoShiftMode::HardToGroove,
        160.0,
        1000,
    );

    gauge.apply_judge(Judge::Poor, 200.0);

    assert_eq!(gauge.selected, GaugeType::ExHardClass);
    assert_eq!(gauge.current().value, 0.0);
}

fn definition_for(gauge_type: GaugeType) -> GaugeDefinition {
    default_gauge_definitions()
        .into_iter()
        .find(|def| def.gauge_type == gauge_type)
        .expect("definition exists")
}

fn definition_for_property(gauge_type: GaugeType, property: GaugeProperty) -> GaugeDefinition {
    gauge_definitions_for(property)
        .into_iter()
        .find(|def| def.gauge_type == gauge_type)
        .expect("definition exists")
}

fn definition_for_rule_mode(gauge_type: GaugeType, rule_mode: RuleMode) -> GaugeDefinition {
    gauge_definitions_for_rule_mode(
        GaugeProperty::for_rule_mode(RuleKeyMode::K7, rule_mode, None),
        rule_mode,
    )
    .into_iter()
    .find(|def| def.gauge_type == gauge_type)
    .expect("definition exists")
}

fn definition_for_rule_mode_and_keymode(
    gauge_type: GaugeType,
    rule_mode: RuleMode,
    key_mode: RuleKeyMode,
) -> GaugeDefinition {
    gauge_definitions_for_rule_mode_and_keymode(GaugeProperty::SevenKeys, rule_mode, key_mode)
        .into_iter()
        .find(|def| def.gauge_type == gauge_type)
        .expect("definition exists")
}

#[test]
fn class_gauges_start_full_and_clear_above_zero() {
    for &(ty, expected_clear) in &[
        (GaugeType::Class, Some(ClearType::Normal)),
        (GaugeType::ExClass, Some(ClearType::Hard)),
        (GaugeType::ExHardClass, Some(ClearType::ExHard)),
    ] {
        let def = definition_for(ty);
        assert_eq!(def.init, 100.0, "{ty:?} init");
        assert_eq!(def.max, 100.0, "{ty:?} max");
        assert_eq!(def.min, 0.0, "{ty:?} min");
        assert_eq!(def.border, 0.0, "{ty:?} border");
        assert_eq!(def.clear_type, expected_clear, "{ty:?} clear_type");
    }
}

#[test]
fn class_gauge_fails_at_zero_like_survival_gauges() {
    for ty in [GaugeType::Class, GaugeType::ExClass, GaugeType::ExHardClass] {
        let mut gauge = GaugeState::new(ty, 160.0, 1000);
        gauge.apply_judge(Judge::Poor, 200.0);
        assert_eq!(gauge.current().value, 0.0, "{ty:?} should drain to zero");
        assert!(!gauge.current().is_qualified(), "{ty:?} not qualified at zero");
        assert!(gauge.current_closes_play_on_zero(), "{ty:?} closes play on zero");
    }
}

#[test]
fn class_gauges_drain_strictly_more_than_normal() {
    let class = definition_for(GaugeType::Class);
    let exclass = definition_for(GaugeType::ExClass);
    let exhardclass = definition_for(GaugeType::ExHardClass);
    // Bad index = 3. Each tier should drain at least as hard as Class.
    assert!(class.values[3] >= exclass.values[3]);
    assert!(exclass.values[3] >= exhardclass.values[3]);
}

#[test]
fn keyboard_gauge_progression_follows_each_rules_total_and_penalties() {
    use bmz_chart::model::ChartMetadata;
    for mode in [RuleKeyMode::K24, RuleKeyMode::K48] {
        let mut metadata = ChartMetadata {
            key_modes: bmz_core::key_mode::PlayKeyModes::from_import(mode.raw()),
            bmson_total_percent: Some(100.0),
            ..Default::default()
        };
        assert_eq!(GaugeProperty::from_keymode(mode), GaugeProperty::Keyboard);
        assert_eq!(gauge_total_for_play(&metadata, 1, RuleMode::Beatoraja), 300.0);
        for (rule, total, init, border, bad, poor) in [
            (RuleMode::Beatoraja, 507.0, 20.0, 70.0, 2.0, 4.0),
            (RuleMode::Lr2Oraja, 352.0, 20.0, 80.0, 4.0, 6.0),
            (RuleMode::Dx, 7605.0 / 16.5, 22.0, 80.0, 2.0, 6.0),
        ] {
            let actual = gauge_total_for_play(&metadata, 1000, rule);
            assert!((actual - total).abs() < 0.00001);
            let prop = GaugeProperty::for_rule_mode(mode, rule, None);
            let mut gauge = GaugeState::new_with_property_and_rule_mode_and_keymode(
                GaugeType::Normal,
                actual,
                1000,
                prop,
                rule,
                mode,
            );
            assert_eq!(gauge.current().definition.border, border);
            assert_eq!(gauge.current().value, init);
            let inc = total as f32 / 1000.0;
            let mut expected = init;
            for (judge, delta) in [
                (Judge::PGreat, inc),
                (Judge::Great, inc),
                (Judge::Good, inc * 0.5),
                (Judge::Bad, -bad),
                (Judge::Poor, -poor),
                (Judge::EmptyPoor, -2.0),
            ] {
                gauge.apply_judge(judge, 1.0);
                expected += delta;
                assert!((gauge.current().value - expected).abs() < 0.0001, "{rule:?} {judge:?}");
            }
        }
        metadata.bmson_total_percent = Some(150.0);
        assert_eq!(gauge_total_for_play(&metadata, 1000, RuleMode::Beatoraja), 760.5);
        assert_eq!(gauge_total_for_play(&metadata, 1000, RuleMode::Lr2Oraja), 528.0);
    }
}

#[test]
fn gauge_property_from_keymode_matches_beatoraja_player_rule() {
    assert_eq!(GaugeProperty::from_keymode(RuleKeyMode::K5), GaugeProperty::FiveKeys);
    assert_eq!(GaugeProperty::from_keymode(RuleKeyMode::K10), GaugeProperty::FiveKeys);
    assert_eq!(GaugeProperty::from_keymode(RuleKeyMode::K7), GaugeProperty::SevenKeys);
    assert_eq!(GaugeProperty::from_keymode(RuleKeyMode::K14), GaugeProperty::SevenKeys);
}

#[test]
fn class_gauge_values_differ_per_property() {
    // beatoraja FIVEKEYS の CLASS は SEVENKEYS よりはるかにマイルド。
    let class_5 = definition_for_property(GaugeType::Class, GaugeProperty::FiveKeys);
    let class_7 = definition_for_property(GaugeType::Class, GaugeProperty::SevenKeys);
    assert_eq!(class_5.values, [0.01, 0.01, 0.0, -0.5, -1.0, -0.5]);
    assert_eq!(class_7.values, [0.15, 0.12, 0.06, -1.5, -3.0, -1.5]);

    // PMS の CLASS は SEVENKEYS と回復は同じだが EmptyPoor (idx 5) が厳しい (-3 vs -1.5)。
    let class_pms = definition_for_property(GaugeType::Class, GaugeProperty::Pms);
    assert_eq!(class_pms.values[5], -3.0);

    // LR2 EXHARDCLASS は突き抜けて重い (-12 BAD)。
    let exhardclass_lr2 = definition_for_property(GaugeType::ExHardClass, GaugeProperty::Lr2);
    assert_eq!(exhardclass_lr2.values[3], -12.0);
    let class_lr2 = definition_for_property(GaugeType::Class, GaugeProperty::Lr2);
    assert_eq!(class_lr2.guts, BEATORAJA_LR2_GUTS);

    // KEYBOARD CLASS は PG/GR 回復が 0.20 と高い。
    let class_kb = definition_for_property(GaugeType::Class, GaugeProperty::Keyboard);
    assert_eq!(class_kb.values[0], 0.20);
}

#[test]
fn groove_gauge_values_match_beatoraja_gauge_property() {
    let normal_7 = definition_for_property(GaugeType::Normal, GaugeProperty::SevenKeys);
    assert_eq!(normal_7.min, 2.0);
    assert_eq!(normal_7.max, 100.0);
    assert_eq!(normal_7.init, 20.0);
    assert_eq!(normal_7.border, 80.0);
    assert_eq!(normal_7.values, [1.0, 1.0, 0.5, -3.0, -6.0, -2.0]);

    let hard_7 = definition_for_property(GaugeType::Hard, GaugeProperty::SevenKeys);
    assert_eq!(hard_7.values, [0.15, 0.12, 0.03, -5.0, -10.0, -5.0]);
    assert_eq!(hard_7.guts, HARD_GUTS);

    let exhard_7 = definition_for_property(GaugeType::ExHard, GaugeProperty::SevenKeys);
    assert_eq!(exhard_7.values, [0.15, 0.06, 0.0, -8.0, -16.0, -8.0]);

    let normal_pms = definition_for_property(GaugeType::Normal, GaugeProperty::Pms);
    assert_eq!(normal_pms.max, 120.0);
    assert_eq!(normal_pms.init, 30.0);
    assert_eq!(normal_pms.border, 85.0);
    assert_eq!(normal_pms.values, [1.0, 1.0, 0.5, -2.0, -6.0, -6.0]);

    let normal_kb = definition_for_property(GaugeType::Normal, GaugeProperty::Keyboard);
    assert_eq!(normal_kb.border, 70.0);
    assert_eq!(normal_kb.values, [1.0, 1.0, 0.5, -2.0, -4.0, -2.0]);

    let lr2_hard = definition_for_property(GaugeType::Hard, GaugeProperty::Lr2);
    assert_eq!(lr2_hard.modifier, GaugeModifier::ModifyDamage);
    assert_eq!(lr2_hard.values, [0.1, 0.1, 0.05, -6.0, -10.0, -2.0]);
}

#[test]
fn lr2oraja_hard_gauge_uses_32_percent_guts_and_2_percent_death() {
    let hard = definition_for_rule_mode(GaugeType::Hard, RuleMode::Lr2Oraja);
    assert_eq!(hard.guts, LR2_HARD_GUTS);
    assert_eq!(hard.death, 2.0);

    let mut at_threshold = GaugeState::new_with_property_and_rule_mode(
        GaugeType::Hard,
        160.0,
        1000,
        GaugeProperty::Lr2,
        RuleMode::Lr2Oraja,
    );
    let hard_at_threshold = at_threshold
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::Hard)
        .unwrap();
    hard_at_threshold.value = 32.0;
    let damage_without_guts = hard_at_threshold.definition.values[GaugeJudgeIndex::Pr as usize];
    hard_at_threshold.apply(GaugeJudgeIndex::Pr, 1.0);
    assert_eq!(hard_at_threshold.value, 32.0 + damage_without_guts);

    let mut below_threshold = GaugeState::new_with_property_and_rule_mode(
        GaugeType::Hard,
        160.0,
        1000,
        GaugeProperty::Lr2,
        RuleMode::Lr2Oraja,
    );
    let hard_below_threshold = below_threshold
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::Hard)
        .unwrap();
    hard_below_threshold.value = 31.9;
    hard_below_threshold.apply(GaugeJudgeIndex::Pr, 1.0);
    assert!((hard_below_threshold.value - (31.9 + damage_without_guts * 0.6)).abs() < 0.000_1);

    hard_below_threshold.value = 2.1;
    hard_below_threshold.apply(GaugeJudgeIndex::Epr, 0.1);
    assert_eq!(hard_below_threshold.value, 0.0);
}

#[test]
fn dx_gauge_definitions_match_lr2oraja_iidx_mode() {
    let normal = definition_for_rule_mode(GaugeType::Normal, RuleMode::Dx);
    assert_eq!(normal.modifier, GaugeModifier::Iidx);
    assert_eq!(normal.init, 22.0);
    assert_eq!(normal.values, [1.0, 1.0, 0.5, -2.0, -6.0, -2.0]);

    let hard = definition_for_rule_mode(GaugeType::Hard, RuleMode::Dx);
    assert_eq!(hard.modifier, GaugeModifier::None);
    assert_eq!(hard.values, [0.16, 0.16, 0.0, -4.5, -9.0, -4.5]);
    assert_eq!(hard.guts, DX_HARD_GUTS);

    let mut gauge = GaugeState::new_with_property_and_rule_mode(
        GaugeType::Normal,
        999.0,
        1000,
        GaugeProperty::SevenKeys,
        RuleMode::Dx,
    );
    let start = gauge.current().value;
    gauge.apply_judge(Judge::PGreat, 1.0);
    assert!((gauge.current().value - (start + iidx_total_value(1000) / 1000.0)).abs() < 0.000_1);
}

#[test]
fn dx_iidx_hard_and_class_gauges_close_below_2_percent() {
    let death_types = [
        GaugeType::Hard,
        GaugeType::ExHard,
        GaugeType::Hazard,
        GaugeType::Class,
        GaugeType::ExClass,
        GaugeType::ExHardClass,
    ];
    for gauge_type in death_types {
        assert_eq!(definition_for_rule_mode(gauge_type, RuleMode::Dx).death, 2.0, "{gauge_type:?}");

        let mut state = GaugeState::new_with_property_and_rule_mode(
            gauge_type,
            160.0,
            1000,
            GaugeProperty::SevenKeys,
            RuleMode::Dx,
        );
        let gauge = state
            .gauges
            .iter_mut()
            .find(|gauge| gauge.definition.gauge_type == gauge_type)
            .unwrap();
        gauge.value = 3.0;
        gauge.apply_mine(0.9);
        assert!((gauge.value - 2.1).abs() < 0.000_1, "{gauge_type:?}");
        gauge.apply_mine(0.2);
        assert_eq!(gauge.value, 0.0, "{gauge_type:?}");
    }
    for gauge_type in [GaugeType::AssistEasy, GaugeType::Easy, GaugeType::Normal] {
        assert_eq!(definition_for_rule_mode(gauge_type, RuleMode::Dx).death, 0.0, "{gauge_type:?}");
    }

    // 判定によるダメージでも 2% 未満で閉店する。
    let mut state = GaugeState::new_with_property_and_rule_mode(
        GaugeType::ExHard,
        160.0,
        1000,
        GaugeProperty::SevenKeys,
        RuleMode::Dx,
    );
    let exhard = state
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::ExHard)
        .unwrap();
    exhard.value = 11.5;
    exhard.apply(GaugeJudgeIndex::Bd, 1.0);
    assert!((exhard.value - 2.5).abs() < 0.000_1);
    exhard.value = 10.5;
    exhard.apply(GaugeJudgeIndex::Bd, 1.0);
    assert_eq!(exhard.value, 0.0);
}

#[test]
fn dx_9key_pop_gauges_keep_zero_death_border() {
    for gauge_type in [
        GaugeType::AssistEasy,
        GaugeType::Easy,
        GaugeType::Normal,
        GaugeType::Hard,
        GaugeType::ExHard,
        GaugeType::Hazard,
        GaugeType::Class,
        GaugeType::ExClass,
        GaugeType::ExHardClass,
    ] {
        let definition =
            definition_for_rule_mode_and_keymode(gauge_type, RuleMode::Dx, RuleKeyMode::K9);
        assert_eq!(definition.death, 0.0, "{gauge_type:?}");
    }
}

#[test]
fn dx_9key_gauge_definitions_match_endless_dream_pop_mode() {
    let assist =
        definition_for_rule_mode_and_keymode(GaugeType::AssistEasy, RuleMode::Dx, RuleKeyMode::K9);
    assert_eq!(assist.modifier, GaugeModifier::Pop);
    assert_eq!((assist.min, assist.max, assist.init, assist.border), (2.0, 120.0, 30.0, 65.0));
    assert_eq!(assist.values, [1.2, 1.2, 0.6, -0.937, -2.929, -2.929]);

    let easy = definition_for_rule_mode_and_keymode(GaugeType::Easy, RuleMode::Dx, RuleKeyMode::K9);
    assert_eq!((easy.min, easy.max, easy.init, easy.border), (2.0, 120.0, 30.0, 85.0));
    assert_eq!(easy.values, [1.2, 1.2, 0.6, -0.937, -2.929, -2.929]);

    let normal =
        definition_for_rule_mode_and_keymode(GaugeType::Normal, RuleMode::Dx, RuleKeyMode::K9);
    assert_eq!(normal.modifier, GaugeModifier::Pop);
    assert_eq!((normal.min, normal.max, normal.init, normal.border), (2.0, 120.0, 30.0, 85.0));
    assert_eq!(normal.values, [1.2, 1.2, 0.6, -1.992, -5.976, -5.976]);

    let hard = definition_for_rule_mode_and_keymode(GaugeType::Hard, RuleMode::Dx, RuleKeyMode::K9);
    assert_eq!(hard.modifier, GaugeModifier::Pop);
    assert_eq!(hard.values, [1.2, 1.2, 0.6, -3.984, -11.952, -11.952]);

    let exhard =
        definition_for_rule_mode_and_keymode(GaugeType::ExHard, RuleMode::Dx, RuleKeyMode::K9);
    assert_eq!(exhard.values, [1.2, 1.2, 0.6, -7.968, -23.906, -23.906]);

    let hazard =
        definition_for_rule_mode_and_keymode(GaugeType::Hazard, RuleMode::Dx, RuleKeyMode::K9);
    assert_eq!((hazard.min, hazard.max, hazard.init, hazard.border), (0.0, 100.0, 100.0, 0.0));
    assert_eq!(hazard.values, [0.15, 0.06, 0.0, -100.0, -100.0, -100.0]);

    let class =
        definition_for_rule_mode_and_keymode(GaugeType::Class, RuleMode::Dx, RuleKeyMode::K9);
    assert_eq!(class.values, [0.15, 0.15, 0.06, -1.5, -3.0, -3.0]);
    assert_eq!(class.guts, DX_HARD_GUTS);

    let exclass =
        definition_for_rule_mode_and_keymode(GaugeType::ExClass, RuleMode::Dx, RuleKeyMode::K9);
    assert_eq!(exclass.values, [0.15, 0.15, 0.03, -3.0, -6.0, -6.0]);
    let exhard_class =
        definition_for_rule_mode_and_keymode(GaugeType::ExHardClass, RuleMode::Dx, RuleKeyMode::K9);
    assert_eq!(exhard_class.values, [0.15, 0.15, 0.0, -5.0, -10.0, -10.0]);

    let k7_with_pms_override = gauge_definitions_for_rule_mode_and_keymode(
        GaugeProperty::Pms,
        RuleMode::Dx,
        RuleKeyMode::K7,
    )
    .into_iter()
    .find(|definition| definition.gauge_type == GaugeType::Normal)
    .unwrap();
    assert_eq!(k7_with_pms_override.modifier, GaugeModifier::Iidx);
    assert_eq!(k7_with_pms_override.init, 22.0);
}

#[test]
fn dx_9key_damage_preserves_clear_border_and_floor() {
    for (gauge_type, bad, poor, border) in [
        (GaugeType::AssistEasy, 0.937, 2.929, 65.0),
        (GaugeType::Easy, 0.937, 2.929, 85.0),
        (GaugeType::Normal, 1.992, 5.976, 85.0),
        (GaugeType::Hard, 3.984, 11.952, 85.0),
        (GaugeType::ExHard, 7.968, 23.906, 85.0),
    ] {
        // Damage is independent of chart TOTAL and the dense-chart GOOD boost.
        for (total, total_notes) in [(160.0, 1), (999.0, 1536), (999.0, 1537)] {
            let mut gauge = GaugeState::new_with_property_and_rule_mode_and_keymode(
                gauge_type,
                total,
                total_notes,
                GaugeProperty::Pms,
                RuleMode::Dx,
                RuleKeyMode::K9,
            );
            for (judge, damage) in
                [(Judge::Bad, bad), (Judge::Poor, poor), (Judge::EmptyPoor, poor)]
            {
                gauge.set_initial_value(120.0);
                gauge.apply_judge(judge, 1.0);
                assert!((gauge.current().value - (120.0 - damage)).abs() < 0.000_1);

                for margin in [-0.01, 0.0, 0.01] {
                    gauge.set_initial_value(border + damage + margin);
                    gauge.apply_judge(judge, 1.0);
                    assert!((gauge.current().value - (border + margin)).abs() < 0.000_1);
                    assert_eq!(gauge.current().is_qualified(), margin >= 0.0);
                }

                gauge.set_initial_value(2.0 + damage + 0.01);
                gauge.apply_judge(judge, 1.0);
                assert!((gauge.current().value - 2.01).abs() < 0.000_1);
                assert!(!gauge.current_closes_play_on_zero());
                gauge.apply_judge(judge, 1.0);
                assert_eq!(gauge.current().value, 2.0);
                assert_eq!(
                    gauge.current_closes_play_on_zero(),
                    matches!(gauge_type, GaugeType::Hard | GaugeType::ExHard)
                );
                assert!(!gauge.current().is_qualified());
            }

            gauge.set_initial_value(30.0);
            gauge.apply_hcn_drain();
            assert!((gauge.current().value - (30.0 - bad * 0.5)).abs() < 0.000_1);
        }
    }
}

#[test]
fn dx_9key_pop_recovery_uses_note_count_formula_and_dense_good_boost() {
    assert_eq!(pop_total_value(0), 0.0);
    assert_eq!(pop_total_value(3072), 300.0);
    assert_eq!(pop_total_value(3073), 298.0);

    let normal =
        definition_for_rule_mode_and_keymode(GaugeType::Normal, RuleMode::Dx, RuleKeyMode::K9);
    let below = compile_gauge_definition(&normal, 999.0, 1536);
    let dense = compile_gauge_definition(&normal, 999.0, 1537);
    assert!((below.values[GaugeJudgeIndex::Pg as usize] - 0.234_375).abs() < 0.000_001);
    assert!((below.values[GaugeJudgeIndex::Gd as usize] - 0.117_187_5).abs() < 0.000_001);
    assert!((dense.values[GaugeJudgeIndex::Pg as usize] - 0.117_187_5).abs() < 0.000_001);
    assert!((dense.values[GaugeJudgeIndex::Gd as usize] - 0.117_187_5).abs() < 0.000_001);

    let empty = compile_gauge_definition(&normal, 999.0, 0);
    assert_eq!(empty.values[GaugeJudgeIndex::Pg as usize], 0.0);
    assert_eq!(empty.values[GaugeJudgeIndex::Bd as usize], -1.992);
}

#[test]
fn hcn_gauge_updates_use_beatoraja_great_and_bad_half_rate() {
    let mut gauge = GaugeState::new(GaugeType::Normal, 160.0, 1000);
    let start = gauge.current().value;

    // 1 tick = GREAT × 0.5 / BAD × 0.5 (beatoraja gauge.update(1|3, 0.5f))
    gauge.apply_hcn_hold();
    assert!((gauge.current().value - (start + 0.08)).abs() < f32::EPSILON);

    gauge.apply_hcn_drain();
    assert!((gauge.current().value - (start - 1.42)).abs() < 0.000_1);
}

#[test]
fn set_initial_value_carries_over_class_gauge() {
    let mut gauge = GaugeState::new(GaugeType::Class, 160.0, 1000);
    gauge.set_initial_value(45.0);
    assert_eq!(gauge.current().value, 45.0);
    assert!(gauge.current().is_qualified());
}

#[test]
fn set_initial_values_carries_auto_shift_gauges_independently() {
    let mut gauge = GaugeState::new_with_auto_shift(
        GaugeType::ExHardClass,
        GaugeAutoShiftMode::BestClear,
        160.0,
        1000,
    );

    gauge.set_initial_values(&[
        GaugeCarryValue { gauge_type: GaugeType::ExHardClass, value: 0.0, legacy_hp: None },
        GaugeCarryValue { gauge_type: GaugeType::ExClass, value: 72.0, legacy_hp: None },
        GaugeCarryValue { gauge_type: GaugeType::Class, value: 91.0, legacy_hp: None },
    ]);

    assert_eq!(gauge.gauge(GaugeType::ExHardClass).map(|gauge| gauge.value), Some(0.0));
    assert_eq!(gauge.gauge(GaugeType::ExClass).map(|gauge| gauge.value), Some(72.0));
    assert_eq!(gauge.gauge(GaugeType::Class).map(|gauge| gauge.value), Some(91.0));
    assert_eq!(gauge.selected, GaugeType::ExClass);
}

#[test]
fn select_to_under_result_does_not_exceed_original_gauge() {
    let mut gauge = GaugeState::new_with_auto_shift(
        GaugeType::Hard,
        GaugeAutoShiftMode::SelectToUnder,
        160.0,
        1000,
    );
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::ExHard)
        .unwrap()
        .value = 100.0;
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::Hard)
        .unwrap()
        .value = 90.0;

    let result_gauge = gauge.result_gauge();

    assert_eq!(result_gauge.definition.gauge_type, GaugeType::Hard);
}

#[test]
fn best_clear_uses_course_gauge_order_for_class_gauges() {
    let mut gauge = GaugeState::new_with_auto_shift(
        GaugeType::ExHardClass,
        GaugeAutoShiftMode::BestClear,
        160.0,
        1000,
    );
    assert_eq!(gauge.selected, GaugeType::ExHardClass);
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::ExHardClass)
        .unwrap()
        .value = 0.0;
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::ExClass)
        .unwrap()
        .value = 100.0;

    gauge.apply_judge(Judge::PGreat, 0.0);

    assert_eq!(gauge.selected, GaugeType::ExClass);
    assert_eq!(gauge.result_gauge().definition.gauge_type, GaugeType::ExClass);
}

#[test]
fn select_to_under_result_does_not_exceed_original_course_gauge() {
    let mut gauge = GaugeState::new_with_auto_shift(
        GaugeType::ExClass,
        GaugeAutoShiftMode::SelectToUnder,
        160.0,
        1000,
    );
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::ExHardClass)
        .unwrap()
        .value = 100.0;
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::ExClass)
        .unwrap()
        .value = 90.0;

    let result_gauge = gauge.result_gauge();

    assert_eq!(result_gauge.definition.gauge_type, GaugeType::ExClass);
}

#[test]
fn auto_shift_respects_bottom_shiftable_gauge() {
    let mut gauge = GaugeState::new_with_auto_shift(
        GaugeType::ExHard,
        GaugeAutoShiftMode::BestClear,
        160.0,
        1000,
    );
    gauge.set_bottom_shiftable_gauge(GaugeType::Normal);
    for gauge in &mut gauge.gauges {
        gauge.value = 0.0;
    }
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::Easy)
        .unwrap()
        .value = 100.0;

    gauge.apply_judge(Judge::Poor, 1.0);

    assert_eq!(gauge.selected, GaugeType::Normal);
}

#[test]
fn auto_shift_result_respects_bottom_shiftable_gauge() {
    let mut gauge = GaugeState::new_with_auto_shift(
        GaugeType::ExHard,
        GaugeAutoShiftMode::BestClear,
        160.0,
        1000,
    );
    gauge.set_bottom_shiftable_gauge(GaugeType::Normal);
    for gauge in &mut gauge.gauges {
        gauge.value = 0.0;
    }
    gauge
        .gauges
        .iter_mut()
        .find(|gauge| gauge.definition.gauge_type == GaugeType::AssistEasy)
        .unwrap()
        .value = 100.0;
    gauge.selected = GaugeType::Normal;

    let result_gauge = gauge.result_gauge();

    assert_eq!(result_gauge.definition.gauge_type, GaugeType::Normal);
    assert!(!result_gauge.is_qualified());
}

#[test]
fn assist_easy_gauge_clears_with_light_assist_lamp_in_every_definition_table() {
    // beatoraja `ClearType.getClearTypeByGauge(ASSISTEASY)` は LightAssistEasy。
    // ゲージ選択だけで AssistEasy (実効Assist用のランプ) にはしない。
    let mut tables = Vec::new();
    for property in [
        GaugeProperty::FiveKeys,
        GaugeProperty::SevenKeys,
        GaugeProperty::Pms,
        GaugeProperty::Keyboard,
        GaugeProperty::Lr2,
    ] {
        tables.push((format!("{property:?}"), gauge_definitions_for(property)));
    }
    for rule_mode in [RuleMode::Beatoraja, RuleMode::Lr2Oraja, RuleMode::Dx] {
        for key_mode in [RuleKeyMode::K7, RuleKeyMode::K9] {
            tables.push((
                format!("{rule_mode:?}/{key_mode:?}"),
                gauge_definitions_for_rule_mode_and_keymode(
                    GaugeProperty::SevenKeys,
                    rule_mode,
                    key_mode,
                ),
            ));
        }
    }

    for (label, definitions) in tables {
        let clear_type_of = |gauge_type: GaugeType| {
            definitions
                .iter()
                .find(|definition| definition.gauge_type == gauge_type)
                .and_then(|definition| definition.clear_type)
        };
        assert_eq!(
            clear_type_of(GaugeType::AssistEasy),
            Some(ClearType::LightAssistEasy),
            "{label}"
        );
        assert_eq!(clear_type_of(GaugeType::Easy), Some(ClearType::Easy), "{label}");
        assert_eq!(clear_type_of(GaugeType::Normal), Some(ClearType::Normal), "{label}");
        assert_eq!(clear_type_of(GaugeType::Hard), Some(ClearType::Hard), "{label}");
        assert_eq!(clear_type_of(GaugeType::ExHard), Some(ClearType::ExHard), "{label}");
        assert!(
            definitions
                .iter()
                .all(|definition| definition.clear_type != Some(ClearType::AssistEasy)),
            "{label}"
        );
    }
}

/// OpenLR2 DEATH (`judge_damage[2]`): no recovery, -100 on BAD / POOR and no
/// damage on EMPTY POOR. LR2oraja's HAZARD keeps its own values.
#[test]
fn legacy_hazard_matches_openlr2_death_gauge() {
    let legacy = definition_for_rule_mode(GaugeType::Hazard, RuleMode::Lr2);
    assert_eq!(legacy.values, [0.0, 0.0, 0.0, -100.0, -100.0, 0.0]);
    let lr2oraja = definition_for_rule_mode(GaugeType::Hazard, RuleMode::Lr2Oraja);
    assert_eq!(lr2oraja.values, [0.15, 0.06, 0.0, -100.0, -100.0, -10.0]);

    let normal = definition_for_rule_mode(GaugeType::Normal, RuleMode::Lr2);
    assert_eq!(normal.values, [1.0, 1.0, 0.5, -4.0, -6.0, -2.0]);
}

fn legacy_gauge(gauge_type: GaugeType, total: f64, notes: u32) -> GaugeState {
    GaugeState::new_with_property_and_rule_mode(
        gauge_type,
        total,
        notes,
        GaugeProperty::Lr2,
        RuleMode::Lr2,
    )
}

fn legacy_hp(gauge: &GaugeState, gauge_type: GaugeType) -> f64 {
    gauge.gauge(gauge_type).and_then(|g| g.legacy_hp).expect("legacy gauge")
}

/// LR2_bmsload.cpp: `total / (float)notes` is a float division stored as a
/// double, and the HARD damage factor uses `int recover`.
#[test]
fn legacy_damage_table_keeps_lr2_c_types() {
    let groove = legacy_gauge_rule(GaugeType::Normal, 480.0, 619).unwrap();
    assert_eq!(groove.damage[5], f64::from(480.0_f32 / 619.0_f32));
    assert_eq!(groove.damage[3], f64::from(480.0_f32 / 1238.0_f32));
    assert_eq!(groove.damage[..3], [-2.0, -6.0, -4.0]);
    let easy = legacy_gauge_rule(GaugeType::Easy, 480.0, 619).unwrap();
    assert_eq!(easy.damage[5], f64::from(480.0_f32 / 619.0_f32) * 1.2);
    assert_eq!(easy.damage[1], -4.800000000000001);
    // 300 notes: notebase 3 - 50/250 = 2.8; TOTAL 200: recover = 7.
    let hard = legacy_gauge_rule(GaugeType::Hard, 200.0, 300).unwrap();
    let dmg = (2.8_f64 * 10.0).max(100.0 / 7.0) / 10.0;
    assert_eq!(hard.damage[..3], [dmg * -2.0, dmg * -10.0, dmg * -6.0]);
    assert_eq!(hard.damage[3..], [0.05, 0.1, 0.1]);
    let death = legacy_gauge_rule(GaugeType::Hazard, 200.0, 300).unwrap();
    assert_eq!(death.damage, [0.0, -100.0, -100.0, 0.0, 0.0, 0.0]);
}

#[test]
fn legacy_total_is_lr2_int_with_its_default() {
    assert_eq!(gauge_total_for_chart_and_rule_mode(Some(160.9), 500, RuleMode::Lr2), 160.0);
    // Below 1 is replaced: 1000 notes -> (400 / 5 + 360) * 0.8 = 352, truncated.
    assert_eq!(gauge_total_for_chart_and_rule_mode(Some(0.5), 1000, RuleMode::Lr2), 352.0);
    assert_eq!(openlr2_default_gauge_total(500), 256.0);
    assert_eq!(openlr2_default_gauge_total(100), 176.0);
}

/// The 0.6 scale uses the even-floored HP: 32.0000001 is 32 (full damage),
/// 31.9999 is 30 (scaled). f32 rounding used to put these on the wrong side.
#[test]
fn legacy_hard_scale_uses_the_even_floored_double_hp() {
    let mut gauge = legacy_gauge(GaugeType::Hard, 200.0, 2000);
    let dmg = legacy_gauge_rule(GaugeType::Hard, 200.0, 2000).unwrap().damage[1];
    let hard =
        gauge.gauges.iter_mut().find(|g| g.definition.gauge_type == GaugeType::Hard).unwrap();
    hard.legacy_hp = Some(32.000000000000625);
    hard.apply(GaugeJudgeIndex::Pr, 1.0);
    assert_eq!(hard.legacy_hp, Some(32.000000000000625 + dmg));
    hard.legacy_hp = Some(31.9999);
    hard.apply(GaugeJudgeIndex::Pr, 1.0);
    assert_eq!(hard.legacy_hp, Some(31.9999 + dmg * 0.6));
}

/// HP in (0, 2) is shown as 0 and closes play; the next judgement locks it to
/// 0 even if it would recover (`if (hp <= 0) HP = 0`).
#[test]
fn legacy_hard_below_two_closes_and_locks_on_the_next_judgement() {
    let mut gauge = legacy_gauge(GaugeType::Hard, 200.0, 2000);
    let hard =
        gauge.gauges.iter_mut().find(|g| g.definition.gauge_type == GaugeType::Hard).unwrap();
    // EMPTY POOR: 3 - 2 * 1.4 * 0.6 (dmg 1.4 for TOTAL 200, 2000 notes).
    hard.legacy_hp = Some(3.0);
    hard.apply(GaugeJudgeIndex::Epr, 1.0);
    let hp = hard.legacy_hp.unwrap();
    assert!(hp > 0.0 && hp < 2.0, "{hp}");
    assert_eq!(hard.value, 0.0);
    hard.apply(GaugeJudgeIndex::Pg, 1.0);
    assert_eq!(hard.legacy_hp, Some(0.0));
    assert!(gauge.current_closes_play_on_zero());
}

#[test]
fn legacy_groove_floor_and_mine_then_pgreat_order() {
    let mut gauge = legacy_gauge(GaugeType::Normal, 480.0, 619);
    let pg = legacy_gauge_rule(GaugeType::Normal, 480.0, 619).unwrap().damage[5];
    gauge.apply_mine(11.0);
    assert_eq!(legacy_hp(&gauge, GaugeType::Normal), 9.0);
    gauge.apply_mine(11.0);
    assert_eq!(legacy_hp(&gauge, GaugeType::Normal), 2.0);
    gauge.apply_judge(Judge::PGreat, 1.0);
    assert_eq!(legacy_hp(&gauge, GaugeType::Normal), 2.0 + pg);
    // GROOVE is not a closing gauge.
    assert!(!gauge.current_closes_play_on_zero());
}

#[test]
fn legacy_clear_border_uses_the_double_hp() {
    let mut gauge = legacy_gauge(GaugeType::Normal, 480.0, 619);
    let groove =
        gauge.gauges.iter_mut().find(|g| g.definition.gauge_type == GaugeType::Normal).unwrap();
    groove.legacy_hp = Some(79.999999999);
    groove.value = 79.999999999_f64 as f32;
    assert_eq!(groove.value, 80.0);
    assert!(!groove.is_qualified());
}

/// A POTION recovery reaches LR2's exact HP, so the next judgement keeps it.
#[test]
fn legacy_potion_recovery_survives_the_next_judgement() {
    let mut gauge = legacy_gauge(GaugeType::Normal, 400.0, 1_000);
    gauge.set_initial_value(20.0);
    gauge.apply_potion(10.0);
    assert_eq!(legacy_hp(&gauge, GaugeType::Normal), 30.0);
    gauge.apply_judge(Judge::PGreat, 1.0);
    let hp = legacy_hp(&gauge, GaugeType::Normal);
    assert!((hp - 30.4).abs() < 1e-6, "{hp}");
    assert_eq!(gauge.current().value, hp as f32);
}

/// The HARD damage factor uses `int recover = (int)((TOTAL - 80) * 0.125 / 2)`, raised to 1.
/// It is 1 up to TOTAL 111 and 2 from 112, so small TOTALs play alike.
#[test]
fn legacy_hard_damage_changes_where_lr2_int_recover_changes() {
    let damage = |total| legacy_gauge_rule(GaugeType::Hard, total, 300).unwrap().damage;
    assert_eq!(damage(1.0), damage(95.0));
    assert_eq!(damage(95.0), damage(96.0));
    assert_eq!(damage(96.0), damage(111.0));
    assert_eq!(damage(111.0)[..3], [-20.0, -100.0, -60.0]);
    assert_eq!(damage(112.0)[..3], [-10.0, -50.0, -30.0]);
}

/// The boundaries of OpenLR2's default TOTAL, with the values the oracle's GROOVE table gives.
#[test]
fn legacy_default_total_at_its_note_count_boundaries() {
    for (notes, total) in [
        (1, 160.0),
        (2, 160.0),
        (399, 223.0),
        (400, 224.0),
        (401, 224.0),
        (599, 287.0),
        (600, 288.0),
        (601, 288.0),
        (2000, 512.0),
    ] {
        assert_eq!(openlr2_default_gauge_total(notes), total, "{notes}");
    }
}

/// With the LR2 rule, the result of BEST CLEAR is the highest gauge OpenLR2 would take with GAS
/// (`GetBestClearedGauge`: DEATH, HARD, then GROOVE and EASY at 80%), or ExHard above HARD, which
/// is sent as HARD. SELECT TO UNDER and a raised bottom gauge never give a higher one, and a
/// qualified ExHard always comes with a qualified HARD.
#[test]
fn legacy_auto_shift_results_never_exceed_openlr2_gas() {
    // 4 DEATH, 3 HARD (and ExHard), 2 GROOVE, 1 EASY, 0 not an OpenLR2 lamp.
    fn rank(gauge: &SingleGaugeState) -> u8 {
        if !gauge.is_qualified() {
            return 0;
        }
        match gauge.definition.gauge_type {
            GaugeType::Hazard => 4,
            GaugeType::Hard | GaugeType::ExHard => 3,
            GaugeType::Normal => 2,
            GaugeType::Easy => 1,
            _ => 0,
        }
    }
    fn openlr2_rank(gauge: &GaugeState) -> u8 {
        let hp = |gauge_type| legacy_hp(gauge, gauge_type);
        match () {
            _ if hp(GaugeType::Hazard) >= 2.0 => 4,
            _ if hp(GaugeType::Hard) >= 2.0 => 3,
            _ if hp(GaugeType::Normal) >= 80.0 => 2,
            _ if hp(GaugeType::Easy) >= 80.0 => 1,
            _ => 0,
        }
    }
    let mut state = 1_u64;
    let mut random = move |limit: u64| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (state >> 33) % limit
    };
    let starts = [GaugeType::Hazard, GaugeType::ExHard, GaugeType::Hard, GaugeType::Normal];
    for _ in 0..400 {
        let selected = starts[random(starts.len() as u64) as usize];
        let notes = 20 + random(600) as u32;
        let total = f64::from(100 + random(500) as u32);
        let new = |mode, bottom| {
            let mut gauge = GaugeState::new_with_auto_shift_property_and_rule_mode(
                selected,
                mode,
                total,
                notes,
                GaugeProperty::Lr2,
                RuleMode::Lr2,
            );
            gauge.set_bottom_shiftable_gauge(bottom);
            gauge
        };
        let mut gauges = [
            new(GaugeAutoShiftMode::BestClear, GaugeType::AssistEasy),
            new(GaugeAutoShiftMode::SelectToUnder, GaugeType::AssistEasy),
            new(GaugeAutoShiftMode::BestClear, GaugeType::Easy),
            new(GaugeAutoShiftMode::BestClear, GaugeType::Normal),
        ];
        // Most judgements are good ones, so that some plays clear.
        let misses = 1 + random(40);
        for _ in 0..notes {
            let roll = random(100);
            let judge = match () {
                _ if roll >= misses => [Judge::PGreat, Judge::Great][random(2) as usize],
                _ => [Judge::Good, Judge::Bad, Judge::Poor, Judge::EmptyPoor][random(4) as usize],
            };
            let mine = random(200) == 0;
            for gauge in &mut gauges {
                gauge.apply_judge(judge, 1.0);
                if mine {
                    gauge.apply_mine(2.0);
                }
            }
            let qualified = |gauge_type| gauges[0].gauge(gauge_type).unwrap().is_qualified();
            assert!(!qualified(GaugeType::ExHard) || qualified(GaugeType::Hard));
        }
        let openlr2 = openlr2_rank(&gauges[0]);
        assert_eq!(rank(gauges[0].result_gauge()), openlr2, "{selected:?} {total} {notes}");
        for gauge in &gauges[1..] {
            assert!(rank(gauge.result_gauge()) <= openlr2, "{selected:?} {total} {notes}");
        }
    }
}

fn lr2_course(
    gauge_type: GaugeType,
    course: LegacyCourseType,
    total: f64,
    notes: u32,
    mode: GaugeAutoShiftMode,
) -> GaugeState {
    GaugeState::for_play(
        gauge_type,
        mode,
        total,
        notes,
        GaugeRules {
            property: GaugeProperty::Lr2,
            rule_mode: RuleMode::Lr2,
            key_mode: RuleKeyMode::K7,
            legacy_beatoraja_gauge: false,
            assist_easy_equal_damage: false,
            legacy_course: Some(course),
        },
    )
}

fn set_hp(gauge: &mut GaugeState, gauge_type: GaugeType, hp: f64) {
    gauge.set_initial_values(&[GaugeCarryValue {
        gauge_type,
        value: hp as f32,
        legacy_hp: Some(hp),
    }]);
}

const GRADE: LegacyCourseType = LegacyCourseType::Grade;
const OTHER: LegacyCourseType = LegacyCourseType::Other;

#[test]
fn legacy_course_damage_tables_match_openlr2() {
    let death = [0.0, -100.0, -100.0, 0.0, 0.0, 0.0];
    let cases = [
        (200.0, 300, (2.8_f64 * 10.0).max(100.0 / 7.0) / 10.0),
        (300.0, 1200, 1.0),
        (160.0, 2000, 2.0),
        (480.0, 619, (2.0_f64 - 119.0 / 500.0) * 10.0 / 10.0),
    ];
    for (total, notes, dmg) in cases {
        let hard = |good| [dmg * -2.0, dmg * -10.0, dmg * -6.0, good, 0.1, 0.1];
        let grade = [-2.0, -3.0, -2.0, 0.04, 0.1, 0.1];
        assert_eq!(
            legacy_course_judge_damage(GRADE, total, notes),
            [grade, hard(0.04), death, grade]
        );
        assert_eq!(
            legacy_course_judge_damage(OTHER, total, notes),
            [
                [-1.5, -2.0, -1.5, 0.04, 0.1, 0.1],
                hard(0.05),
                death,
                [-1.2, -1.6, -1.2, 0.048, 0.12, 0.12],
            ]
        );
    }
    let hard = legacy_course_gauge_rule(GaugeType::Hard, GRADE, 200.0, 300).unwrap();
    assert_eq!(hard.damage[..3], [-5.6, -28.0, -16.799999999999997]);
    assert_eq!(legacy_course_judge_damage(GRADE, 300.0, 0), [[0.0; 6]; 4]);
    // A single song without notes still has no table.
    assert_eq!(legacy_judge_damage(300.0, 0), None);
    assert_eq!(legacy_course_gauge_rule(GaugeType::Class, GRADE, 300.0, 100), None);
}

#[test]
fn legacy_course_starts_every_gauge_at_100() {
    for (course, expected) in [
        (GRADE, &[GaugeType::Normal, GaugeType::Hard, GaugeType::Hazard][..]),
        (OTHER, &[GaugeType::Easy, GaugeType::Normal, GaugeType::Hard, GaugeType::Hazard][..]),
    ] {
        let gauge = lr2_course(GaugeType::Normal, course, 300.0, 500, GaugeAutoShiftMode::Off);
        let types: Vec<_> = gauge.gauges.iter().map(|g| g.definition.gauge_type).collect();
        assert_eq!(types, expected);
        assert!(gauge.gauges.iter().all(|g| g.legacy_hp == Some(100.0) && g.value == 100.0));
    }
}

#[test]
fn legacy_course_groove_good_is_0_04() {
    let mut gauge = lr2_course(GaugeType::Normal, GRADE, 300.0, 500, GaugeAutoShiftMode::Off);
    set_hp(&mut gauge, GaugeType::Normal, 50.0);
    let mut expected = 50.0_f64;
    for _ in 0..100 {
        gauge.apply_judge(Judge::Good, 1.0);
        expected += 0.04;
    }
    assert_eq!(expected, 53.999999999999915);
    assert_eq!(legacy_hp(&gauge, GaugeType::Normal), expected);
}

#[test]
fn legacy_course_guts_apply_to_groove_and_easy() {
    let mut grade = lr2_course(GaugeType::Normal, GRADE, 300.0, 500, GaugeAutoShiftMode::Off);
    set_hp(&mut grade, GaugeType::Normal, 31.9);
    grade.apply_judge(Judge::Bad, 1.0);
    assert_eq!(legacy_hp(&grade, GaugeType::Normal), 31.9 + -2.0 * 0.6);
    set_hp(&mut grade, GaugeType::Normal, 32.0);
    grade.apply_judge(Judge::Bad, 1.0);
    assert_eq!(legacy_hp(&grade, GaugeType::Normal), 30.0);

    let mut other = lr2_course(GaugeType::Easy, OTHER, 300.0, 500, GaugeAutoShiftMode::Off);
    set_hp(&mut other, GaugeType::Easy, 30.0);
    other.apply_judge(Judge::Poor, 1.0);
    assert_eq!(legacy_hp(&other, GaugeType::Easy), 30.0 + -1.6 * 0.6);

    let mut single = legacy_gauge(GaugeType::Normal, 300.0, 500);
    set_hp(&mut single, GaugeType::Normal, 31.9);
    single.apply_judge(Judge::Bad, 1.0);
    assert_eq!(legacy_hp(&single, GaugeType::Normal), 31.9 + -4.0);
}

#[test]
fn legacy_course_groove_has_no_floor_and_closes() {
    let mut gauge = lr2_course(GaugeType::Normal, GRADE, 300.0, 500, GaugeAutoShiftMode::Off);
    set_hp(&mut gauge, GaugeType::Normal, 3.0);
    gauge.apply_judge(Judge::Poor, 1.0);
    assert_eq!(legacy_hp(&gauge, GaugeType::Normal), 1.2000000000000002);
    assert_eq!(gauge.current().value, 0.0);
    assert!(gauge.current_closes_play_on_zero());
    gauge.apply_judge(Judge::PGreat, 1.0);
    assert_eq!(legacy_hp(&gauge, GaugeType::Normal), 0.0);

    let mut single = legacy_gauge(GaugeType::Normal, 300.0, 500);
    set_hp(&mut single, GaugeType::Normal, 3.0);
    single.apply_judge(Judge::Poor, 1.0);
    assert_eq!(legacy_hp(&single, GaugeType::Normal), 2.0);
    assert!(!single.current_closes_play_on_zero());
}

#[test]
fn legacy_course_mine_keeps_groove_at_two() {
    let mut gauge = lr2_course(GaugeType::Normal, GRADE, 300.0, 500, GaugeAutoShiftMode::Off);
    for (start, damage) in [(3.0, 5.0), (1.2, 1.0)] {
        set_hp(&mut gauge, GaugeType::Normal, start);
        gauge.apply_mine(damage);
        assert_eq!(legacy_hp(&gauge, GaugeType::Normal), 2.0);
        assert!(!gauge.current_closes_play_on_zero());
    }
    let mut hard = lr2_course(GaugeType::Hard, GRADE, 300.0, 500, GaugeAutoShiftMode::Off);
    set_hp(&mut hard, GaugeType::Hard, 3.0);
    hard.apply_mine(5.0);
    assert_eq!(legacy_hp(&hard, GaugeType::Hard), 0.0);
    assert!(hard.current_closes_play_on_zero());
}

#[test]
fn legacy_course_clear_border_is_two() {
    for (course, gauge_type, clear) in [
        (OTHER, GaugeType::Easy, ClearType::Easy),
        (GRADE, GaugeType::Normal, ClearType::Normal),
        (GRADE, GaugeType::Hard, ClearType::Hard),
    ] {
        let mut gauge = lr2_course(gauge_type, course, 300.0, 500, GaugeAutoShiftMode::Off);
        set_hp(&mut gauge, gauge_type, 2.0);
        assert!(gauge.current().is_qualified(), "{gauge_type:?}");
        assert_eq!(gauge.current_clear_type(), Some(clear));
        set_hp(&mut gauge, gauge_type, 1.9999999999999998);
        assert!(!gauge.current().is_qualified(), "{gauge_type:?}");
    }
}

#[test]
fn legacy_course_carry_keeps_the_double_hp() {
    let mut first = lr2_course(GaugeType::Normal, GRADE, 200.0, 300, GaugeAutoShiftMode::Off);
    set_hp(&mut first, GaugeType::Normal, 50.0);
    for _ in 0..7 {
        first.apply_judge(Judge::Good, 1.0);
    }
    let carry = first.carry_values();
    let mut second = lr2_course(GaugeType::Normal, GRADE, 300.0, 1200, GaugeAutoShiftMode::Off);
    second.set_initial_values(&carry);
    for gauge in &first.gauges {
        let gauge_type = gauge.definition.gauge_type;
        assert_eq!(
            legacy_hp(&second, gauge_type).to_bits(),
            legacy_hp(&first, gauge_type).to_bits()
        );
    }
    assert_ne!(
        f64::from(second.current().value),
        legacy_hp(&second, GaugeType::Normal),
        "f32 could not have carried this value"
    );
    for (gauge, damage) in [(&mut first, 28.0), (&mut second, 10.0)] {
        let before = legacy_hp(gauge, GaugeType::Hard);
        gauge.apply_judge(Judge::Poor, 1.0);
        assert!((before - legacy_hp(gauge, GaugeType::Hard) - damage).abs() < 1e-9);
    }
}

#[test]
fn legacy_course_dead_gauge_stays_dead_after_carry() {
    let mut first = lr2_course(GaugeType::Normal, GRADE, 300.0, 500, GaugeAutoShiftMode::Off);
    set_hp(&mut first, GaugeType::Hard, 0.0);
    set_hp(&mut first, GaugeType::Normal, 50.0);
    let mut second = lr2_course(GaugeType::Normal, GRADE, 300.0, 500, GaugeAutoShiftMode::Off);
    second.set_initial_values(&first.carry_values());
    second.apply_judge(Judge::PGreat, 1.0);
    assert_eq!(legacy_hp(&second, GaugeType::Hard), 0.0);
    assert_eq!(legacy_hp(&second, GaugeType::Normal), 50.1);
}

#[test]
fn legacy_course_gauge_lifted_back_in_the_same_poll_has_no_death_point() {
    let at = GaugeDeathPoint { time: bmz_core::time::TimeUs(1_000), past_notes: 1 };
    for mode in [GaugeAutoShiftMode::Off, GaugeAutoShiftMode::Continue] {
        let mut gauge = lr2_course(GaugeType::Normal, OTHER, 300.0, 500, mode);
        set_hp(&mut gauge, GaugeType::Normal, 3.0);
        gauge.apply_judge_at(Judge::Poor, 1.0, Some(at));
        gauge.apply_mine_at(1.0, Some(at));
        gauge.latch_dead_course_gauges();
        assert_eq!(gauge.gauge(GaugeType::Normal).unwrap().death_point, None, "{mode:?}");

        gauge.apply_judge_at(Judge::Poor, 1.0, Some(at));
        gauge.latch_dead_course_gauges();
        assert_eq!(gauge.gauge(GaugeType::Normal).unwrap().death_point, Some(at), "{mode:?}");
    }
}

#[test]
fn legacy_course_auto_shift_latches_a_dead_gauge() {
    for mode in [GaugeAutoShiftMode::Continue, GaugeAutoShiftMode::BestClear] {
        let mut first = lr2_course(GaugeType::Normal, OTHER, 300.0, 500, mode);
        set_hp(&mut first, GaugeType::Normal, 3.0);
        first.apply_judge(Judge::Poor, 1.0);
        assert_eq!(first.gauge(GaugeType::Normal).unwrap().value, 0.0, "{mode:?}");
        // A later mine of the same poll lifts it back to 2, as in OpenLR2.
        first.apply_mine(1.0);
        first.latch_dead_course_gauges();
        assert_eq!(legacy_hp(&first, GaugeType::Normal), 2.0, "{mode:?}");

        first.apply_judge(Judge::Poor, 1.0);
        first.latch_dead_course_gauges();
        first.apply_mine(1.0);
        first.apply_potion(10.0);
        first.apply_judge(Judge::PGreat, 1.0);
        assert_eq!(legacy_hp(&first, GaugeType::Normal), 0.0, "{mode:?}");
        assert!(!first.gauge(GaugeType::Normal).unwrap().is_qualified());
        if mode == GaugeAutoShiftMode::BestClear {
            assert_ne!(first.result_gauge().definition.gauge_type, GaugeType::Normal);
        }

        let mut second = lr2_course(GaugeType::Normal, OTHER, 300.0, 500, mode);
        second.set_initial_values(&first.carry_values());
        second.apply_mine(1.0);
        second.latch_dead_course_gauges();
        assert_eq!(legacy_hp(&second, GaugeType::Normal), 0.0, "{mode:?}");
    }

    let mut off = lr2_course(GaugeType::Normal, OTHER, 300.0, 500, GaugeAutoShiftMode::Off);
    set_hp(&mut off, GaugeType::Normal, 3.0);
    off.apply_judge(Judge::Poor, 1.0);
    off.latch_dead_course_gauges();
    off.apply_mine(1.0);
    assert_eq!(legacy_hp(&off, GaugeType::Normal), 2.0);
}

#[test]
fn legacy_course_auto_shift_uses_course_gauges() {
    for (course, expected, bottom) in [
        (OTHER, &[GaugeType::Hazard, GaugeType::Hard, GaugeType::Normal, GaugeType::Easy][..], {
            GaugeType::Easy
        }),
        (GRADE, &[GaugeType::Hazard, GaugeType::Hard, GaugeType::Normal][..], GaugeType::Normal),
    ] {
        let mut gauge =
            lr2_course(GaugeType::Hard, course, 200.0, 300, GaugeAutoShiftMode::BestClear);
        assert_eq!(gauge.bottom_shiftable_gauge, bottom);
        gauge.set_bottom_shiftable_gauge(GaugeType::AssistEasy);
        assert_eq!(gauge.bottom_shiftable_gauge, bottom);
        let mut visited = vec![gauge.selected];
        for _ in 0..100 {
            gauge.apply_judge(Judge::Poor, 1.0);
            if visited.last() != Some(&gauge.selected) {
                visited.push(gauge.selected);
            }
        }
        assert_eq!(visited, expected);
        assert_eq!(gauge.result_gauge().definition.gauge_type, gauge.selected);
    }
    let mut hard_to_groove =
        lr2_course(GaugeType::Hard, GRADE, 200.0, 300, GaugeAutoShiftMode::HardToGroove);
    for _ in 0..5 {
        hard_to_groove.apply_judge(Judge::Poor, 1.0);
    }
    assert_eq!(hard_to_groove.selected, GaugeType::Normal);
}

#[test]
fn only_lr2_course_best_clear_keeps_its_floor_above_the_selected_gauge() {
    for (course, expected) in
        [(Some(LegacyCourseType::Other), GaugeType::Normal), (None, GaugeType::Easy)]
    {
        let rules = GaugeRules {
            property: GaugeProperty::default(),
            rule_mode: RuleMode::Lr2,
            key_mode: RuleKeyMode::K7,
            legacy_beatoraja_gauge: false,
            assist_easy_equal_damage: false,
            legacy_course: course,
        };
        let mut gauge =
            GaugeState::for_play(GaugeType::Easy, GaugeAutoShiftMode::BestClear, 200.0, 100, rules);
        gauge.set_bottom_shiftable_gauge(GaugeType::Normal);
        // Only EASY is above its border in either set of gauges.
        for single in &mut gauge.gauges {
            let value = if single.definition.gauge_type == GaugeType::Easy { 90.0 } else { 0.0 };
            single.value = value;
            if single.legacy_hp.is_some() {
                single.legacy_hp = Some(f64::from(value));
            }
        }
        gauge.auto_shift_if_needed();
        assert_eq!(gauge.selected, GaugeType::Normal);
        assert_eq!(gauge.result_gauge().definition.gauge_type, expected, "{course:?}");
    }
}

#[test]
fn legacy_course_stage_without_notes_keeps_the_exact_hp() {
    for course in [GRADE, OTHER] {
        for hp in [2.0, 2.000000001, 57.3] {
            let mut gauge =
                lr2_course(GaugeType::Normal, course, 300.0, 0, GaugeAutoShiftMode::Off);
            let carried: Vec<_> = gauge
                .carry_values()
                .into_iter()
                .map(|value| GaugeCarryValue { legacy_hp: Some(hp), value: hp as f32, ..value })
                .collect();
            gauge.set_initial_values(&carried);
            // Judgements don't move the gauge, as in OpenLR2.
            for judge in [Judge::EmptyPoor, Judge::Poor, Judge::PGreat] {
                gauge.apply_judge(judge, 1.0);
            }
            assert_eq!(gauge.carry_values(), carried, "{course:?} {hp}");
            // Mines do, and GROOVE stops at 2.
            gauge.apply_mine(100.0);
            assert_eq!(gauge.current().legacy_hp, Some(2.0), "{course:?} {hp}");
        }
    }
}
