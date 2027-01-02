//! Resolve profile/replay requests against a source, both before and after import.
//! The chart transformation, score bucket and profile must agree on what won.

use bmz_core::key_mode::{KeyTransformation, PlayKeyModes, SourceKeyMode};

use crate::config::profile_config::{KeyModeConversionConfig, SevenToNineRuleMode};
use crate::screens::play_session::PlaySessionOptions;
use crate::screens::play_start::PlayStartOptions;
use crate::select_options::{DoubleOption, SessionMode};

#[derive(Debug, Clone, Copy)]
pub(crate) struct PlayKeyOptions {
    opponent: bool,
    local: Option<bool>,
    double: DoubleOption,
    conversion: KeyModeConversionConfig,
    seven_to_nine_rule: SevenToNineRuleMode,
}

impl PlayKeyOptions {
    pub(crate) const fn new(
        session: SessionMode,
        has_battle_target: bool,
        double: DoubleOption,
        conversion: KeyModeConversionConfig,
        seven_to_nine_rule: SevenToNineRuleMode,
    ) -> Self {
        Self {
            opponent: session.is_battle() || has_battle_target,
            local: if matches!(session, SessionMode::LocalBattle) { Some(false) } else { None },
            double,
            conversion,
            seven_to_nine_rule,
        }
    }

    /// Rule and scratch-assist choices do not affect the selected profile slot.
    pub(crate) const fn for_profile(
        session: SessionMode,
        has_battle_target: bool,
        double: DoubleOption,
        conversion: KeyModeConversionConfig,
    ) -> Self {
        Self::new(session, has_battle_target, double, conversion, SevenToNineRuleMode::Keys7)
    }

    /// Before the chart is known, keep requests that might apply to a course stage.
    pub(crate) const fn available_conversion(self) -> KeyModeConversionConfig {
        if self.opponent || self.double.is_battle() {
            KeyModeConversionConfig::Off
        } else {
            self.conversion
        }
    }

    pub(crate) const fn resolve(self, source: SourceKeyMode) -> ResolvedKeyOptions {
        let double = self.double.normalize_for_key_mode(source);
        let requested = if let Some(auto_scratch) = self.local {
            PlayKeyModes::try_new(source, KeyTransformation::LocalBattle { auto_scratch })
        } else if self.opponent {
            PlayKeyModes::try_new(source, KeyTransformation::OpponentBattle)
        } else if double.is_battle() {
            PlayKeyModes::try_new(
                source,
                KeyTransformation::DoubleBattle {
                    auto_scratch: matches!(double, DoubleOption::BattleAutoScratch),
                },
            )
        } else {
            self.available_conversion().resolve(source, self.seven_to_nine_rule)
        };
        let modes = match requested {
            Some(modes) => modes,
            None => PlayKeyModes::native(source),
        };
        // Real DP charts can still use FLIP in a battle session.
        ResolvedKeyOptions { modes, flip: matches!(double, DoubleOption::Flip) }
    }

    /// A replay already records whether BATTLE used automatic scratches.
    const fn with_assist(mut self, auto_scratch: bool, replay: bool) -> Self {
        if self.local.is_some() {
            self.local = Some(auto_scratch);
        }
        self.double = self.double.apply_auto_scratch_assist(auto_scratch && !replay);
        self
    }
}

/// Mode for an imported chart before the LR2 re-read. Replay loading also needs this
/// when looking up a slot or validating a recorded layout.
pub(crate) fn playback_source_mode(
    chart: &bmz_chart::model::PlayableChart,
    rule: bmz_gameplay::rule::RuleMode,
    version: bmz_chart::import::Lr2ReadVersion,
) -> SourceKeyMode {
    if uses_lr2_dsc_layout(chart, rule, version) {
        SourceKeyMode::K9
    } else {
        chart.source_key_mode()
    }
}

pub(crate) fn uses_lr2_dsc_layout(
    chart: &bmz_chart::model::PlayableChart,
    rule: bmz_gameplay::rule::RuleMode,
    version: bmz_chart::import::Lr2ReadVersion,
) -> bool {
    chart.metadata.lr2_dsc
        && rule == bmz_gameplay::rule::RuleMode::Lr2
        && version == bmz_chart::import::Lr2ReadVersion::Current
}

impl PlayStartOptions {
    pub(crate) fn key_options(&self) -> PlayKeyOptions {
        PlayKeyOptions::new(
            self.session_mode,
            self.battle_target.is_some(),
            self.double_option,
            self.key_mode_conversion,
            self.seven_to_nine_rule_mode,
        )
        .with_assist(self.assist.auto_scratch, self.replay_player.is_some())
    }
}

impl PlaySessionOptions {
    pub(crate) fn key_options(&self) -> PlayKeyOptions {
        PlayKeyOptions::new(
            self.session_mode,
            self.battle_opponent.is_some(),
            self.double_option,
            self.key_mode_conversion,
            self.seven_to_nine_rule_mode,
        )
        .with_assist(self.assist.auto_scratch, self.replay_player.is_some())
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ResolvedKeyOptions {
    modes: PlayKeyModes,
    flip: bool,
}

impl ResolvedKeyOptions {
    pub(crate) const fn modes(self) -> PlayKeyModes {
        self.modes
    }

    pub(crate) const fn double_option(self) -> DoubleOption {
        match self.modes.transformation() {
            KeyTransformation::DoubleBattle { auto_scratch } => {
                DoubleOption::Battle.with_auto_scratch(auto_scratch)
            }
            KeyTransformation::Native if self.flip => DoubleOption::Flip,
            _ => DoubleOption::Off,
        }
    }

    pub(crate) const fn conversion(self) -> KeyModeConversionConfig {
        match self.modes.transformation() {
            KeyTransformation::Native
            | KeyTransformation::LocalBattle { .. }
            | KeyTransformation::OpponentBattle
            | KeyTransformation::DoubleBattle { .. } => KeyModeConversionConfig::Off,
            KeyTransformation::SpToDp => KeyModeConversionConfig::SpToDp,
            KeyTransformation::SevenToNine { .. } => KeyModeConversionConfig::SevenToNine,
            KeyTransformation::SevenToSix => KeyModeConversionConfig::SevenToSix,
            KeyTransformation::SevenToEight => KeyModeConversionConfig::SevenToEight,
        }
    }

    pub(crate) const fn note_multiplier(self) -> u32 {
        if self.double_option().is_battle() { 2 } else { 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_core::lane::KeyMode::*;

    #[test]
    fn session_and_explicit_opponents_take_precedence_over_double_and_conversion() {
        for (session, target) in [
            (SessionMode::GBattle, false),
            (SessionMode::AutoplayBattle, false),
            (SessionMode::Normal, true),
            (SessionMode::GBattle, true),
        ] {
            for (source, layout) in [(K5, K10), (K7, K14), (K24, K48)] {
                for double in
                    [DoubleOption::Off, DoubleOption::Battle, DoubleOption::BattleAutoScratch]
                {
                    let applied = PlayKeyOptions::new(
                        session,
                        target,
                        double,
                        KeyModeConversionConfig::SevenToNine,
                        SevenToNineRuleMode::Keys9,
                    )
                    .resolve(SourceKeyMode::new(source));
                    let modes = applied.modes();
                    assert!(modes.has_display_only_opponent());
                    assert_eq!(modes.layout().raw(), layout);
                    assert_eq!(modes.input().raw(), source);
                    assert_eq!(modes.rule().raw(), source);
                    assert_eq!(applied.double_option(), DoubleOption::Off);
                    assert_eq!(applied.conversion(), KeyModeConversionConfig::Off);
                    assert_eq!(applied.note_multiplier(), 1);
                }
            }
        }
    }

    #[test]
    fn real_dp_never_acquires_an_sp_source_and_keeps_flip() {
        for source in [K10, K14, K48] {
            for double in [DoubleOption::Off, DoubleOption::Battle, DoubleOption::Flip] {
                let applied = PlayKeyOptions::new(
                    SessionMode::GBattle,
                    true,
                    double,
                    KeyModeConversionConfig::SpToDp,
                    SevenToNineRuleMode::Keys7,
                )
                .resolve(SourceKeyMode::new(source));
                assert_eq!(applied.modes(), PlayKeyModes::native(SourceKeyMode::new(source)));
                assert_eq!(
                    applied.double_option(),
                    if double == DoubleOption::Flip { double } else { DoubleOption::Off }
                );
                assert_eq!(applied.note_multiplier(), 1);
            }
        }
    }

    #[test]
    fn double_precedes_conversion_and_scratch_assist_respects_replay() {
        for (replay, expected) in
            [(false, DoubleOption::BattleAutoScratch), (true, DoubleOption::Battle)]
        {
            let applied = PlayKeyOptions::new(
                SessionMode::Normal,
                false,
                DoubleOption::Battle,
                KeyModeConversionConfig::SevenToNine,
                SevenToNineRuleMode::Keys7,
            )
            .with_assist(true, replay)
            .resolve(SourceKeyMode::new(K7));
            assert_eq!(applied.modes().input().raw(), K14);
            assert_eq!(applied.double_option(), expected);
            assert_eq!(applied.conversion(), KeyModeConversionConfig::Off);
            assert_eq!(applied.note_multiplier(), 2);
        }
    }

    #[test]
    fn converted_input_is_independent_of_seven_to_nine_rule() {
        for (rules, expected) in
            [(SevenToNineRuleMode::Keys7, K7), (SevenToNineRuleMode::Keys9, K9)]
        {
            let options = PlayKeyOptions::new(
                SessionMode::Normal,
                false,
                DoubleOption::Flip,
                KeyModeConversionConfig::SevenToNine,
                rules,
            );
            let applied = options.resolve(SourceKeyMode::new(K7));
            assert_eq!(applied.modes().rule().raw(), expected);
            assert_eq!(applied.modes().input().raw(), K9);
            assert_eq!(applied.double_option(), DoubleOption::Off);
            assert_eq!(applied.conversion(), KeyModeConversionConfig::SevenToNine);
            let unsupported = options.resolve(SourceKeyMode::new(K5));
            assert_eq!(unsupported.conversion(), KeyModeConversionConfig::Off);
            assert_eq!(unsupported.modes().input().raw(), K5);
        }
    }
}
