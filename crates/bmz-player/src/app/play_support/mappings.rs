pub(in crate::app) fn arrange_option_from_profile(random: RandomOptionConfig) -> ArrangeOption {
    match random {
        RandomOptionConfig::Mirror => ArrangeOption::Mirror,
        RandomOptionConfig::Random => ArrangeOption::Random,
        RandomOptionConfig::RRandom => ArrangeOption::RRandom,
        RandomOptionConfig::SRandom => ArrangeOption::SRandom,
        RandomOptionConfig::Spiral => ArrangeOption::Spiral,
        RandomOptionConfig::HRandom => ArrangeOption::HRandom,
        RandomOptionConfig::AllScratch => ArrangeOption::AllScratch,
        RandomOptionConfig::RandomEx => ArrangeOption::RandomEx,
        RandomOptionConfig::SRandomEx => ArrangeOption::SRandomEx,
        RandomOptionConfig::FRandom => ArrangeOption::FRandom,
        RandomOptionConfig::MFRandom => ArrangeOption::MFRandom,
        RandomOptionConfig::Off => ArrangeOption::Normal,
    }
}

pub(in crate::app) fn random_config_from_arrange(arrange: ArrangeOption) -> RandomOptionConfig {
    match arrange {
        ArrangeOption::Normal => RandomOptionConfig::Off,
        ArrangeOption::Mirror => RandomOptionConfig::Mirror,
        ArrangeOption::Random => RandomOptionConfig::Random,
        ArrangeOption::RRandom => RandomOptionConfig::RRandom,
        ArrangeOption::SRandom => RandomOptionConfig::SRandom,
        ArrangeOption::Spiral => RandomOptionConfig::Spiral,
        ArrangeOption::HRandom => RandomOptionConfig::HRandom,
        ArrangeOption::AllScratch => RandomOptionConfig::AllScratch,
        ArrangeOption::RandomEx => RandomOptionConfig::RandomEx,
        ArrangeOption::SRandomEx => RandomOptionConfig::SRandomEx,
        ArrangeOption::FRandom => RandomOptionConfig::FRandom,
        ArrangeOption::MFRandom => RandomOptionConfig::MFRandom,
    }
}

pub(in crate::app) fn double_option_from_profile(
    double_option: DoubleOptionConfig,
) -> DoubleOption {
    match double_option {
        DoubleOptionConfig::Off => DoubleOption::Off,
        DoubleOptionConfig::Flip => DoubleOption::Flip,
        DoubleOptionConfig::Battle => DoubleOption::Battle,
        DoubleOptionConfig::BattleAutoScratch => DoubleOption::BattleAutoScratch,
    }
}

pub(in crate::app) fn double_config_from_option(double_option: DoubleOption) -> DoubleOptionConfig {
    match double_option {
        DoubleOption::Off => DoubleOptionConfig::Off,
        DoubleOption::Flip => DoubleOptionConfig::Flip,
        DoubleOption::Battle => DoubleOptionConfig::Battle,
        DoubleOption::BattleAutoScratch => DoubleOptionConfig::BattleAutoScratch,
    }
}

pub(in crate::app) fn skin_reload_request_includes_key_mode(
    request: SkinReloadRequest,
    key_mode: InputKeyMode,
) -> bool {
    match key_mode {
        InputKeyMode::K4 => request.play4,
        InputKeyMode::K5 => request.play5,
        InputKeyMode::K6 => request.play6,
        InputKeyMode::K7 => request.play7,
        InputKeyMode::K8 => request.play8,
        InputKeyMode::K9 => request.play9,
        InputKeyMode::K10 => request.play10,
        InputKeyMode::K14 => request.play14,
        InputKeyMode::K24 => request.play24,
        InputKeyMode::K48 => request.play48,
    }
}

pub(in crate::app) fn hs_fix_option_from_profile(hs_fix: HsFixConfig) -> HsFixOption {
    match hs_fix {
        HsFixConfig::Off => HsFixOption::Off,
        HsFixConfig::StartBpm => HsFixOption::StartBpm,
        HsFixConfig::MinBpm => HsFixOption::MinBpm,
        HsFixConfig::MaxBpm => HsFixOption::MaxBpm,
        HsFixConfig::MainBpm => HsFixOption::MainBpm,
    }
}

pub(in crate::app) fn hs_fix_config_from_option(hs_fix: HsFixOption) -> HsFixConfig {
    match hs_fix {
        HsFixOption::Off => HsFixConfig::Off,
        HsFixOption::StartBpm => HsFixConfig::StartBpm,
        HsFixOption::MinBpm => HsFixConfig::MinBpm,
        HsFixOption::MaxBpm => HsFixConfig::MaxBpm,
        HsFixOption::MainBpm => HsFixConfig::MainBpm,
    }
}

pub(in crate::app) fn target_option_from_profile(target: TargetOptionConfig) -> TargetOption {
    match target {
        TargetOptionConfig::None => TargetOption::None,
        TargetOptionConfig::RankA => TargetOption::RankA,
        TargetOptionConfig::RankAaMinus => TargetOption::RankAaMinus,
        TargetOptionConfig::RankAa => TargetOption::RankAa,
        TargetOptionConfig::RankAaaMinus => TargetOption::RankAaaMinus,
        TargetOptionConfig::RankAaa => TargetOption::RankAaa,
        TargetOptionConfig::RankMaxMinus => TargetOption::RankMaxMinus,
        TargetOptionConfig::Max => TargetOption::Max,
        TargetOptionConfig::RankNext => TargetOption::RankNext,
        TargetOptionConfig::IrTop => TargetOption::IrTop,
        TargetOptionConfig::IrNext => TargetOption::IrNext,
        TargetOptionConfig::RivalTop => TargetOption::RivalTop,
        TargetOptionConfig::RivalNext => TargetOption::RivalNext,
        TargetOptionConfig::RivalIndex(index) => TargetOption::RivalIndex(index),
    }
}

pub(in crate::app) fn target_config_from_option(target: TargetOption) -> TargetOptionConfig {
    match target {
        TargetOption::None => TargetOptionConfig::None,
        TargetOption::RankA => TargetOptionConfig::RankA,
        TargetOption::RankAaMinus => TargetOptionConfig::RankAaMinus,
        TargetOption::RankAa => TargetOptionConfig::RankAa,
        TargetOption::RankAaaMinus => TargetOptionConfig::RankAaaMinus,
        TargetOption::RankAaa => TargetOptionConfig::RankAaa,
        TargetOption::RankMaxMinus => TargetOptionConfig::RankMaxMinus,
        TargetOption::Max => TargetOptionConfig::Max,
        TargetOption::RankNext => TargetOptionConfig::RankNext,
        TargetOption::IrTop => TargetOptionConfig::IrTop,
        TargetOption::IrNext => TargetOptionConfig::IrNext,
        TargetOption::RivalTop => TargetOptionConfig::RivalTop,
        TargetOption::RivalNext => TargetOptionConfig::RivalNext,
        TargetOption::RivalIndex(index) => TargetOptionConfig::RivalIndex(index),
    }
}
use super::*;
use bmz_core::key_mode::InputKeyMode;
