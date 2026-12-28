use super::*;

/// 既定 `SevenKeys` プロパティのゲージ定義（後方互換）。
pub fn default_gauge_definitions() -> Vec<GaugeDefinition> {
    gauge_definitions_for(GaugeProperty::default())
}

/// 指定 `GaugeProperty` に対応するゲージ定義一式を返す。
/// beatoraja `GaugeProperty.java` の全ゲージ値をプロパティ別に引く。
pub fn gauge_definitions_for(property: GaugeProperty) -> Vec<GaugeDefinition> {
    gauge_definition_table(property, GaugeModifier::LimitIncrement).to_vec()
}

pub fn gauge_definitions_for_rule_mode(
    property: GaugeProperty,
    rule_mode: RuleMode,
) -> Vec<GaugeDefinition> {
    gauge_definitions_for_rule_mode_and_keymode(property, rule_mode, RuleKeyMode::K7)
}

pub fn gauge_definitions_for_rule_mode_and_keymode(
    property: GaugeProperty,
    rule_mode: RuleMode,
    key_mode: RuleKeyMode,
) -> Vec<GaugeDefinition> {
    GaugeRules {
        property,
        rule_mode,
        key_mode,
        legacy_beatoraja_gauge: false,
        assist_easy_equal_damage: false,
        legacy_course: None,
    }
    .definitions()
}

impl GaugeRules {
    pub(super) fn definitions(self) -> Vec<GaugeDefinition> {
        let mut definitions = match self.rule_mode {
            RuleMode::Beatoraja if !self.legacy_beatoraja_gauge => {
                gauge_definitions_for(self.property)
            }
            RuleMode::Lr2Oraja if self.property == GaugeProperty::Lr2 => {
                lr2oraja_gauge_definitions()
            }
            // LR2oraja with an explicit FiveKeys override retains its own damage scale.
            RuleMode::Beatoraja | RuleMode::Lr2Oraja => {
                gauge_definition_table(self.property, GaugeModifier::ModifyDamage).to_vec()
            }
            RuleMode::Lr2 => match self.legacy_course {
                Some(course) => legacy_course_gauge_definitions(course),
                None => legacy_gauge_definitions(),
            },
            RuleMode::Dx if self.key_mode == RuleKeyMode::K9 => {
                dx_pop_gauge_definition_table().to_vec()
            }
            RuleMode::Dx => dx_iidx_gauge_definitions(),
        };
        // Keep ASSIST EASY's own border, lamp, starting value and other
        // metadata. Only the judgment deltas follow EASY's property table.
        if self.rule_mode == RuleMode::Beatoraja && self.assist_easy_equal_damage {
            let easy =
                definitions.iter().find(|def| def.gauge_type == GaugeType::Easy).unwrap().values;
            definitions
                .iter_mut()
                .find(|def| def.gauge_type == GaugeType::AssistEasy)
                .unwrap()
                .values = easy;
        }
        definitions
    }
}

pub(super) fn lr2oraja_gauge_definitions() -> Vec<GaugeDefinition> {
    let mut definitions = gauge_definitions_for(GaugeProperty::Lr2);
    for definition in &mut definitions {
        match definition.gauge_type {
            GaugeType::Hard => {
                definition.guts = LR2_HARD_GUTS;
                definition.death = 2.0;
            }
            GaugeType::ExHard | GaugeType::Hazard | GaugeType::ExHardClass => {
                definition.death = 2.0;
            }
            GaugeType::Class | GaugeType::ExClass => {
                definition.guts = LR2_HARD_GUTS;
                definition.death = 2.0;
            }
            _ => {}
        }
    }
    definitions
}

/// LR2 のゲージ定義。GROOVE / HARD / EASY は OpenLR2 と同じ値の LR2oraja
/// 定義を使う。HAZARD は OpenLR2 の DEATH（`judge_damage[2]`）に合わせ、
/// PGREAT〜GOOD で回復せず、空POORでは減らない。
pub(super) fn legacy_gauge_definitions() -> Vec<GaugeDefinition> {
    let mut definitions = lr2oraja_gauge_definitions();
    for definition in &mut definitions {
        if definition.gauge_type == GaugeType::Hazard {
            definition.values = [0.0, 0.0, 0.0, -100.0, -100.0, 0.0];
        }
    }
    definitions
}

/// OpenLR2 のコースゲージ。コースで使うゲージ（段位は GROOVE / HARD / HAZARD、
/// その他は EASY を加えた4種）だけを返し、判定は `legacy_course_gauge_rule` が行う。
/// `values` はノーツ0で `legacy` が作れない譜面向けの保険。
fn legacy_course_gauge_definitions(course: LegacyCourseType) -> Vec<GaugeDefinition> {
    let grade = course == LegacyCourseType::Grade;
    let groove_bad = if grade { [-2.0, -3.0, -2.0] } else { [-1.5, -2.0, -1.5] };
    let hard_good = if grade { 0.04 } else { 0.05 };
    let hazard_clear = legacy_gauge_definitions()
        .iter()
        .find(|definition| definition.gauge_type == GaugeType::Hazard)
        .and_then(|definition| definition.clear_type);
    // `values` は PGREAT, GREAT, GOOD, BAD, POOR, EMPTY POOR の順。
    let build = |gauge_type, clear_type, border, values| GaugeDefinition {
        death: 2.0,
        ..def(gauge_type, clear_type, GaugeModifier::None, 0.0, 100.0, 100.0, border, values, &[])
    };
    let groove = [0.1, 0.1, 0.04, groove_bad[0], groove_bad[1], groove_bad[2]];
    let mut definitions = Vec::new();
    if !grade {
        definitions.push(build(
            GaugeType::Easy,
            Some(ClearType::Easy),
            2.0,
            [0.12, 0.12, 0.048, -1.2, -1.6, -1.2],
        ));
    }
    definitions.extend([
        build(GaugeType::Normal, Some(ClearType::Normal), 2.0, groove),
        build(
            GaugeType::Hard,
            Some(ClearType::Hard),
            0.0,
            [0.1, 0.1, hard_good, -6.0, -10.0, -2.0],
        ),
        build(GaugeType::Hazard, hazard_clear, 0.0, [0.0, 0.0, 0.0, -100.0, -100.0, 0.0]),
    ]);
    definitions
}

/// DX MODE（9K以外）の IIDX 用ゲージ定義。
/// LR2oraja Endless Dream (rian) 1.5.0 で、HARD / EXHARD / HAZARD と段位系は
/// 残量 2% 未満で 0%（閉店）になるよう death border が 2 に変更された。
pub(super) fn dx_iidx_gauge_definitions() -> Vec<GaugeDefinition> {
    let mut definitions = dx_gauge_definition_table().to_vec();
    for definition in &mut definitions {
        if matches!(
            definition.gauge_type,
            GaugeType::Hard
                | GaugeType::ExHard
                | GaugeType::Hazard
                | GaugeType::Class
                | GaugeType::ExClass
                | GaugeType::ExHardClass
        ) {
            definition.death = 2.0;
        }
    }
    definitions
}

/// beatoraja `GaugeProperty.java` の `GaugeElementProperty` 表。
fn gauge_definition_table(
    property: GaugeProperty,
    five_keys_exhard: GaugeModifier,
) -> [GaugeDefinition; 9] {
    match property {
        GaugeProperty::FiveKeys => [
            def(
                GaugeType::AssistEasy,
                Some(ClearType::LightAssistEasy),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                50.0,
                [1.0, 1.0, 0.5, -1.5, -3.0, -0.5],
                &[],
            ),
            def(
                GaugeType::Easy,
                Some(ClearType::Easy),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                75.0,
                [1.0, 1.0, 0.5, -1.5, -4.5, -1.0],
                &[],
            ),
            def(
                GaugeType::Normal,
                Some(ClearType::Normal),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                75.0,
                [1.0, 1.0, 0.5, -3.0, -6.0, -2.0],
                &[],
            ),
            def(
                GaugeType::Hard,
                Some(ClearType::Hard),
                GaugeModifier::LimitIncrement,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.0, 0.0, 0.0, -5.0, -10.0, -5.0],
                &[],
            ),
            def(
                GaugeType::ExHard,
                Some(ClearType::ExHard),
                five_keys_exhard,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.0, 0.0, 0.0, -10.0, -20.0, -10.0],
                &[],
            ),
            def(
                GaugeType::Hazard,
                None,
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.0, 0.0, 0.0, -100.0, -100.0, -100.0],
                &[],
            ),
            def(
                GaugeType::Class,
                Some(ClearType::Normal),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.01, 0.01, 0.0, -0.5, -1.0, -0.5],
                &[],
            ),
            def(
                GaugeType::ExClass,
                Some(ClearType::Hard),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.01, 0.01, 0.0, -1.0, -2.0, -1.0],
                &[],
            ),
            def(
                GaugeType::ExHardClass,
                Some(ClearType::ExHard),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.01, 0.01, 0.0, -2.5, -5.0, -2.5],
                &[],
            ),
        ],
        GaugeProperty::SevenKeys => [
            def(
                GaugeType::AssistEasy,
                Some(ClearType::LightAssistEasy),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                60.0,
                [1.0, 1.0, 0.5, -1.5, -3.0, -0.5],
                &[],
            ),
            def(
                GaugeType::Easy,
                Some(ClearType::Easy),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                80.0,
                [1.0, 1.0, 0.5, -1.5, -4.5, -1.0],
                &[],
            ),
            def(
                GaugeType::Normal,
                Some(ClearType::Normal),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                80.0,
                [1.0, 1.0, 0.5, -3.0, -6.0, -2.0],
                &[],
            ),
            def(
                GaugeType::Hard,
                Some(ClearType::Hard),
                GaugeModifier::LimitIncrement,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.12, 0.03, -5.0, -10.0, -5.0],
                HARD_GUTS,
            ),
            def(
                GaugeType::ExHard,
                Some(ClearType::ExHard),
                GaugeModifier::LimitIncrement,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.06, 0.0, -8.0, -16.0, -8.0],
                &[],
            ),
            def(
                GaugeType::Hazard,
                None,
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.06, 0.0, -100.0, -100.0, -10.0],
                &[],
            ),
            def(
                GaugeType::Class,
                Some(ClearType::Normal),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.12, 0.06, -1.5, -3.0, -1.5],
                CLASS_GUTS,
            ),
            def(
                GaugeType::ExClass,
                Some(ClearType::Hard),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.12, 0.03, -3.0, -6.0, -3.0],
                &[],
            ),
            def(
                GaugeType::ExHardClass,
                Some(ClearType::ExHard),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.06, 0.0, -5.0, -10.0, -5.0],
                &[],
            ),
        ],
        GaugeProperty::Pms => [
            def(
                GaugeType::AssistEasy,
                Some(ClearType::LightAssistEasy),
                GaugeModifier::Total,
                2.0,
                120.0,
                30.0,
                65.0,
                [1.0, 1.0, 0.5, -1.0, -2.0, -2.0],
                &[],
            ),
            def(
                GaugeType::Easy,
                Some(ClearType::Easy),
                GaugeModifier::Total,
                2.0,
                120.0,
                30.0,
                85.0,
                [1.0, 1.0, 0.5, -1.0, -3.0, -3.0],
                &[],
            ),
            def(
                GaugeType::Normal,
                Some(ClearType::Normal),
                GaugeModifier::Total,
                2.0,
                120.0,
                30.0,
                85.0,
                [1.0, 1.0, 0.5, -2.0, -6.0, -6.0],
                &[],
            ),
            def(
                GaugeType::Hard,
                Some(ClearType::Hard),
                GaugeModifier::LimitIncrement,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.12, 0.03, -5.0, -10.0, -10.0],
                HARD_GUTS,
            ),
            def(
                GaugeType::ExHard,
                Some(ClearType::ExHard),
                GaugeModifier::LimitIncrement,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.06, 0.0, -10.0, -15.0, -15.0],
                &[],
            ),
            def(
                GaugeType::Hazard,
                None,
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.06, 0.0, -100.0, -100.0, -100.0],
                &[],
            ),
            def(
                GaugeType::Class,
                Some(ClearType::Normal),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.12, 0.06, -1.5, -3.0, -3.0],
                CLASS_GUTS,
            ),
            def(
                GaugeType::ExClass,
                Some(ClearType::Hard),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.12, 0.03, -3.0, -6.0, -6.0],
                &[],
            ),
            def(
                GaugeType::ExHardClass,
                Some(ClearType::ExHard),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.06, 0.0, -5.0, -10.0, -10.0],
                &[],
            ),
        ],
        GaugeProperty::Keyboard => [
            def(
                GaugeType::AssistEasy,
                Some(ClearType::LightAssistEasy),
                GaugeModifier::Total,
                2.0,
                100.0,
                30.0,
                50.0,
                [1.0, 1.0, 0.5, -1.0, -2.0, -1.0],
                &[],
            ),
            def(
                GaugeType::Easy,
                Some(ClearType::Easy),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                70.0,
                [1.0, 1.0, 0.5, -1.0, -3.0, -1.0],
                &[],
            ),
            def(
                GaugeType::Normal,
                Some(ClearType::Normal),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                70.0,
                [1.0, 1.0, 0.5, -2.0, -4.0, -2.0],
                &[],
            ),
            def(
                GaugeType::Hard,
                Some(ClearType::Hard),
                GaugeModifier::LimitIncrement,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.2, 0.2, 0.1, -4.0, -8.0, -4.0],
                HARD_GUTS,
            ),
            def(
                GaugeType::ExHard,
                Some(ClearType::ExHard),
                GaugeModifier::LimitIncrement,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.2, 0.1, 0.0, -6.0, -12.0, -6.0],
                &[],
            ),
            def(
                GaugeType::Hazard,
                None,
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.2, 0.1, 0.0, -100.0, -100.0, -100.0],
                &[],
            ),
            def(
                GaugeType::Class,
                Some(ClearType::Normal),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.2, 0.2, 0.1, -1.5, -3.0, -1.5],
                CLASS_GUTS,
            ),
            def(
                GaugeType::ExClass,
                Some(ClearType::Hard),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.2, 0.2, 0.1, -3.0, -6.0, -3.0],
                &[],
            ),
            def(
                GaugeType::ExHardClass,
                Some(ClearType::ExHard),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.2, 0.1, 0.0, -5.0, -10.0, -5.0],
                &[],
            ),
        ],
        GaugeProperty::Lr2 => [
            def(
                GaugeType::AssistEasy,
                Some(ClearType::LightAssistEasy),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                60.0,
                [1.2, 1.2, 0.6, -3.2, -4.8, -1.6],
                &[],
            ),
            def(
                GaugeType::Easy,
                Some(ClearType::Easy),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                80.0,
                [1.2, 1.2, 0.6, -3.2, -4.8, -1.6],
                &[],
            ),
            def(
                GaugeType::Normal,
                Some(ClearType::Normal),
                GaugeModifier::Total,
                2.0,
                100.0,
                20.0,
                80.0,
                [1.0, 1.0, 0.5, -4.0, -6.0, -2.0],
                &[],
            ),
            def(
                GaugeType::Hard,
                Some(ClearType::Hard),
                GaugeModifier::ModifyDamage,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.1, 0.1, 0.05, -6.0, -10.0, -2.0],
                BEATORAJA_LR2_GUTS,
            ),
            def(
                GaugeType::ExHard,
                Some(ClearType::ExHard),
                GaugeModifier::ModifyDamage,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.1, 0.1, 0.05, -12.0, -20.0, -2.0],
                &[],
            ),
            def(
                GaugeType::Hazard,
                None,
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.15, 0.06, 0.0, -100.0, -100.0, -10.0],
                &[],
            ),
            def(
                GaugeType::Class,
                Some(ClearType::Normal),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.1, 0.1, 0.05, -2.0, -3.0, -2.0],
                BEATORAJA_LR2_GUTS,
            ),
            def(
                GaugeType::ExClass,
                Some(ClearType::Hard),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.1, 0.1, 0.05, -6.0, -10.0, -2.0],
                BEATORAJA_LR2_GUTS,
            ),
            def(
                GaugeType::ExHardClass,
                Some(ClearType::ExHard),
                GaugeModifier::None,
                0.0,
                100.0,
                100.0,
                0.0,
                [0.1, 0.1, 0.05, -12.0, -20.0, -2.0],
                &[],
            ),
        ],
    }
}
