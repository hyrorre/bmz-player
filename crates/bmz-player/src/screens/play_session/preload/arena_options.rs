//! The settings of this player as an arena room is told them.

use bmz_arena_proto::{KeyConversion, PlayExtras, assist};

use crate::config::profile_config::{
    AssistLongNoteMode, AssistMineMode, AssistOptionConfig, AssistScrollMode,
    KeyModeConversionConfig, SevenToNineRuleMode,
};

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

/// The settings before a chart is loaded. JUDGE AREA and MARK NOTE only change the display, and
/// the ADD settings without an assist level are left out.
pub(crate) fn configured_extras(
    config: AssistOptionConfig,
    freq: i8,
    conversion: KeyConversion,
) -> PlayExtras {
    let long_note = config.long_note_mode;
    let flags = [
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
    ];
    let assists = flags.iter().filter(|(set, _)| *set).fold(0, |bits, (_, bit)| bits | bit);
    PlayExtras { freq, assists, key_mode_conversion: conversion }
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
