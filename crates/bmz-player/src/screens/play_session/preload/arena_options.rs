//! The options of a play in an arena room, in the spelling the room compares.
//!
//! The room checks the options a player decided with against the ones its play applied
//! (`PlayOptions`), so both sides are written by the same [`ArrangeValues::play_options`]. What
//! the chart loader will do with the decided options is worked out here without the chart; the
//! tests compare it with the loader over every combination.

use super::*;
use crate::config::profile_config::{AssistLongNoteMode, AssistMineMode, AssistScrollMode};
use crate::ln_policy::LnPolicySetting;
use bmz_arena_proto::{KeyConversion, PlayExtras, PlayOptions, assist};

/// How the two sides were arranged: predicted when deciding, recorded after the chart load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ArrangeValues {
    pub arrange: ArrangeOption,
    pub arrange_2p: ArrangeOption,
    /// Whether the 2P option has a part in the play.
    pub two_sided: bool,
    /// The sides the chart of the play has: 1 or 2 (`PlayOptions::sides`).
    pub sides: u8,
    pub double_option: DoubleOption,
    pub s_random_scheme: SRandomScheme,
    pub s_random_scheme_2p: SRandomScheme,
    pub key_mode_conversion: KeyConversion,
}

pub(crate) fn arrange_name(arrange: ArrangeOption) -> &'static str {
    match arrange {
        ArrangeOption::Normal => "off",
        ArrangeOption::Mirror => "mirror",
        ArrangeOption::Random => "random",
        ArrangeOption::RRandom => "r-random",
        ArrangeOption::SRandom => "s-random",
        ArrangeOption::Spiral => "spiral",
        ArrangeOption::HRandom => "h-random",
        ArrangeOption::AllScratch => "all-scr",
        ArrangeOption::RandomEx => "random-ex",
        ArrangeOption::SRandomEx => "s-random-ex",
        ArrangeOption::FRandom => "f-random",
        ArrangeOption::MFRandom => "mf-random",
    }
}

fn double_option_name(double: DoubleOption) -> &'static str {
    match double {
        DoubleOption::Off => "off",
        DoubleOption::Flip => "flip",
        DoubleOption::Battle => "battle",
        DoubleOption::BattleAutoScratch => "battle_auto_scratch",
    }
}

pub(crate) fn rule_mode_name(rule: RuleMode) -> &'static str {
    match rule {
        RuleMode::Beatoraja => "beatoraja",
        RuleMode::Lr2Oraja => "lr2oraja",
        RuleMode::Dx => "dx",
        RuleMode::Lr2 => "lr2",
    }
}

/// The profile's LN MODE. Every AUTO setting is `auto`: what it resolves to depends on the
/// chart, and the room accepts any applied value for a planned `auto`.
pub(crate) fn ln_mode_name(setting: LnPolicySetting) -> &'static str {
    match setting {
        LnPolicySetting::AutoLn | LnPolicySetting::AutoCn | LnPolicySetting::AutoHcn => "auto",
        LnPolicySetting::ForceLn => "force_ln",
        LnPolicySetting::ForceCn => "force_cn",
        LnPolicySetting::ForceHcn => "force_hcn",
    }
}

pub(crate) fn key_conversion(
    conversion: KeyModeConversionConfig,
    rule: SevenToNineRuleMode,
) -> KeyConversion {
    match conversion {
        KeyModeConversionConfig::Off => KeyConversion::Off,
        KeyModeConversionConfig::SpToDp => KeyConversion::SpToDp,
        KeyModeConversionConfig::SevenToNine => match rule {
            SevenToNineRuleMode::Keys7 => KeyConversion::SevenToNine,
            SevenToNineRuleMode::Keys9 => KeyConversion::SevenToNineKeys9,
        },
        KeyModeConversionConfig::SevenToSix => KeyConversion::SevenToSix,
        KeyModeConversionConfig::SevenToEight => KeyConversion::SevenToEight,
    }
}

fn assist_bits(flags: &[(bool, u32)]) -> u32 {
    flags.iter().filter(|(set, _)| *set).fold(0, |bits, (_, bit)| bits | bit)
}

/// The settings as the room is told them before the chart is loaded. JUDGE AREA and MARK NOTE
/// only change the display, and the ADD settings without an assist level are left out.
pub(crate) fn configured_extras(
    config: AssistOptionConfig,
    freq: i8,
    conversion: KeyConversion,
) -> PlayExtras {
    let long_note = config.long_note_mode;
    let assists = assist_bits(&[
        (crate::assist::has_expanded_judge(config), assist::EXPAND_JUDGE),
        (config.scroll_mode == AssistScrollMode::Remove, assist::SCROLL_REMOVE),
        (long_note == AssistLongNoteMode::Remove, assist::LONGNOTE_REMOVE),
        (config.bpm_guide, assist::BPM_GUIDE),
        (config.mine_mode == AssistMineMode::Remove, assist::MINE_REMOVE),
        (config.extra_note_depth > 0, assist::EXTRA_NOTE),
        (config.auto_scratch, assist::AUTO_SCRATCH),
        (
            matches!(
                long_note,
                AssistLongNoteMode::AddCn | AssistLongNoteMode::AddHcn | AssistLongNoteMode::AddAll
            ),
            assist::LONGNOTE_ADD,
        ),
    ]);
    PlayExtras { freq, assists, key_mode_conversion: conversion }
}

/// The values a loaded play applied: the assists are those in effect on its chart.
pub(crate) fn applied_extras(
    runtime: bmz_gameplay::session::AssistRuntime,
    auto_scratch_applied: bool,
    rule: RuleMode,
    freq: i8,
    conversion: KeyConversion,
) -> PlayExtras {
    let effective = |mask: u32| runtime.effective_mask & mask != 0;
    let long_note = effective(crate::assist::LEGACY_NOTE_MASK);
    let removes_long = runtime.long_note_mode == AssistLongNoteMode::Remove as i64;
    let assists = assist_bits(&[
        // DX does not widen its windows, though the mask is set for the save conditions.
        (effective(crate::assist::EXPAND_JUDGE_MASK) && rule != RuleMode::Dx, assist::EXPAND_JUDGE),
        (effective(crate::assist::CONSTANT_MASK), assist::SCROLL_REMOVE),
        (long_note && removes_long, assist::LONGNOTE_REMOVE),
        (effective(crate::assist::BPM_GUIDE_MASK), assist::BPM_GUIDE),
        (effective(crate::assist::NO_MINE_MASK), assist::MINE_REMOVE),
        (effective(crate::assist::EXTRA_NOTE_MASK), assist::EXTRA_NOTE),
        (auto_scratch_applied, assist::AUTO_SCRATCH),
        (long_note && !removes_long, assist::LONGNOTE_ADD),
    ]);
    PlayExtras { freq, assists, key_mode_conversion: conversion }
}

fn is_s_random(arrange: ArrangeOption) -> bool {
    matches!(arrange, ArrangeOption::SRandom | ArrangeOption::SRandomEx)
}

impl ArrangeValues {
    /// The values of a finished chart load.
    /// `double` is whether the loaded chart has two sides: the rule can read other keys than the
    /// library lists.
    pub(crate) fn applied(applied: &AppliedArrange, double: bool) -> Self {
        Self {
            arrange: applied.arrange,
            arrange_2p: applied.arrange_2p,
            two_sided: double || applied.draws_for_2p,
            sides: side_count(double),
            double_option: applied.double_option,
            s_random_scheme: applied.s_random_scheme,
            s_random_scheme_2p: applied.s_random_scheme_2p.unwrap_or(applied.s_random_scheme),
            key_mode_conversion: key_conversion(
                applied.key_mode_conversion,
                applied.seven_to_nine_rule_mode,
            ),
        }
    }

    /// The scheme of the S-RANDOM side, the 1P side first. `None` without an S-RANDOM side.
    pub(crate) fn srandom_algorithm(&self) -> Option<&'static str> {
        if is_s_random(self.arrange) {
            Some(self.s_random_scheme.as_str())
        } else if self.two_sided && is_s_random(self.arrange_2p) {
            Some(self.s_random_scheme_2p.as_str())
        } else {
            None
        }
    }

    pub(crate) fn play_options(
        &self,
        rule: RuleMode,
        ln: LnPolicySetting,
        constant: bool,
        extras: PlayExtras,
    ) -> PlayOptions {
        PlayOptions {
            extras,
            arrange: arrange_name(self.arrange).to_string(),
            // Empty when unused: a room that fixes ARRANGE checks a non-empty 2P value too.
            arrange_2p: if self.two_sided { arrange_name(self.arrange_2p) } else { "" }.to_string(),
            double_option: double_option_name(self.double_option).to_string(),
            rule_mode: rule_mode_name(rule).to_string(),
            ln_mode: ln_mode_name(ln).to_string(),
            srandom_algorithm: self.srandom_algorithm().map(str::to_string),
            constant,
            sides: self.sides,
        }
    }
}

fn side_count(double: bool) -> u8 {
    if double { 2 } else { 1 }
}

/// What the chart load will apply for a new play with `options`. `source` is the key mode of the
/// chart; `lr2_source` whether the LR2 rule can place its S-RANDOM in this file format (BMS).
pub(crate) fn planned_arrange(
    source: SourceKeyMode,
    lr2_source: bool,
    options: &PlaySessionOptions,
) -> ArrangeValues {
    let resolved = options.key_options().resolve(source);
    let conversion = resolved.conversion();
    let layout = resolved.modes().arrangement_layout().raw();
    let double = layout.is_double();
    // The sides OpenLR2's S-RANDOM places, as `lr2_placement_request` decides.
    let s_random =
        [is_s_random(options.arrange), source.raw().is_double() && is_s_random(options.arrange_2p)];
    // OpenLR2 has no draws for a 2P RANDOM-EX left over in a single play (`lr2_arrange_plan`).
    let second_random_ex =
        !source.raw().is_double() && options.arrange_2p == ArrangeOption::RandomEx;
    let placed = if options.chart_rule() == RuleMode::Lr2
        && !second_random_ex
        && lr2_source
        && s_random.contains(&true)
        && new_play_takes_lr2_placement(options, source.raw())
        && lr2_placement_blocker(options, resolved, false).is_none()
        && supports_lr2_s_random(source.raw(), options.arrange, options.arrange_2p)
    {
        s_random
    } else {
        [false; 2]
    };
    // PMS under LR2: the 2P option also draws or mirrors the lanes of the one side
    // (`uses_pms_table`), and after a placement it is kept as the loader keeps it.
    let pms = source == SourceKeyMode::K9;
    let pms_table = pms
        && options.chart_rule() == RuleMode::Lr2
        && options.lr2_read_version == bmz_chart::import::Lr2ReadVersion::Current
        && lr2_source
        && !options.course_blocks_pms_second
        && !resolved.double_option().is_battle()
        && conversion == KeyModeConversionConfig::Off
        && pms_shared_table(options.arrange, options.arrange_2p);
    let second_drawn = if pms {
        !options.course_blocks_pms_second
            && matches!(options.arrange_2p, ArrangeOption::Mirror | ArrangeOption::Random)
    } else {
        options.arrange_2p == ArrangeOption::Random || is_s_random(options.arrange_2p)
    };
    let single_second_draws = pms_table || (placed[0] && !source.raw().is_double() && second_drawn);

    let mut arrange = if matches!(
        conversion,
        KeyModeConversionConfig::SevenToSix | KeyModeConversionConfig::SevenToEight
    ) {
        normalize_arrange_for_scratchless_conversion(options.arrange)
    } else {
        options.arrange
    };
    // A single play without a scratch takes no scratch option.
    if !double && arrange_requires_scratch(arrange) && !key_mode_has_scratch(layout) {
        arrange = ArrangeOption::Normal;
    }
    let converted = matches!(
        conversion,
        KeyModeConversionConfig::SevenToNine
            | KeyModeConversionConfig::SevenToSix
            | KeyModeConversionConfig::SevenToEight
    );
    let mut arrange_2p =
        if double && !converted { options.arrange_2p } else { ArrangeOption::Normal };
    let mut scheme = options.s_random_scheme;
    let mut scheme_2p = options.s_random_scheme_2p.unwrap_or(options.s_random_scheme);
    if placed[0] {
        arrange = options.arrange;
        scheme = SRandomScheme::OpenLr2V1;
    }
    if placed[1] || single_second_draws {
        arrange_2p = options.arrange_2p;
        if is_s_random(options.arrange_2p) {
            scheme_2p = SRandomScheme::OpenLr2V1;
        }
    }
    ArrangeValues {
        arrange,
        arrange_2p,
        two_sided: double || single_second_draws,
        sides: side_count(double),
        double_option: resolved.double_option(),
        s_random_scheme: scheme,
        s_random_scheme_2p: scheme_2p,
        key_mode_conversion: key_conversion(conversion, options.seven_to_nine_rule_mode),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_room_is_told_the_settings_that_carry_an_assist_level() {
        let extras = |config| configured_extras(config, 0, KeyConversion::Off);
        let off = AssistOptionConfig::default();
        assert_eq!(extras(off), PlayExtras::default());
        let display_only = AssistOptionConfig {
            judge_area: true,
            mark_note: true,
            scroll_mode: AssistScrollMode::Add,
            long_note_mode: AssistLongNoteMode::AddLn,
            mine_mode: AssistMineMode::AddRandom,
            ..off
        };
        assert_eq!(extras(display_only).assists, 0);
        let removing = AssistOptionConfig {
            expand_judge: true,
            key_pgreat_rate: 200,
            scroll_mode: AssistScrollMode::Remove,
            long_note_mode: AssistLongNoteMode::Remove,
            bpm_guide: true,
            mine_mode: AssistMineMode::Remove,
            extra_note_depth: 1,
            auto_scratch: true,
            ..off
        };
        assert_eq!(
            extras(removing).assists,
            assist::EXPAND_JUDGE
                | assist::SCROLL_REMOVE
                | assist::LONGNOTE_REMOVE
                | assist::BPM_GUIDE
                | assist::MINE_REMOVE
                | assist::EXTRA_NOTE
                | assist::AUTO_SCRATCH
        );
        let adding = AssistOptionConfig { long_note_mode: AssistLongNoteMode::AddCn, ..off };
        assert_eq!(extras(adding).assists, assist::LONGNOTE_ADD);
        let keys9 =
            key_conversion(KeyModeConversionConfig::SevenToNine, SevenToNineRuleMode::Keys9);
        assert_eq!(
            configured_extras(off, 3, keys9),
            PlayExtras {
                freq: 3,
                assists: 0,
                key_mode_conversion: KeyConversion::SevenToNineKeys9,
            }
        );
    }
}
