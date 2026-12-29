use super::*;

#[test]
fn lr2_select_buttons_cycle_lr2_values_without_opening_settings() {
    use Lr2SelectButtonAction::*;
    for (button, action) in [
        (1, TogglePanel(1)),
        (2, TogglePanel(2)),
        (6, TogglePanel(6)),
        (7, TogglePanel(7)),
        (10, SkinEvent(10)),
        (11, KeyFilter),
        (12, Sort),
        (40, Gauge),
        (42, Arrange1P),
        (43, Arrange2P),
        (44, AutoScratch),
        (45, AutoScratch),
        (46, LaneCover),
        (50, LaneEffect),
        (51, LaneEffect),
        (54, DpFlip),
        (55, HsFix),
        (56, Battle),
        (57, SkinEvent(57)),
        (72, SkinEvent(72)),
        (74, SkinEvent(74)),
        (75, JudgeAutoAdjust),
        (77, Target),
        (80, SkinEvent(80)),
        (82, SkinEvent(82)),
        (355, SkinEvent(355)),
        (356, SkinEvent(356)),
        (93, DifficultyTab(2)),
    ] {
        assert_eq!(lr2_select_button_action(button), action, "button {button}");
    }
    // LR2 options without an identical BMZ setting are ignored instead of opening BMZ UI.
    // PITCH on/off (32) and type (33) stay unsupported; the amount is slider 26.
    for button in 20..=29 {
        assert_eq!(lr2_select_button_action(button), SkinEvent(button));
    }
    for button in [8, 18, 32, 33, 41, 58, 70, 71, 73, 76, 83, 90] {
        assert_eq!(lr2_select_button_action(button), Unsupported, "button {button}");
    }
}

#[test]
fn lr2_select_button_direction_follows_lr2_click_rules() {
    // Difficulty / key / sort filters always advance in LR2.
    for button in 10..=12 {
        assert_eq!(lr2_select_button_direction(button, -1), 1);
    }
    assert_eq!(lr2_select_button_direction(40, -1), -1);
    assert_eq!(lr2_select_button_direction(40, 1), 1);
    let lr2_gauge = bmz_render::skin::LR2_BUTTON_BASE + 40;
    assert!(select_skin_click_allowed(lr2_gauge, MouseButton::Left));
    assert!(!select_skin_click_allowed(lr2_gauge, MouseButton::Right));
    assert!(!select_skin_click_allowed(lr2_gauge, MouseButton::Middle));
    // beatoraja events keep right-click as the previous value.
    assert!(select_skin_click_allowed(40, MouseButton::Right));
}

#[test]
fn lr2_select_option_values_cycle_in_lr2_order() {
    let mut gauge = GaugeTypeConfig::Normal;
    let mut seen = Vec::new();
    for _ in 0..4 {
        gauge = cycle_lr2_value(LR2_GAUGES, gauge, 1);
        seen.push(gauge);
    }
    assert_eq!(
        seen,
        [
            GaugeTypeConfig::Hard,
            GaugeTypeConfig::Hazard,
            GaugeTypeConfig::Easy,
            GaugeTypeConfig::Normal
        ]
    );
    assert_eq!(cycle_lr2_value(LR2_GAUGES, GaugeTypeConfig::Normal, -1), GaugeTypeConfig::Easy);
    // BMZ-only values enter the LR2 list at its edge instead of opening settings.
    assert_eq!(cycle_lr2_value(LR2_GAUGES, GaugeTypeConfig::ExHard, 1), GaugeTypeConfig::Normal);
    assert_eq!(cycle_lr2_value(LR2_GAUGES, GaugeTypeConfig::ExHard, -1), GaugeTypeConfig::Easy);

    assert_eq!(cycle_lr2_value(LR2_ARRANGES, ArrangeOption::SRandom, 1), ArrangeOption::HRandom);
    assert_eq!(cycle_lr2_value(LR2_ARRANGES, ArrangeOption::HRandom, 1), ArrangeOption::AllScratch);
    assert_eq!(cycle_lr2_value(LR2_ARRANGES, ArrangeOption::AllScratch, 1), ArrangeOption::Normal);
    assert_eq!(cycle_lr2_value(LR2_ARRANGES, ArrangeOption::Spiral, 1), ArrangeOption::Normal);

    assert_eq!(
        cycle_lr2_value(LR2_LANE_EFFECTS, LaneEffectConfig::Off, 1),
        LaneEffectConfig::Hidden
    );
    assert_eq!(
        cycle_lr2_value(LR2_LANE_EFFECTS, LaneEffectConfig::Hidden, 1),
        LaneEffectConfig::Sudden
    );
    assert_eq!(
        cycle_lr2_value(LR2_LANE_EFFECTS, LaneEffectConfig::Off, -1),
        LaneEffectConfig::HiddenSudden
    );

    assert_eq!(cycle_lr2_value(LR2_DP_OPTIONS, DoubleOption::Off, 1), DoubleOption::Flip);
    assert_eq!(cycle_lr2_value(LR2_DP_OPTIONS, DoubleOption::Flip, 1), DoubleOption::Off);
    assert_eq!(cycle_lr2_value(LR2_DP_OPTIONS, DoubleOption::Battle, 1), DoubleOption::Off);

    assert_eq!(cycle_lr2_value(LR2_HS_FIXES, HsFixOption::MinBpm, 1), HsFixOption::MainBpm);
    assert_eq!(cycle_lr2_value(LR2_HS_FIXES, HsFixOption::StartBpm, 1), HsFixOption::Off);

    assert_eq!(cycle_lr2_value(LR2_TARGETS, TargetOption::None, 1), TargetOption::RankAaa);
    assert_eq!(cycle_lr2_value(LR2_TARGETS, TargetOption::RankA, 1), TargetOption::IrTop);
    assert_eq!(cycle_lr2_value(LR2_TARGETS, TargetOption::IrNext, 1), TargetOption::None);
    assert_eq!(cycle_lr2_value(LR2_TARGETS, TargetOption::Max, -1), TargetOption::IrNext);

    assert_eq!(cycle_lr2_value(LR2_SORTS, SelectSort::Score, 1), SelectSort::Level);
    assert_eq!(cycle_lr2_value(LR2_SORTS, SelectSort::Artist, 1), SelectSort::Level);
    assert_eq!(cycle_lr2_value(LR2_KEY_FILTERS, SelectModeFilter::K9, 1), SelectModeFilter::All);
}

#[test]
fn lr2_battle_reads_and_writes_bmz_session_dp_and_key_conversion() {
    let off = Lr2BattleSettings {
        session_mode: SessionMode::Normal,
        double_option: DoubleOption::Flip,
        key_mode_conversion: KeyModeConversionConfig::Off,
    };
    assert_eq!(off.battle(), Lr2Battle::Off);

    let mut seen = Vec::new();
    let mut settings = off;
    for _ in 0..LR2_BATTLES.len() {
        let battle = cycle_lr2_value(LR2_BATTLES, settings.battle(), 1);
        settings = settings.with_battle(battle, false);
        assert_eq!(settings.battle(), battle);
        seen.push(settings);
    }
    let d_battle = Lr2BattleSettings { double_option: DoubleOption::Battle, ..off };
    let sp_to_dp = Lr2BattleSettings {
        double_option: DoubleOption::Off,
        key_mode_conversion: KeyModeConversionConfig::SpToDp,
        ..off
    };
    let g_battle = Lr2BattleSettings {
        session_mode: SessionMode::GBattle,
        double_option: DoubleOption::Off,
        ..off
    };
    let back_off = Lr2BattleSettings { double_option: DoubleOption::Off, ..off };
    let local = Lr2BattleSettings { session_mode: SessionMode::LocalBattle, ..off };
    assert_eq!(seen, [local, d_battle, sp_to_dp, g_battle, back_off]);
    assert_eq!(cycle_lr2_value(LR2_BATTLES, Lr2Battle::DBattle, -1), Lr2Battle::Local);
    assert_eq!(local.with_battle(Lr2Battle::Off, false), off);

    // D-BATTLE follows AUTO SCRATCH; OFF keeps FLIP and values LR2 lacks.
    assert_eq!(
        off.with_battle(Lr2Battle::DBattle, true).double_option,
        DoubleOption::BattleAutoScratch
    );
    assert_eq!(off.with_battle(Lr2Battle::Off, false), off);
    let practice_seven_to_nine = Lr2BattleSettings {
        session_mode: SessionMode::Practice,
        key_mode_conversion: KeyModeConversionConfig::SevenToNine,
        ..off
    };
    assert_eq!(practice_seven_to_nine.battle(), Lr2Battle::Off);
    let d = practice_seven_to_nine.with_battle(Lr2Battle::DBattle, false);
    assert_eq!(d.session_mode, SessionMode::Practice);
    assert_eq!(d.key_mode_conversion, KeyModeConversionConfig::SevenToNine);
    // AUTOPLAY BATTLE is a battle session and leaves for a DP battle.
    let autoplay_battle = Lr2BattleSettings { session_mode: SessionMode::AutoplayBattle, ..off };
    assert_eq!(
        autoplay_battle.with_battle(Lr2Battle::SpToDp, false).session_mode,
        SessionMode::Normal
    );
    // G-BATTLE wins over the other settings, as at play start.
    assert_eq!(
        Lr2BattleSettings { double_option: DoubleOption::Battle, ..g_battle }.battle(),
        Lr2Battle::GBattle
    );
}

#[test]
fn kaleid_battle_cycle_adds_autoplay_only_to_the_owned_select_order() {
    let off = Lr2BattleSettings {
        session_mode: SessionMode::Normal,
        double_option: DoubleOption::Off,
        key_mode_conversion: KeyModeConversionConfig::Off,
    };
    let auto = Lr2BattleSettings { session_mode: SessionMode::AutoplayBattle, ..off };
    let expected = [
        off,
        auto,
        off.with_battle(Lr2Battle::DBattle, false),
        off.with_battle(Lr2Battle::SpToDp, false),
        off.with_battle(Lr2Battle::GBattle, false),
        off,
    ];
    for pair in expected.windows(2) {
        assert_eq!(pair[0].cycle_battle(1, false, true), pair[1]);
        assert_eq!(pair[1].cycle_battle(-1, false, true), pair[0]);
    }
    assert_eq!(off.cycle_battle(1, false, false), off.with_battle(Lr2Battle::Local, false));
}

#[test]
fn lr2_select_panel_and_skin_settings_buttons() {
    use Lr2SelectButtonAction::*;
    for (button, action) in [
        (3, TogglePanel(3)),
        (170, SkinTarget(170)),
        (185, SkinTarget(185)),
        (386, SkinTarget(386)),
        (387, SkinTarget(387)),
        (388, SkinTarget(388)),
        (190, SkinChange),
        (220, SkinItem(0)),
        (229, SkinItem(9)),
    ] {
        assert_eq!(lr2_select_button_action(button), action, "button {button}");
    }
}
